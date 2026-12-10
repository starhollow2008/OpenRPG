use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ability::{AbilityDefinition, AbilityRuntimeState, AbilityTarget, use_ability},
    command::CommandOutcome,
    effects::{
        Effect, EffectEvent, EffectState, resolve_effects, resolve_effects_with_resistance_rolls,
        validate_effects,
    },
    engine::{EngineError, ModuleRegistrar},
    entity::EntityId,
    module::ModuleDescriptor,
    status::{PeriodicEffect, StatusEffectDefinition, StatusTickTiming},
};

/// Selects the deterministic scheduling contract used by a combat encounter.
/// The engine must validate this value before creating a runtime session.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombatMode {
    #[default]
    TurnBased,
    ActiveTimeBattle,
    RealTimeWithPause,
    RealTimeDiscrete,
    TacticalGrid,
    TheaterOfTheMind,
}

/// Describes the supported encounter participant shapes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombatFormat {
    #[default]
    Party,
    OneOnOne,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtbSettings {
    /// Gauge units gained per initiative point per millisecond.
    pub gauge_per_initiative_ms: u64,
    /// Gauge value at which an actor becomes ready.
    pub ready_threshold: u64,
}

impl Default for AtbSettings {
    fn default() -> Self {
        Self {
            gauge_per_initiative_ms: 1,
            ready_threshold: 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CombatModeConfig {
    pub mode: CombatMode,
    pub format: CombatFormat,
    pub atb: AtbSettings,
}

impl CombatModeConfig {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.atb.gauge_per_initiative_ms == 0 || self.atb.ready_threshold == 0 {
            return Err(EngineError::validation(
                "COMBAT_ATB_CONFIG_INVALID",
                "ATB gauge rate and ready threshold must be greater than zero",
            ));
        }
        Ok(())
    }

    pub fn validate_participants(&self, participants: &[Combatant]) -> Result<(), EngineError> {
        self.validate()?;
        if self.format == CombatFormat::OneOnOne {
            let teams = participants
                .iter()
                .map(|participant| participant.team.as_str())
                .collect::<BTreeSet<_>>();
            if participants.len() != 2 || teams.len() != 2 {
                return Err(EngineError::validation(
                    "COMBAT_FORMAT_ONE_ON_ONE_INVALID",
                    "one_on_one combat requires exactly two participants on opposing teams",
                ));
            }
        }
        Ok(())
    }
}

/// Fixed-point ATB gauges. Actors become ready once per fill; callers reset a
/// gauge after resolving that actor's action. Ready ordering compares exact
/// rational sub-tick offsets, then EntityId, so no floating-point timing is used.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AtbScheduler {
    gauges: BTreeMap<EntityId, u64>,
}

impl AtbScheduler {
    pub fn gauge(&self, actor: &EntityId) -> u64 {
        self.gauges.get(actor).copied().unwrap_or(0)
    }

    pub fn reset(&mut self, actor: &EntityId) {
        self.gauges.insert(actor.clone(), 0);
    }

    /// Advances every living participant by `delta_ms` and returns newly ready
    /// actors in exact sub-tick order. Initiative values at or below zero use 1.
    pub fn advance(
        &mut self,
        delta_ms: u64,
        participants: &BTreeMap<EntityId, Combatant>,
        settings: AtbSettings,
    ) -> Result<Vec<EntityId>, EngineError> {
        if settings.gauge_per_initiative_ms == 0 || settings.ready_threshold == 0 {
            return Err(EngineError::validation(
                "COMBAT_ATB_CONFIG_INVALID",
                "ATB gauge rate and ready threshold must be greater than zero",
            ));
        }
        let rates = participants
            .iter()
            .filter(|(_, participant)| !participant.is_defeated())
            .map(|(id, participant)| {
                let initiative = u64::try_from(participant.initiative.max(1)).unwrap_or(u64::MAX);
                initiative
                    .checked_mul(settings.gauge_per_initiative_ms)
                    .map(|rate| (id.clone(), rate))
                    .ok_or_else(|| {
                        EngineError::validation(
                            "COMBAT_ATB_RATE_OVERFLOW",
                            format!("ATB gauge rate overflows for participant {id}"),
                        )
                    })
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let mut newly_ready = Vec::new();
        for (id, participant) in participants {
            if participant.is_defeated() {
                continue;
            }
            let gauge = self.gauges.entry(id.clone()).or_default();
            if *gauge >= settings.ready_threshold {
                continue;
            }
            let rate = rates[id];
            let remaining = settings.ready_threshold - *gauge;
            let needed_ms = remaining / rate + u64::from(!remaining.is_multiple_of(rate));
            let gained = delta_ms.min(needed_ms).saturating_mul(rate);
            *gauge = gauge.saturating_add(gained).min(settings.ready_threshold);
            if needed_ms <= delta_ms {
                newly_ready.push((remaining, rate, id.clone()));
            }
        }
        newly_ready.sort_by(|left, right| {
            (u128::from(left.0) * u128::from(right.1))
                .cmp(&(u128::from(right.0) * u128::from(left.1)))
                .then_with(|| left.2.cmp(&right.2))
        });
        Ok(newly_ready.into_iter().map(|(_, _, id)| id).collect())
    }
}

/// Defines when a real-time action is committed by the host game.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CombatActionBoundary {
    /// The host pauses simulation before accepting an action and resumes only
    /// after the action is accepted or cancelled.
    PausedInput,
    /// Actions are accepted during simulation and committed on the next engine
    /// tick in stable command sequence order.
    NextTick,
    /// Actions are queued until the host explicitly closes the current action
    /// batch; the batch is then resolved atomically in submission order.
    ExplicitBatch,
}

impl CombatMode {
    pub fn action_boundary(self) -> CombatActionBoundary {
        match self {
            Self::TurnBased | Self::RealTimeWithPause => CombatActionBoundary::PausedInput,
            Self::ActiveTimeBattle | Self::RealTimeDiscrete => CombatActionBoundary::NextTick,
            Self::TacticalGrid | Self::TheaterOfTheMind => CombatActionBoundary::ExplicitBatch,
        }
    }

