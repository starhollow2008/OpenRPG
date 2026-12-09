use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    ability::{AbilityDefinition, AbilityRuntimeState, AbilityTarget, use_ability},
    effects::{Effect, EffectEvent, EffectState, resolve_effects, validate_effects},
    engine::EngineError,
    entity::EntityId,
    status::{PeriodicEffect, StatusEffectDefinition, StatusTickTiming},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Combatant {
    pub id: EntityId,
    pub team: String,
    pub initiative: i64,
    pub player_controlled: bool,
    pub state: EffectState,
    pub abilities: BTreeMap<String, AbilityRuntimeState>,
}

impl Combatant {
    pub fn new(id: EntityId, team: impl Into<String>, initiative: i64, state: EffectState) -> Self {
        Self {
            id,
            team: team.into(),
            initiative,
            player_controlled: false,
            state,
            abilities: BTreeMap::new(),
        }
    }

    pub fn is_defeated(&self) -> bool {
        self.state
            .health
            .as_ref()
            .is_some_and(|health| health.is_defeated())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CombatStatus {
    Active,
    Victory,
    Draw,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CombatEventKind {
    Started,
    TurnStarted {
        actor: EntityId,
        turn: u64,
    },
    ActionUsed {
        actor: EntityId,
        ability_id: String,
        targets: Vec<EntityId>,
    },
    Effect(EffectEvent),
    StatusTick {
        target: EntityId,
        status_id: String,
    },
    ParticipantDefeated {
        participant: EntityId,
    },
    Ended {
        outcome: CombatStatus,
        winning_team: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CombatEvent {
    pub sequence: u64,
    pub kind: CombatEventKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CombatActionResult {
    pub events: Vec<CombatEvent>,
    pub trace: Vec<String>,
    pub status: CombatStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CombatSession {
    participants: BTreeMap<EntityId, Combatant>,
    turn_order: Vec<EntityId>,
    turn_index: usize,
    turn: u64,
    status: CombatStatus,
    winning_team: Option<String>,
    defeated_participants: BTreeSet<EntityId>,
    status_definitions: BTreeMap<String, StatusEffectDefinition>,
    next_event_sequence: u64,
    events: Vec<CombatEvent>,
}

impl CombatSession {
    pub fn start(participants: Vec<Combatant>) -> Result<Self, EngineError> {
        if participants.is_empty() {
            return Err(EngineError::validation(
                "COMBAT_PARTICIPANTS_EMPTY",
                "combat requires at least one participant",
            ));
        }
        let mut participant_map = BTreeMap::new();
        for participant in participants {
            let id = participant.id.clone();
            if participant.team.trim().is_empty()
                || participant_map.insert(id.clone(), participant).is_some()
            {
                return Err(EngineError::validation(
                    "COMBAT_PARTICIPANT_INVALID",
                    format!("participant {id} has an empty team or duplicate id"),
                ));
            }
        }
        let teams = participant_map
            .values()
            .map(|participant| participant.team.clone())
            .collect::<BTreeSet<_>>();
        if teams.len() < 2 {
            return Err(EngineError::validation(
                "COMBAT_TEAMS_INVALID",
                "combat requires participants on at least two teams",
            ));
        }
        let mut turn_order = participant_map
            .values()
            .map(|participant| (participant.initiative, participant.id.clone()))
            .collect::<Vec<_>>();
        turn_order.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        let turn_order = turn_order.into_iter().map(|(_, id)| id).collect();
        let mut session = Self {
            participants: participant_map,
            turn_order,
            turn_index: 0,
            turn: 1,
            status: CombatStatus::Active,
            winning_team: None,
            defeated_participants: BTreeSet::new(),
            status_definitions: BTreeMap::new(),
            next_event_sequence: 0,
            events: Vec::new(),
        };
        session.emit(CombatEventKind::Started);
        session.emit_new_defeats();
        session.skip_defeated();
        if let Some(actor) = session.current_actor().cloned() {
            session.emit(CombatEventKind::TurnStarted { actor, turn: 1 });
        }
        session.update_outcome();
        Ok(session)
    }

    pub fn participants(&self) -> &BTreeMap<EntityId, Combatant> {
        &self.participants
    }
    pub fn turn_order(&self) -> &[EntityId] {
        &self.turn_order
    }
    pub fn current_actor(&self) -> Option<&EntityId> {
        self.turn_order.get(self.turn_index)
    }
    pub fn turn(&self) -> u64 {
        self.turn
    }
    pub fn status(&self) -> CombatStatus {
        self.status
    }
    pub fn winning_team(&self) -> Option<&str> {
        self.winning_team.as_deref()
    }
    pub fn events(&self) -> &[CombatEvent] {
        &self.events
    }
    pub fn drain_events(&mut self) -> Vec<CombatEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn register_status(
        &mut self,
        definition: StatusEffectDefinition,
    ) -> Result<(), EngineError> {
        definition.validate()?;
        self.status_definitions
            .insert(definition.id.clone(), definition);
        Ok(())
    }

    pub fn perform_action(
        &mut self,
        actor_id: &EntityId,
        ability: &AbilityDefinition,
        target_ids: &[EntityId],
    ) -> Result<CombatActionResult, EngineError> {
        self.ensure_active()?;
        if self.current_actor() != Some(actor_id) {
            return Err(EngineError::validation(
                "COMBAT_NOT_ACTORS_TURN",
                format!("it is not {actor_id}'s turn"),
            ));
        }
        let actor = self.participants.get(actor_id).ok_or_else(|| {
            EngineError::validation(
                "COMBAT_PARTICIPANT_UNKNOWN",
                format!("participant {actor_id} does not exist"),
            )
        })?;
        if actor.is_defeated() {
            return Err(EngineError::validation(
                "COMBAT_ACTOR_DEFEATED",
                format!("participant {actor_id} is defeated"),
            ));
        }
        let actor_target = AbilityTarget {
            id: actor.id.clone(),
            team: actor.team.clone(),
        };
        let targets = target_ids
            .iter()
            .map(|id| {
                let participant = self.participants.get(id).ok_or_else(|| {
                    EngineError::validation(
                        "COMBAT_TARGET_UNKNOWN",
                        format!("participant {id} does not exist"),
                    )
                })?;
                if participant.is_defeated() {
                    return Err(EngineError::validation(
                        "COMBAT_TARGET_DEFEATED",
                        format!("participant {id} is defeated"),
                    ));
                }
                Ok(AbilityTarget {
                    id: participant.id.clone(),
                    team: participant.team.clone(),
                })
            })
            .collect::<Result<Vec<_>, EngineError>>()?;
        for target_id in target_ids {
            let target = self
                .participants
                .get(target_id)
                .expect("targets validated above");
            validate_effects(&ability.effects, &target.state)?;
        }

        let event_start = self.events.len();
        let actor = self
            .participants
            .get_mut(actor_id)
            .expect("actor validated above");
        let runtime = actor
            .abilities
            .entry(ability.id.clone())
            .or_insert_with(|| AbilityRuntimeState::from_definition(ability));
        use_ability(
            ability,
            &actor_target,
            &targets,
            &mut actor.state.resources,
            runtime,
        )?;
        for effect in &ability.effects {
            if let Effect::ApplyStatus { definition } = effect {
                self.status_definitions
                    .insert(definition.id.clone(), definition.clone());
            }
        }

        let mut trace = vec![
            format!("actor:{actor_id}"),
            format!("ability:{}", ability.id),
        ];
        let target_ids = targets
            .iter()
            .map(|target| target.id.clone())
            .collect::<Vec<_>>();
        self.emit(CombatEventKind::ActionUsed {
            actor: actor_id.clone(),
            ability_id: ability.id.clone(),
            targets: target_ids.clone(),
        });
        let mut effect_events = Vec::new();
        for target_id in &target_ids {
            let target = self
                .participants
                .get_mut(target_id)
                .expect("targets validated above");
            let resolved = resolve_effects(
                Some(actor_id.clone()),
                target_id,
                &ability.effects,
                &mut target.state,
            )?;
            trace.extend(resolved.trace);
            effect_events.extend(resolved.events);
        }
        for event in effect_events {
            self.emit(CombatEventKind::Effect(event));
        }
        self.emit_new_defeats();
        self.update_outcome();
        Ok(CombatActionResult {
            events: self.events[event_start..].to_vec(),
            trace,
            status: self.status,
        })
    }

    pub fn advance_turn(&mut self) -> Result<Vec<CombatEvent>, EngineError> {
        self.ensure_active()?;
        let before = self.events.len();
        if let Some(current) = self.current_actor().cloned() {
            self.tick_statuses(&current, StatusTickTiming::EndOfTurn)?;
        }
        self.update_outcome();
        if self.status == CombatStatus::Active {
            self.turn_index = (self.turn_index + 1) % self.turn_order.len();
            if self.turn_index == 0 {
                self.turn = self.turn.saturating_add(1);
            }
            self.skip_defeated();
            if let Some(actor) = self.current_actor().cloned() {
                if let Some(participant) = self.participants.get_mut(&actor) {
                    for runtime in participant.abilities.values_mut() {
                        runtime.tick_cooldown();
                    }
                }
                self.tick_statuses(&actor, StatusTickTiming::StartOfTurn)?;
                self.emit(CombatEventKind::TurnStarted {
                    actor,
                    turn: self.turn,
                });
            }
            self.emit_new_defeats();
            self.update_outcome();
        }
        Ok(self.events[before..].to_vec())
    }

    fn tick_statuses(
        &mut self,
        participant_id: &EntityId,
        timing: StatusTickTiming,
    ) -> Result<(), EngineError> {
        let mut pending_events = Vec::new();
        if let Some(participant) = self.participants.get_mut(participant_id) {
            let ticks = participant
                .state
                .statuses
                .tick(timing, &self.status_definitions);
            for tick in ticks {
                pending_events.push(CombatEventKind::StatusTick {
                    target: participant_id.clone(),
                    status_id: tick.status_id.clone(),
                });
                if let Some(periodic) = tick.effect {
                    let effect = match periodic {
                        PeriodicEffect::Damage {
                            amount,
                            damage_type,
                        } => Effect::Damage {
                            amount: amount * f64::from(tick.stacks),
                            damage_type,
                        },
                        PeriodicEffect::Heal { amount } => Effect::Heal {
                            amount: amount * f64::from(tick.stacks),
                        },
                        PeriodicEffect::Resource { resource, amount } => Effect::Resource {
                            resource,
                            amount: amount * f64::from(tick.stacks),
                        },
                    };
                    let result = resolve_effects(
                        tick.source,
                        participant_id,
                        &[effect],
                        &mut participant.state,
                    )?;
                    pending_events.extend(result.events.into_iter().map(CombatEventKind::Effect));
                }
            }
        }
        for event in pending_events {
            self.emit(event);
        }
        Ok(())
    }

    fn skip_defeated(&mut self) {
        for _ in 0..self.turn_order.len() {
            let Some(id) = self.current_actor() else {
                return;
            };
            if !self.participants[id].is_defeated() {
                return;
            }
            self.turn_index = (self.turn_index + 1) % self.turn_order.len();
        }
    }

    fn emit_new_defeats(&mut self) {
        let defeated = self
            .participants
            .values()
            .filter(|participant| participant.is_defeated())
            .map(|participant| participant.id.clone())
            .collect::<Vec<_>>();
        for id in defeated {
            if self.defeated_participants.insert(id.clone()) {
                self.emit(CombatEventKind::ParticipantDefeated { participant: id });
            }
        }
    }

    fn update_outcome(&mut self) {
        if self.status != CombatStatus::Active {
            return;
        }
        let teams = self
            .participants
            .values()
            .filter(|participant| !participant.is_defeated())
            .map(|participant| participant.team.clone())
            .collect::<BTreeSet<_>>();
        if teams.len() <= 1 {
            self.status = if teams.is_empty() {
                CombatStatus::Draw
            } else {
                CombatStatus::Victory
            };
            self.winning_team = teams.into_iter().next();
            self.emit(CombatEventKind::Ended {
                outcome: self.status,
                winning_team: self.winning_team.clone(),
            });
        }
    }

    fn ensure_active(&self) -> Result<(), EngineError> {
        if self.status == CombatStatus::Active {
            Ok(())
        } else {
            Err(EngineError::validation(
                "COMBAT_ALREADY_ENDED",
                "combat session has already ended",
            ))
        }
    }

    fn emit(&mut self, kind: CombatEventKind) {
        let sequence = self.next_event_sequence;
        self.next_event_sequence = self.next_event_sequence.saturating_add(1);
        self.events.push(CombatEvent { sequence, kind });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Health;

    fn fighter(id: &str, team: &str, initiative: i64, health: f64) -> Combatant {
        Combatant::new(
            EntityId::new(id),
            team,
            initiative,
            EffectState {
                health: Some(Health::new(health, health).unwrap()),
                ..Default::default()
            },
        )
    }

    #[test]
    fn initiative_is_stable_and_action_can_end_combat() {
        let mut session = CombatSession::start(vec![
            fighter("hero", "blue", 10, 20.0),
            fighter("wolf", "red", 5, 8.0),
            fighter("ally", "blue", 10, 20.0),
        ])
        .unwrap();
        assert_eq!(
            session.turn_order(),
            &[
                EntityId::new("ally"),
                EntityId::new("hero"),
                EntityId::new("wolf")
            ]
        );
        let mut ability = AbilityDefinition::new("strike");
        ability.targeting.relation = crate::ability::TargetRelation::Enemy;
        ability.effects.push(Effect::Damage {
            amount: 10.0,
            damage_type: "physical".into(),
        });
        let result = session
            .perform_action(&EntityId::new("ally"), &ability, &[EntityId::new("wolf")])
            .unwrap();
        assert_eq!(result.status, CombatStatus::Victory);
        assert_eq!(session.winning_team(), Some("blue"));
    }

    #[test]
    fn status_ticks_at_configured_turn_boundary() {
        let mut session = CombatSession::start(vec![
            fighter("hero", "blue", 10, 20.0),
            fighter("wolf", "red", 5, 20.0),
        ])
        .unwrap();
        let mut burning = StatusEffectDefinition::new("burn", Some(2));
        burning.periodic_effect = Some(PeriodicEffect::Damage {
            amount: 3.0,
            damage_type: "fire".into(),
        });
        session.register_status(burning.clone()).unwrap();
        session
            .participants
            .get_mut(&EntityId::new("wolf"))
            .unwrap()
            .state
            .statuses
            .apply(&burning, Some(EntityId::new("hero")), EntityId::new("wolf"))
            .unwrap();
        session.advance_turn().unwrap();
        session.advance_turn().unwrap();
        assert_eq!(
            session.participants[&EntityId::new("wolf")]
                .state
                .health
                .as_ref()
                .unwrap()
                .current,
            17.0
        );
    }
}
