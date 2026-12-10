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
    #[serde(default)]
    pub dispel_tags: BTreeSet<String>,
    #[serde(default)]
    pub dispel_resistance: f64,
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
            dispel_tags: BTreeSet::new(),
            dispel_resistance: 0.0,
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
        if !self.dispel_resistance.is_finite() || !(0.0..=1.0).contains(&self.dispel_resistance) {
            return Err(EngineError::validation(
                "STATUS_DISPEL_RESISTANCE_INVALID",
                "status dispel resistance must be between zero and one",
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
    #[serde(default)]
    pub tags: BTreeSet<String>,
    #[serde(default)]
    pub dispel_tags: BTreeSet<String>,
    #[serde(default)]
    pub dispel_resistance: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusTick {
    pub status_id: String,
    pub source: Option<EntityId>,
    pub target: EntityId,
    pub stacks: u32,
    pub effect: Option<PeriodicEffect>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusExpired {
    pub status_id: String,
    pub source: Option<EntityId>,
    pub target: EntityId,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusTickResolution {
    pub ticks: Vec<StatusTick>,
    pub expired: Vec<StatusExpired>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StatusDispelOutcome {
    Removed(ActiveStatus),
    Resisted { status_id: String, resistance: f64 },
    NotFound { status_id: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusCollection {
    active: BTreeMap<String, ActiveStatus>,
    immunities: BTreeSet<String>,
    #[serde(default)]
    status_resistance: BTreeMap<String, f64>,
    #[serde(default)]
    tag_resistance: BTreeMap<String, f64>,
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

    pub fn set_status_resistance(
        &mut self,
        status_id: impl Into<String>,
        resistance: f64,
    ) -> Result<(), EngineError> {
        validate_resistance(resistance)?;
        let id = status_id.into();
        if id.trim().is_empty() {
            return Err(EngineError::validation(
                "STATUS_RESISTANCE_INVALID",
                "status id must not be empty",
            ));
        }
        if resistance == 0.0 {
            self.status_resistance.remove(&id);
        } else {
            self.status_resistance.insert(id, resistance);
        }
        Ok(())
    }

    pub fn set_tag_resistance(
        &mut self,
        tag: impl Into<String>,
        resistance: f64,
    ) -> Result<(), EngineError> {
        validate_resistance(resistance)?;
        let tag = tag.into();
        if tag.trim().is_empty() {
            return Err(EngineError::validation(
                "STATUS_RESISTANCE_INVALID",
                "status tag must not be empty",
            ));
        }
        if resistance == 0.0 {
            self.tag_resistance.remove(&tag);
        } else {
            self.tag_resistance.insert(tag, resistance);
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        definition: &StatusEffectDefinition,
        source: Option<EntityId>,
        target: EntityId,
    ) -> Result<bool, EngineError> {
        // Legacy callers have no seeded roll to supply. Preserve their prior
        // deterministic behavior; engine callers should use the roll-aware API.
        self.apply_inner(definition, source, target, None)
    }

    /// Applies a status using a caller-supplied deterministic roll in [0, 1].
    /// The engine should derive and record this roll from its seeded RNG.
    pub fn apply_with_resistance_roll(
        &mut self,
        definition: &StatusEffectDefinition,
        source: Option<EntityId>,
        target: EntityId,
        resistance_roll: f64,
    ) -> Result<bool, EngineError> {
        validate_roll(resistance_roll)?;
        self.apply_inner(definition, source, target, Some(resistance_roll))
    }

    fn apply_inner(
        &mut self,
        definition: &StatusEffectDefinition,
        source: Option<EntityId>,
        target: EntityId,
        resistance_roll: Option<f64>,
    ) -> Result<bool, EngineError> {
        definition.validate()?;
        if self.immunities.contains(&definition.id) {
            return Ok(false);
        }
        let resistance = self
            .status_resistance
            .get(&definition.id)
            .copied()
            .unwrap_or(0.0)
            .max(
                definition
                    .tags
                    .iter()
                    .filter_map(|tag| self.tag_resistance.get(tag).copied())
                    .fold(0.0, f64::max),
            );
        if resistance_roll.is_some_and(|roll| roll < resistance) {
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
                        tags: definition.tags.clone(),
                        dispel_tags: definition.dispel_tags.clone(),
                        dispel_resistance: definition.dispel_resistance,
                    },
                );
            }
            Some(active) => match definition.stacking {
                StatusStackingRule::Ignore => return Ok(false),
                StatusStackingRule::Refresh => {
                    active.remaining_turns = definition.duration;
                    active.source = source;
                    active.tags = definition.tags.clone();
                    active.dispel_tags = definition.dispel_tags.clone();
                    active.dispel_resistance = definition.dispel_resistance;
                }
                StatusStackingRule::Add => {
                    active.stacks = active.stacks.saturating_add(1).min(definition.max_stacks);
                    active.remaining_turns = definition.duration;
                    active.source = source;
                    active.tags = definition.tags.clone();
                    active.dispel_tags = definition.dispel_tags.clone();
                    active.dispel_resistance = definition.dispel_resistance;
                }
                StatusStackingRule::Replace => {
                    *active = ActiveStatus {
                        status_id: definition.id.clone(),
                        source,
                        target,
                        remaining_turns: definition.duration,
                        stacks: 1,
                        tags: definition.tags.clone(),
                        dispel_tags: definition.dispel_tags.clone(),
                        dispel_resistance: definition.dispel_resistance,
                    };
                }
            },
        }
        Ok(true)
    }

    pub fn dispel(
        &mut self,
        status_id: &str,
        resistance_roll: f64,
    ) -> Result<StatusDispelOutcome, EngineError> {
        validate_roll(resistance_roll)?;
        let Some(active) = self.active.get(status_id) else {
            return Ok(StatusDispelOutcome::NotFound {
                status_id: status_id.to_owned(),
            });
        };
        if resistance_roll < active.dispel_resistance {
            return Ok(StatusDispelOutcome::Resisted {
                status_id: status_id.to_owned(),
                resistance: active.dispel_resistance,
            });
        }
        Ok(StatusDispelOutcome::Removed(
            self.active
                .remove(status_id)
                .expect("status was checked above"),
        ))
    }

    pub fn dispel_by_tag(
        &mut self,
        dispel_tag: &str,
        resistance_roll: f64,
    ) -> Result<Vec<StatusDispelOutcome>, EngineError> {
        validate_roll(resistance_roll)?;
        let ids = self
            .active
            .iter()
            .filter_map(|(id, active)| {
                active
                    .dispel_tags
                    .contains(dispel_tag)
                    .then_some(id.clone())
            })
            .collect::<Vec<_>>();
        let mut outcomes = Vec::with_capacity(ids.len());
        for id in ids {
            outcomes.push(self.dispel(&id, resistance_roll)?);
        }
        Ok(outcomes)
    }

    pub fn remove(&mut self, status_id: &str) -> Option<ActiveStatus> {
        self.active.remove(status_id)
    }

    pub fn tick(
        &mut self,
        timing: StatusTickTiming,
        definitions: &BTreeMap<String, StatusEffectDefinition>,
    ) -> Vec<StatusTick> {
        self.tick_with_events(timing, definitions).ticks
    }

    pub fn tick_with_events(
        &mut self,
        timing: StatusTickTiming,
        definitions: &BTreeMap<String, StatusEffectDefinition>,
    ) -> StatusTickResolution {
        let ids = self.active.keys().cloned().collect::<Vec<_>>();
        let mut resolution = StatusTickResolution::default();
        let mut expired_ids = Vec::new();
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
            resolution.ticks.push(StatusTick {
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
                resolution.expired.push(StatusExpired {
                    status_id: id.clone(),
                    source: active.source.clone(),
                    target: active.target.clone(),
                });
                expired_ids.push(id);
            }
        }
        for id in expired_ids {
            self.active.remove(&id);
        }
        resolution
    }
}

fn validate_resistance(resistance: f64) -> Result<(), EngineError> {
    if resistance.is_finite() && (0.0..=1.0).contains(&resistance) {
        Ok(())
    } else {
        Err(EngineError::validation(
            "STATUS_RESISTANCE_INVALID",
            "status resistance must be between zero and one",
        ))
    }
}

fn validate_roll(roll: f64) -> Result<(), EngineError> {
    if roll.is_finite() && (0.0..1.0).contains(&roll) {
        Ok(())
    } else {
        Err(EngineError::validation(
            "STATUS_ROLL_INVALID",
            "status resolution roll must be between zero inclusive and one exclusive",
        ))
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

    #[test]
    fn status_resistance_and_dispel_are_deterministic_and_tagged() {
        let mut definition = StatusEffectDefinition::new("poison", Some(3));
        definition.tags.insert("poison".into());
        definition.dispel_tags.insert("cleanse".into());
        definition.dispel_resistance = 0.25;
        let mut statuses = StatusCollection::default();
        statuses.set_tag_resistance("poison", 0.5).unwrap();
        let target = EntityId::new("target");
        assert!(
            !statuses
                .apply_with_resistance_roll(&definition, None, target.clone(), 0.4)
                .unwrap()
        );
        assert!(
            statuses
                .apply_with_resistance_roll(&definition, None, target, 0.8)
                .unwrap()
        );
        assert!(matches!(
            statuses.dispel("poison", 0.1).unwrap(),
            StatusDispelOutcome::Resisted { .. }
        ));
        assert_eq!(statuses.dispel_by_tag("cleanse", 0.9).unwrap().len(), 1);
        assert!(!statuses.contains("poison"));
    }

    #[test]
    fn expiration_is_returned_as_an_event_before_status_removal() {
        let definition = StatusEffectDefinition::new("ward", Some(1));
        let mut statuses = StatusCollection::default();
        let target = EntityId::new("target");
        statuses.apply(&definition, None, target.clone()).unwrap();
        let definitions = BTreeMap::from([("ward".into(), definition)]);
        let result = statuses.tick_with_events(StatusTickTiming::EndOfTurn, &definitions);
        assert_eq!(result.ticks.len(), 1);
        assert_eq!(result.expired.len(), 1);
        assert_eq!(result.expired[0].status_id, "ward");
        assert_eq!(result.expired[0].target, target);
        assert!(!statuses.contains("ward"));
    }
}