    /// Real-time pause freezes combat clocks and status timers. Input remains
    /// queued by the host and is validated when the simulation resumes.
    pub fn pauses_simulation(self) -> bool {
        self == Self::RealTimeWithPause
    }
}

/// Game-owned position data passed to an external targeting implementation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CombatPosition {
    Grid { x: i32, y: i32 },
    Theater { zone: String, detail: String },
}

/// The engine supplies participant positions; the game decides reachability,
/// line of sight, range, zones and other positioning rules.
pub trait PositioningResolver {
    fn validate_targets(
        &self,
        actor: &EntityId,
        targets: &[EntityId],
        positions: &BTreeMap<EntityId, CombatPosition>,
    ) -> Result<(), EngineError>;
}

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
    ActionQueued {
        actor: EntityId,
        ability_id: String,
        targets: Vec<EntityId>,
        sequence: u64,
    },
    Effect(EffectEvent),
    StatusTick {
        target: EntityId,
        status_id: String,
    },
    ParticipantDefeated {
        participant: EntityId,
    },
    ActorReady {
        actor: EntityId,
        sub_tick_order: u32,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct PendingCombatAction {
    actor_id: EntityId,
    ability: AbilityDefinition,
    target_ids: Vec<EntityId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CombatActionResult {
    pub events: Vec<CombatEvent>,
    pub trace: Vec<String>,
    pub status: CombatStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CombatSession {
    #[serde(default)]
    mode_config: CombatModeConfig,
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
    #[serde(default)]
    atb_scheduler: AtbScheduler,
    #[serde(default)]
    atb_ready: VecDeque<EntityId>,
    #[serde(default)]
    pending_actions: Vec<PendingCombatAction>,
    #[serde(default)]
    batch_open: bool,
}

impl CombatSession {
    pub fn start(participants: Vec<Combatant>) -> Result<Self, EngineError> {
        Self::start_with_config(participants, CombatModeConfig::default())
    }

    pub fn start_with_config(
        participants: Vec<Combatant>,
        config: CombatModeConfig,
    ) -> Result<Self, EngineError> {
        config.validate_participants(&participants)?;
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
            mode_config: config,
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
            atb_scheduler: AtbScheduler::default(),
            atb_ready: VecDeque::new(),
            pending_actions: Vec::new(),
            batch_open: false,
        };
        session.emit(CombatEventKind::Started);
        session.emit_new_defeats();
        session.skip_defeated();
        if session.mode_config.mode == CombatMode::TurnBased
            && let Some(actor) = session.current_actor().cloned()
        {
            session.emit(CombatEventKind::TurnStarted { actor, turn: 1 });
        }
        session.update_outcome();
        Ok(session)
    }

    pub fn participants(&self) -> &BTreeMap<EntityId, Combatant> {
        &self.participants
    }
    pub fn mode_config(&self) -> CombatModeConfig {
        self.mode_config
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
        self.perform_action_with_pause(actor_id, ability, target_ids, false)
    }

    pub fn perform_action_with_pause(
        &mut self,
        actor_id: &EntityId,
        ability: &AbilityDefinition,
        target_ids: &[EntityId],
        simulation_paused: bool,
    ) -> Result<CombatActionResult, EngineError> {
        let mut no_resistance_roll = || Ok(1.0);
        self.perform_action_inner(
            actor_id,
            ability,
            target_ids,
            simulation_paused,
            false,
            &mut no_resistance_roll,
        )
    }

    pub fn perform_action_with_rng(
        &mut self,
        actor_id: &EntityId,
        ability: &AbilityDefinition,
        target_ids: &[EntityId],
        simulation_paused: bool,
        rolls: &mut dyn FnMut() -> Result<f64, EngineError>,
    ) -> Result<CombatActionResult, EngineError> {
        self.perform_action_inner(
            actor_id,
            ability,
            target_ids,
            simulation_paused,
            false,
            rolls,
        )
    }

    fn perform_action_inner(
        &mut self,
        actor_id: &EntityId,
        ability: &AbilityDefinition,
        target_ids: &[EntityId],
        simulation_paused: bool,
        batch_resolution: bool,
        rolls: &mut dyn FnMut() -> Result<f64, EngineError>,
    ) -> Result<CombatActionResult, EngineError> {
        self.ensure_active()?;
        let is_valid_actor = match self.mode_config.mode {
            CombatMode::TurnBased => self.current_actor() == Some(actor_id),
            CombatMode::ActiveTimeBattle => self.atb_ready.front() == Some(actor_id),
            CombatMode::RealTimeWithPause => simulation_paused,
            CombatMode::RealTimeDiscrete => true,
            CombatMode::TacticalGrid | CombatMode::TheaterOfTheMind => batch_resolution,
        };
        if !is_valid_actor {
            let code = match self.mode_config.mode {
                CombatMode::TurnBased => "COMBAT_NOT_ACTORS_TURN",
                CombatMode::ActiveTimeBattle => "COMBAT_ACTOR_NOT_READY",
                CombatMode::RealTimeWithPause => "COMBAT_SIMULATION_NOT_PAUSED",
                CombatMode::TacticalGrid | CombatMode::TheaterOfTheMind => {
                    "COMBAT_ACTION_REQUIRES_BATCH"
                }
                _ => "COMBAT_MODE_ACTION_UNAVAILABLE",
            };
            return Err(EngineError::validation(
                code,
                format!("participant {actor_id} is not ready to act in this combat mode"),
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
            let resolved = resolve_effects_with_resistance_rolls(
                Some(actor_id.clone()),
                target_id,
                &ability.effects,
                &mut target.state,
                rolls,
            )?;
            trace.extend(resolved.trace);
            effect_events.extend(resolved.events);
        }
        for event in effect_events {
            self.emit(CombatEventKind::Effect(event));
        }
        if self.mode_config.mode == CombatMode::ActiveTimeBattle {
            self.tick_statuses(actor_id, StatusTickTiming::EndOfTurn)?;
        }
        self.emit_new_defeats();
        self.update_outcome();
        if self.mode_config.mode == CombatMode::ActiveTimeBattle {
            self.atb_ready.pop_front();
            self.atb_scheduler.reset(actor_id);
            self.atb_ready.retain(|ready| {
                self.participants
                    .get(ready)
                    .is_some_and(|participant| !participant.is_defeated())
            });
        }
        Ok(CombatActionResult {
            events: self.events[event_start..].to_vec(),
            trace,
            status: self.status,
        })
    }

    pub fn perform_action_with_positioning(
        &mut self,
        resolver: &dyn PositioningResolver,
        positions: &BTreeMap<EntityId, CombatPosition>,
        actor_id: &EntityId,
        ability: &AbilityDefinition,
        target_ids: &[EntityId],
        simulation_paused: bool,
    ) -> Result<CombatActionResult, EngineError> {
        resolver.validate_targets(actor_id, target_ids, positions)?;
        self.perform_action_with_pause(actor_id, ability, target_ids, simulation_paused)
    }

    pub fn begin_action_batch(&mut self) -> Result<(), EngineError> {
        self.ensure_active()?;
        if !matches!(
            self.mode_config.mode,
            CombatMode::TacticalGrid | CombatMode::TheaterOfTheMind
        ) {
            return Err(EngineError::validation(
                "COMBAT_BATCH_UNSUPPORTED",
                "explicit action batches are only available for tactical grid and theater of the mind modes",
            ));
        }
        if self.batch_open {
            return Err(EngineError::validation(
                "COMBAT_BATCH_ALREADY_OPEN",
                "an action batch is already open",
            ));
        }
        self.batch_open = true;
        self.pending_actions.clear();
        Ok(())
    }

    pub fn queue_action(
        &mut self,
        actor_id: EntityId,
        ability: AbilityDefinition,
        target_ids: Vec<EntityId>,
    ) -> Result<u64, EngineError> {
        self.ensure_active()?;
        if !self.batch_open {
            return Err(EngineError::validation(
                "COMBAT_BATCH_NOT_OPEN",
                "begin an action batch before queueing actions",
            ));
        }
        let actor = self.participants.get(&actor_id).ok_or_else(|| {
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
        crate::ability::validate_targets(&ability, &actor_target, &targets)?;
        let sequence = u64::try_from(self.pending_actions.len()).map_err(|_| {
            EngineError::validation(
                "COMBAT_BATCH_SEQUENCE_OVERFLOW",
                "action batch contains too many queued actions",
            )
        })?;
        self.emit(CombatEventKind::ActionQueued {
            actor: actor_id.clone(),
            ability_id: ability.id.clone(),
            targets: target_ids.clone(),
            sequence,
        });
        self.pending_actions.push(PendingCombatAction {
            actor_id,
            ability,
            target_ids,
        });
        Ok(sequence)
    }

    pub fn queue_action_with_positioning(
        &mut self,
        resolver: &dyn PositioningResolver,
        positions: &BTreeMap<EntityId, CombatPosition>,
        actor_id: EntityId,
        ability: AbilityDefinition,
        target_ids: Vec<EntityId>,
    ) -> Result<u64, EngineError> {
        resolver.validate_targets(&actor_id, &target_ids, positions)?;
        self.queue_action(actor_id, ability, target_ids)
    }

    pub fn resolve_action_batch(&mut self) -> Result<Vec<CombatActionResult>, EngineError> {
        let mut no_resistance_roll = || Ok(1.0);
        self.resolve_action_batch_inner(&mut no_resistance_roll)
    }

    pub fn resolve_action_batch_with_rng(
        &mut self,
        rolls: &mut dyn FnMut() -> Result<f64, EngineError>,
    ) -> Result<Vec<CombatActionResult>, EngineError> {
        self.resolve_action_batch_inner(rolls)
    }

    fn resolve_action_batch_inner(
        &mut self,
        rolls: &mut dyn FnMut() -> Result<f64, EngineError>,
    ) -> Result<Vec<CombatActionResult>, EngineError> {
        self.ensure_active()?;
        if !self.batch_open {
            return Err(EngineError::validation(
                "COMBAT_BATCH_NOT_OPEN",
                "there is no open action batch to resolve",
            ));
        }
        let before = self.clone();
        let actions = std::mem::take(&mut self.pending_actions);
        self.batch_open = false;
        let mut results = Vec::new();
        for action in actions {
            if self.status != CombatStatus::Active {
                break;
            }
            match self.perform_action_inner(
                &action.actor_id,
                &action.ability,
                &action.target_ids,
                false,
                true,
                rolls,
            ) {
                Ok(result) => results.push(result),
                Err(error) => {
                    *self = before;
                    return Err(error);
                }
            }
        }
        Ok(results)
    }

    pub fn cancel_action_batch(&mut self) -> Result<usize, EngineError> {
        if !self.batch_open {
            return Err(EngineError::validation(
                "COMBAT_BATCH_NOT_OPEN",
                "there is no open action batch to cancel",
            ));
        }
        self.batch_open = false;
        Ok(std::mem::take(&mut self.pending_actions).len())
    }

    pub fn pending_action_count(&self) -> usize {
        self.pending_actions.len()
    }

    /// Advances an ATB clock by an integer number of milliseconds. Each actor
    /// enters the ready queue once per gauge fill; actions consume readiness in
    /// queue order and reset that actor's gauge.
    pub fn advance_time(&mut self, delta_ms: u64) -> Result<Vec<CombatEvent>, EngineError> {
        self.ensure_active()?;
        if self.mode_config.mode != CombatMode::ActiveTimeBattle {
            return Err(EngineError::validation(
                "COMBAT_MODE_HAS_NO_ATB_CLOCK",
                "advance_time is only available in active_time_battle mode",
            ));
        }
        let before = self.events.len();
        let ready =
            self.atb_scheduler
                .advance(delta_ms, &self.participants, self.mode_config.atb)?;
        let mut sub_tick_order = 0u32;
        for actor in ready {
            if self.status != CombatStatus::Active {
                break;
            }
            if let Some(participant) = self.participants.get_mut(&actor) {
                for runtime in participant.abilities.values_mut() {
                    runtime.tick_cooldown();
                }
            }
            self.tick_statuses(&actor, StatusTickTiming::StartOfTurn)?;
            self.emit_new_defeats();
            self.update_outcome();
            if self.status != CombatStatus::Active {
                break;
            }
            if self
                .participants
                .get(&actor)
                .is_none_or(Combatant::is_defeated)
            {
                continue;
            }
            self.atb_ready.push_back(actor.clone());
            self.emit(CombatEventKind::ActorReady {
                actor,
                sub_tick_order,
            });
            sub_tick_order = sub_tick_order.saturating_add(1);
        }
        Ok(self.events[before..].to_vec())
    }

    pub fn atb_ready_queue(&self) -> &VecDeque<EntityId> {
        &self.atb_ready
    }

    pub fn advance_turn(&mut self) -> Result<Vec<CombatEvent>, EngineError> {
        self.ensure_active()?;
        if self.mode_config.mode != CombatMode::TurnBased {
            return Err(EngineError::validation(
                "COMBAT_MODE_HAS_NO_TURN_ORDER",
                "advance_turn is only available in turn_based mode",
            ));
        }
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

/// Optional combat package that connects combat sessions to command, query,
/// event, tick, trace, and save lifecycles.
pub struct CombatModule;

impl CombatModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-combat", "0.1.0").on_register(register_combat_module)
    }
}

pub fn register_combat_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar.serializers_mut().register(
        "core:combat",
        1,
        |value| validate_combat_payload(value).map(|()| value.clone()),
        |value| validate_combat_payload(value).map(|()| value.clone()),
    )?;
    registrar
        .debug_traces_mut()
        .register("core:combat", |value| {
            if value.is_null() {
                return Ok(vec!["combat:inactive".into()]);
            }
            let session: CombatSession =
                serde_json::from_value(value.clone()).map_err(|error| {
                    EngineError::validation("COMBAT_STATE_INVALID", error.to_string())
                })?;
            Ok(vec![
                format!("combat:mode:{:?}", session.mode_config().mode),
                format!("combat:status:{:?}", session.status()),
                format!("combat:turn:{}", session.turn()),
            ])
        })?;

    registrar
        .commands_mut()
        .register("combat:start", |context, command| {
            if context
                .system_value("core:combat")
                .is_some_and(|value| !value.is_null())
            {
                return Err(EngineError::validation(
                    "COMBAT_ALREADY_ACTIVE",
                    "a combat session is already stored",
                ));
            }
            let participants: Vec<Combatant> =
                serde_json::from_value(command.payload().get("participants").cloned().ok_or_else(
                    || {
                        EngineError::validation(
                            "COMBAT_PARTICIPANTS_REQUIRED",
                            "combat:start requires participants",
                        )
                    },
                )?)
                .map_err(|error| {
                    EngineError::validation("COMBAT_PARTICIPANTS_INVALID", error.to_string())
                })?;
            let config = match command.payload().get("config") {
                Some(value) if !value.is_null() => {
                    serde_json::from_value(value.clone()).map_err(|error| {
                        EngineError::validation("COMBAT_CONFIG_INVALID", error.to_string())
                    })?
                }
                _ => context.default_combat_config(),
            };
            let session = CombatSession::start_with_config(participants, config)?;
            let events = session.events().to_vec();
            context.set_system_value(
                "core:combat",
                serde_json::to_value(session).map_err(|error| {
                    EngineError::internal("COMBAT_STATE_SERIALIZE_FAILED", error.to_string())
                })?,
            )?;
            emit_combat_events(context, events)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:perform_action", |context, command| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            let actor_id = parse_entity_id(command.payload(), "actor_id")?;
            let ability_value = resolve_ability_value(command.payload(), |id| {
                context
                    .content_entry(id)
                    .filter(|entry| entry.kind() == "ability")
                    .map(|entry| entry.data().clone())
            })?;
            let ability: AbilityDefinition =
                serde_json::from_value(ability_value).map_err(|error| {
                    EngineError::validation("COMBAT_ABILITY_INVALID", error.to_string())
                })?;
            let target_ids = parse_entity_ids(command.payload().get("target_ids"))?;
            let paused = context.is_paused();
            let result = {
                let mut rolls = || context.next_random_unit_f64();
                session.perform_action_with_rng(
                    &actor_id,
                    &ability,
                    &target_ids,
                    paused,
                    &mut rolls,
                )?
            };
            for entry in &result.trace {
                context.trace.push(format!("combat:{entry}"));
            }
            let events = result.events;
            store_combat_session(context, session)?;
            emit_combat_events(context, events)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:advance_turn", |context, _| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            let events = session.advance_turn()?;
            store_combat_session(context, session)?;
            emit_combat_events(context, events)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:begin_batch", |context, _| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            session.begin_action_batch()?;
            store_combat_session(context, session).map(|()| CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:queue_action", |context, command| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            let actor_id = parse_entity_id(command.payload(), "actor_id")?;
            let ability_value = resolve_ability_value(command.payload(), |id| {
                context
                    .content_entry(id)
                    .filter(|entry| entry.kind() == "ability")
                    .map(|entry| entry.data().clone())
            })?;
            let ability: AbilityDefinition =
                serde_json::from_value(ability_value).map_err(|error| {
                    EngineError::validation("COMBAT_ABILITY_INVALID", error.to_string())
                })?;
            let target_ids = parse_entity_ids(command.payload().get("target_ids"))?;
            session.queue_action(actor_id, ability, target_ids)?;
            store_combat_session(context, session)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:resolve_batch", |context, _| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            let results = {
                let mut rolls = || context.next_random_unit_f64();
                session.resolve_action_batch_with_rng(&mut rolls)?
            };
            let events = results
                .into_iter()
                .flat_map(|result| result.events)
                .collect();
            store_combat_session(context, session)?;
            emit_combat_events(context, events)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:cancel_batch", |context, _| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            let cancelled = session.cancel_action_batch()?;
            store_combat_session(context, session)?;
            context.emit(
                "combat.batch_cancelled",
                serde_json::json!({"cancelled":cancelled}),
            )?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("combat:register_status", |context, command| {
            let mut session = load_combat_session(context.system_value("core:combat"))?;
            let definition: StatusEffectDefinition =
                serde_json::from_value(command.payload().get("definition").cloned().ok_or_else(
                    || {
                        EngineError::validation(
                            "COMBAT_STATUS_REQUIRED",
                            "combat:register_status requires a definition",
                        )
                    },
                )?)
                .map_err(|error| {
                    EngineError::validation("COMBAT_STATUS_INVALID", error.to_string())
                })?;
            session.register_status(definition)?;
            store_combat_session(context, session)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .queries_mut()
        .register("combat:state", |context, _| {
            Ok(context
                .system_value("core:combat")
                .cloned()
                .unwrap_or(Value::Null))
        })?;
    registrar.queries_mut().register("combat:status", |context, _| {
        let Some(value) = context.system_value("core:combat").filter(|value| !value.is_null()) else {
            return Ok(serde_json::json!({"active":false}));
        };
        let session: CombatSession = serde_json::from_value(value.clone()).map_err(|error| EngineError::validation("COMBAT_STATE_INVALID", error.to_string()))?;
        Ok(serde_json::json!({"active":session.status() == CombatStatus::Active,"status":session.status(),"turn":session.turn(),"winning_team":session.winning_team()}))
    })?;

    registrar
        .tick_handlers_mut()
        .register("combat:atb_clock", |context| {
            let Some(value) = context
                .system_value("core:combat")
                .filter(|value| !value.is_null())
                .cloned()
            else {
                return Ok(());
            };
            let mut session: CombatSession = serde_json::from_value(value).map_err(|error| {
                EngineError::validation("COMBAT_STATE_INVALID", error.to_string())
            })?;
            if session.mode_config().mode == CombatMode::ActiveTimeBattle {
                let events = session.advance_time(context.tick_delta_ms())?;
                store_combat_session(context, session)?;
                emit_combat_events(context, events)?;
            }
            Ok(())
        })?;
    Ok(())
}

fn validate_combat_payload(value: &serde_json::Value) -> Result<(), EngineError> {
    if value.is_null() {
        return Ok(());
    }
    let _: CombatSession = serde_json::from_value(value.clone())
        .map_err(|error| EngineError::validation("COMBAT_STATE_INVALID", error.to_string()))?;
    Ok(())
}

fn load_combat_session(value: Option<&serde_json::Value>) -> Result<CombatSession, EngineError> {
    let value = value.filter(|value| !value.is_null()).ok_or_else(|| {
        EngineError::validation("COMBAT_NOT_ACTIVE", "no combat session is active")
    })?;
    serde_json::from_value(value.clone())
        .map_err(|error| EngineError::validation("COMBAT_STATE_INVALID", error.to_string()))
}

fn store_combat_session(
    context: &mut crate::command::CommandContext<'_>,
    session: CombatSession,
) -> Result<(), EngineError> {
    let value = serde_json::to_value(session).map_err(|error| {
        EngineError::internal("COMBAT_STATE_SERIALIZE_FAILED", error.to_string())
    })?;
    context.set_system_value("core:combat", value)
}

fn emit_combat_events(
    context: &mut crate::command::CommandContext<'_>,
    events: Vec<CombatEvent>,
) -> Result<(), EngineError> {
    for event in events {
        context.emit(
            "combat.event",
            serde_json::to_value(event).map_err(|error| {
                EngineError::internal("COMBAT_EVENT_SERIALIZE_FAILED", error.to_string())
            })?,
        )?;
    }
    Ok(())
}

fn parse_entity_id(payload: &serde_json::Value, key: &str) -> Result<EntityId, EngineError> {
    let value = payload
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "COMBAT_COMMAND_ARGUMENT_INVALID",
                format!("combat command requires {key}"),
            )
        })?;
    EntityId::try_new(value.to_owned())
}

fn parse_entity_ids(value: Option<&serde_json::Value>) -> Result<Vec<EntityId>, EngineError> {
    let values = value.and_then(serde_json::Value::as_array).ok_or_else(|| {
        EngineError::validation(
            "COMBAT_COMMAND_ARGUMENT_INVALID",
            "combat command requires target_ids array",
        )
    })?;
    values
        .iter()
        .map(|value| {
            let value = value
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    EngineError::validation(
                        "COMBAT_COMMAND_ARGUMENT_INVALID",
                        "target IDs must be non-empty strings",
                    )
                })?;
            EntityId::try_new(value.to_owned())
        })
        .collect()
}

fn resolve_ability_value(
    payload: &serde_json::Value,
    mut lookup: impl FnMut(&str) -> Option<serde_json::Value>,
) -> Result<serde_json::Value, EngineError> {
    if let Some(value) = payload.get("ability") {
        return Ok(value.clone());
    }
    let ability_id = payload
        .get("ability_id")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "COMBAT_ABILITY_REQUIRED",
                "combat action requires an ability definition or ability_id",
            )
        })?;
    lookup(ability_id).ok_or_else(|| {
        EngineError::validation(
            "COMBAT_ABILITY_UNKNOWN",
            format!("ability {ability_id} does not exist in content"),
        )
    })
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

    #[test]
    fn combat_mode_configuration_rejects_unknown_modes_and_invalid_atb_settings() {
        assert!(serde_json::from_str::<CombatMode>("\"unsupported\"").is_err());
        let config = CombatModeConfig {
            mode: CombatMode::ActiveTimeBattle,
            format: CombatFormat::Party,
            atb: AtbSettings {
                gauge_per_initiative_ms: 0,
                ready_threshold: 100,
            },
        };
        assert_eq!(
            config.validate().unwrap_err().code(),
            "COMBAT_ATB_CONFIG_INVALID"
        );
    }

    #[test]
    fn one_on_one_requires_exactly_two_opposing_participants() {
        let config = CombatModeConfig {
            format: CombatFormat::OneOnOne,
            ..Default::default()
        };
        assert!(
            CombatSession::start_with_config(
                vec![
                    fighter("hero", "blue", 10, 20.0),
                    fighter("rival", "red", 10, 20.0)
                ],
                config,
            )
            .is_ok()
        );
        assert_eq!(
            CombatSession::start_with_config(
                vec![
                    fighter("hero", "blue", 10, 20.0),
                    fighter("ally", "blue", 8, 20.0)
                ],
                config,
            )
            .unwrap_err()
            .code(),
            "COMBAT_FORMAT_ONE_ON_ONE_INVALID"
        );
    }

    #[test]
    fn atb_uses_exact_sub_tick_order_and_round_trips_scheduler_state() {
        let config = CombatModeConfig {
            mode: CombatMode::ActiveTimeBattle,
            atb: AtbSettings {
                gauge_per_initiative_ms: 1,
                ready_threshold: 100,
            },
            ..Default::default()
        };
        let mut session = CombatSession::start_with_config(
            vec![
                fighter("slow", "red", 5, 20.0),
                fighter("fast", "blue", 10, 20.0),
            ],
            config,
        )
        .unwrap();
        let events = session.advance_time(20).unwrap();
        assert_eq!(
            session
                .atb_ready_queue()
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec![EntityId::new("fast"), EntityId::new("slow")]
        );
        assert!(matches!(
            &events[0].kind,
            CombatEventKind::ActorReady {
                actor,
                sub_tick_order: 0
            } if actor == &EntityId::new("fast")
        ));
        let encoded = serde_json::to_string(&session).unwrap();
        let restored: CombatSession = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored, session);

        let mut legacy: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        legacy.as_object_mut().unwrap().remove("mode_config");
        let restored_legacy: CombatSession = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored_legacy.mode_config(), CombatModeConfig::default());
    }

