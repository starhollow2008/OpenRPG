use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{engine::EngineError, entity::EntityId};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum StatusStackingRule {
    #[default]
    Refresh,
    Add,
    Replace,
    Ignore,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum StatusTickTiming {
    StartOfTurn,
    #[default]
    EndOfTurn,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PeriodicEffect {
    Damage { amount: f64, damage_type: String },
    Heal { amount: f64 },
    Resource { resource: String, amount: f64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusEffectDefinition {
    pub id: String,
    pub duration: Option<u32>,
    pub max_stacks: u32,
    pub stacking: StatusStackingRule,
    pub tick_timing: StatusTickTiming,
    pub periodic_effect: Option<PeriodicEffect>,
    pub tags: BTreeSet<String>,
}

impl StatusEffectDefinition {
    pub fn new(id: impl Into<String>, duration: Option<u32>) -> Self {
        Self {
            id: id.into(),
            duration,
            max_stacks: 1,
            stacking: StatusStackingRule::Refresh,
            tick_timing: StatusTickTiming::EndOfTurn,
            periodic_effect: None,
            tags: BTreeSet::new(),
        }
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.id.trim().is_empty() || self.max_stacks == 0 {
            return Err(EngineError::validation(
                "STATUS_DEFINITION_INVALID",
                "status id must be non-empty and max_stacks must be greater than zero",
            ));
        }
        if self.duration == Some(0) {
            return Err(EngineError::validation(
                "STATUS_DURATION_INVALID",
                "status duration must be positive or infinite",
            ));
        }
        if let Some(effect) = &self.periodic_effect {
            let valid = match effect {
                PeriodicEffect::Damage { amount, .. } | PeriodicEffect::Heal { amount } => {
                    amount.is_finite() && *amount >= 0.0
                }
                PeriodicEffect::Resource { amount, .. } => amount.is_finite(),
            };
            if !valid {
                return Err(EngineError::validation(
                    "STATUS_PERIODIC_EFFECT_INVALID",
                    "periodic damage and healing must be finite and non-negative; resource changes must be finite",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActiveStatus {
    pub status_id: String,
    pub source: Option<EntityId>,
    pub target: EntityId,
    pub remaining_turns: Option<u32>,
    pub stacks: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusTick {
    pub status_id: String,
    pub source: Option<EntityId>,
    pub target: EntityId,
    pub stacks: u32,
    pub effect: Option<PeriodicEffect>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusCollection {
    active: BTreeMap<String, ActiveStatus>,
    immunities: BTreeSet<String>,
}

impl StatusCollection {
    pub fn active(&self) -> &BTreeMap<String, ActiveStatus> {
        &self.active
    }

    pub fn contains(&self, status_id: &str) -> bool {
        self.active.contains_key(status_id)
    }

    pub fn set_immune(&mut self, status_id: impl Into<String>, immune: bool) {
        let id = status_id.into();
        if immune {
            self.immunities.insert(id);
        } else {
            self.immunities.remove(&id);
        }
    }

    pub fn apply(
        &mut self,
        definition: &StatusEffectDefinition,
        source: Option<EntityId>,
        target: EntityId,
    ) -> Result<bool, EngineError> {
        definition.validate()?;
        if self.immunities.contains(&definition.id) {
            return Ok(false);
        }
        match self.active.get_mut(&definition.id) {
            None => {
                self.active.insert(
                    definition.id.clone(),
                    ActiveStatus {
                        status_id: definition.id.clone(),
                        source,
                        target,
                        remaining_turns: definition.duration,
                        stacks: 1,
                    },
                );
            }
            Some(active) => match definition.stacking {
                StatusStackingRule::Ignore => return Ok(false),
                StatusStackingRule::Refresh => {
                    active.remaining_turns = definition.duration;
                    active.source = source;
                }
                StatusStackingRule::Add => {
                    active.stacks = active.stacks.saturating_add(1).min(definition.max_stacks);
                    active.remaining_turns = definition.duration;
                    active.source = source;
                }
                StatusStackingRule::Replace => {
                    *active = ActiveStatus {
                        status_id: definition.id.clone(),
                        source,
                        target,
                        remaining_turns: definition.duration,
                        stacks: 1,
                    };
                }
            },
        }
        Ok(true)
    }

    pub fn remove(&mut self, status_id: &str) -> Option<ActiveStatus> {
        self.active.remove(status_id)
    }

    pub fn tick(
        &mut self,
        timing: StatusTickTiming,
        definitions: &BTreeMap<String, StatusEffectDefinition>,
    ) -> Vec<StatusTick> {
        let ids = self.active.keys().cloned().collect::<Vec<_>>();
        let mut ticks = Vec::new();
        for id in ids {
            let Some(definition) = definitions.get(&id) else {
                continue;
            };
            if definition.tick_timing != timing {
                continue;
            }
            let Some(active) = self.active.get_mut(&id) else {
                continue;
            };
            ticks.push(StatusTick {
                status_id: id.clone(),
                source: active.source.clone(),
                target: active.target.clone(),
                stacks: active.stacks,
                effect: definition.periodic_effect.clone(),
            });
            let expired = if let Some(remaining) = &mut active.remaining_turns {
                *remaining = remaining.saturating_sub(1);
                *remaining == 0
            } else {
                false
            };
            if expired {
                self.active.remove(&id);
            }
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_stacking_caps_and_refreshes_duration() {
        let mut definition = StatusEffectDefinition::new("burn", Some(2));
        definition.stacking = StatusStackingRule::Add;
        definition.max_stacks = 3;
        let mut statuses = StatusCollection::default();
        let target = EntityId::new("target");
        for _ in 0..5 {
            statuses.apply(&definition, None, target.clone()).unwrap();
        }
        assert_eq!(statuses.active()["burn"].stacks, 3);
        assert_eq!(statuses.active()["burn"].remaining_turns, Some(2));
    }

    #[test]
    fn immunity_prevents_application_and_expiration_occurs_after_tick() {
        let definition = StatusEffectDefinition::new("ward", Some(1));
        let mut statuses = StatusCollection::default();
        statuses.set_immune("ward", true);
        assert!(
            !statuses
                .apply(&definition, None, EntityId::new("a"))
                .unwrap()
        );
        statuses.set_immune("ward", false);
        statuses
            .apply(&definition, None, EntityId::new("a"))
            .unwrap();
        let definitions = BTreeMap::from([("ward".into(), definition)]);
        assert_eq!(
            statuses
                .tick(StatusTickTiming::EndOfTurn, &definitions)
                .len(),
            1
        );
        assert!(!statuses.contains("ward"));
    }
}