    #[test]
    fn atb_ready_event_order_is_local_to_each_advance() {
        let config = CombatModeConfig {
            mode: CombatMode::ActiveTimeBattle,
            atb: AtbSettings {
                gauge_per_initiative_ms: 1,
                ready_threshold: 10,
            },
            ..Default::default()
        };
        let mut session = CombatSession::start_with_config(
            vec![
                fighter("fast", "blue", 10, 20.0),
                fighter("slow", "red", 5, 20.0),
            ],
            config,
        )
        .unwrap();
        let first = session.advance_time(1).unwrap();
        assert!(matches!(
            &first[0].kind,
            CombatEventKind::ActorReady {
                sub_tick_order: 0,
                ..
            }
        ));
        let second = session.advance_time(1).unwrap();
        assert!(matches!(
            &second[0].kind,
            CombatEventKind::ActorReady {
                sub_tick_order: 0,
                ..
            }
        ));
    }

    #[test]
    fn atb_stops_processing_ready_actors_after_combat_ends() {
        let config = CombatModeConfig {
            mode: CombatMode::ActiveTimeBattle,
            atb: AtbSettings {
                gauge_per_initiative_ms: 1,
                ready_threshold: 10,
            },
            ..Default::default()
        };
        let mut session = CombatSession::start_with_config(
            vec![
                fighter("a-wolf", "red", 10, 5.0),
                fighter("b-hero", "blue", 10, 20.0),
                fighter("c-ally", "blue", 10, 20.0),
            ],
            config,
        )
        .unwrap();
        let mut burning = StatusEffectDefinition::new("burn", Some(2));
        burning.tick_timing = StatusTickTiming::StartOfTurn;
        burning.periodic_effect = Some(PeriodicEffect::Damage {
            amount: 5.0,
            damage_type: "fire".into(),
        });
        session.register_status(burning.clone()).unwrap();
        session
            .participants
            .get_mut(&EntityId::new("a-wolf"))
            .unwrap()
            .state
            .statuses
            .apply(
                &burning,
                Some(EntityId::new("b-hero")),
                EntityId::new("a-wolf"),
            )
            .unwrap();

        let events = session.advance_time(1).unwrap();
        assert_eq!(session.status(), CombatStatus::Victory);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.kind, CombatEventKind::ActorReady { .. }))
                .count(),
            0
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.kind, CombatEventKind::StatusTick { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn atb_action_consumes_readiness_and_removes_participants_defeated_in_the_batch() {
        let config = CombatModeConfig {
            mode: CombatMode::ActiveTimeBattle,
            atb: AtbSettings {
                gauge_per_initiative_ms: 1,
                ready_threshold: 10,
            },
            ..Default::default()
        };
        let mut session = CombatSession::start_with_config(
            vec![
                fighter("hero", "blue", 10, 20.0),
                fighter("wolf", "red", 5, 5.0),
            ],
            config,
        )
        .unwrap();
        session.advance_time(2).unwrap();
        let mut strike = AbilityDefinition::new("strike");
        strike.effects.push(Effect::Damage {
            amount: 5.0,
            damage_type: "physical".into(),
        });
        session
            .perform_action(&EntityId::new("hero"), &strike, &[EntityId::new("wolf")])
            .unwrap();
        assert!(session.atb_ready_queue().is_empty());
        assert_eq!(session.status(), CombatStatus::Victory);
    }

    #[test]
    fn real_time_action_boundaries_and_pause_semantics_are_explicit() {
        assert_eq!(
            CombatMode::RealTimeWithPause.action_boundary(),
            CombatActionBoundary::PausedInput
        );
        assert!(CombatMode::RealTimeWithPause.pauses_simulation());
        assert_eq!(
            CombatMode::RealTimeDiscrete.action_boundary(),
            CombatActionBoundary::NextTick
        );
        assert!(!CombatMode::RealTimeDiscrete.pauses_simulation());
    }

    #[test]
    fn positioning_resolver_receives_game_owned_grid_and_theater_positions() {
        struct AcceptProvidedPositions;
        impl PositioningResolver for AcceptProvidedPositions {
            fn validate_targets(
                &self,
                actor: &EntityId,
                targets: &[EntityId],
                positions: &BTreeMap<EntityId, CombatPosition>,
            ) -> Result<(), EngineError> {
                if positions.contains_key(actor)
                    && targets.iter().all(|target| positions.contains_key(target))
                {
                    Ok(())
                } else {
                    Err(EngineError::validation(
                        "COMBAT_POSITION_MISSING",
                        "position data is incomplete",
                    ))
                }
            }
        }

        let actor = EntityId::new("hero");
        let target = EntityId::new("wolf");
        let positions = BTreeMap::from([
            (actor.clone(), CombatPosition::Grid { x: 1, y: 2 }),
            (
                target.clone(),
                CombatPosition::Theater {
                    zone: "clearing".into(),
                    detail: "behind cover".into(),
                },
            ),
        ]);
        AcceptProvidedPositions
            .validate_targets(&actor, &[target], &positions)
            .unwrap();
    }
}
