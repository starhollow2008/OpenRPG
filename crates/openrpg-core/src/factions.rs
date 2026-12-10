//! Deterministic faction membership, reputation, and relationship rules.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::command::CommandOutcome;
use crate::engine::{EngineError, ModuleRegistrar};
use crate::module::ModuleDescriptor;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FactionDefinition {
    pub id: String,
    pub name_key: String,
    #[serde(default)]
    pub reputation_min: i64,
    #[serde(default = "default_reputation_max")]
    pub reputation_max: i64,
    #[serde(default)]
    pub thresholds: Vec<ReputationThreshold>,
}

fn default_reputation_max() -> i64 {
    100
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReputationThreshold {
    pub id: String,
    pub minimum: i64,
    pub relationship: RelationshipState,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipState {
    Hostile,
    Unfriendly,
    Neutral,
    Friendly,
    Allied,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FactionMembership {
    pub entity_id: String,
    pub faction_id: String,
    pub rank: Option<String>,
    pub joined_at: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FactionRelation {
    pub faction_a: String,
    pub faction_b: String,
    pub relationship: RelationshipState,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FactionState {
    definitions: BTreeMap<String, FactionDefinition>,
    memberships: BTreeMap<String, FactionMembership>,
    reputations: BTreeMap<String, i64>,
    relations: BTreeMap<String, RelationshipState>,
}

impl FactionDefinition {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.id.trim().is_empty()
            || self.name_key.trim().is_empty()
            || self.reputation_min > self.reputation_max
        {
            return Err(faction_error(
                "FACTION_DEFINITION_INVALID",
                format!(
                    "faction {} has invalid id, name key, or reputation bounds",
                    self.id
                ),
            ));
        }
        let mut ids = BTreeSet::new();
        let mut previous = None;
        for threshold in &self.thresholds {
            if threshold.id.trim().is_empty()
                || !ids.insert(&threshold.id)
                || threshold.minimum < self.reputation_min
                || threshold.minimum > self.reputation_max
                || previous.is_some_and(|value| value >= threshold.minimum)
            {
                return Err(faction_error(
                    "FACTION_THRESHOLD_INVALID",
                    format!(
                        "faction {} thresholds must have unique ids and strictly increasing values within reputation bounds",
                        self.id
                    ),
                ));
            }
            previous = Some(threshold.minimum);
        }
        Ok(())
    }

    pub fn relationship_at(&self, reputation: i64) -> RelationshipState {
        self.thresholds
            .iter()
            .rev()
            .find(|threshold| reputation >= threshold.minimum)
            .map(|threshold| threshold.relationship)
            .unwrap_or(RelationshipState::Neutral)
    }
}

impl FactionState {
    pub fn register(&mut self, definition: FactionDefinition) -> Result<(), EngineError> {
        definition.validate()?;
        if self.definitions.contains_key(&definition.id) {
            return Err(faction_error(
                "FACTION_ALREADY_EXISTS",
                format!("faction {} is already registered", definition.id),
            ));
        }
        self.definitions.insert(definition.id.clone(), definition);
        Ok(())
    }

    pub fn faction(&self, faction_id: &str) -> Option<&FactionDefinition> {
        self.definitions.get(faction_id)
    }

    pub fn factions(&self) -> impl Iterator<Item = &FactionDefinition> {
        self.definitions.values()
    }

    pub fn join(
        &mut self,
        entity_id: impl Into<String>,
        faction_id: &str,
        rank: Option<String>,
        joined_at: u64,
    ) -> Result<(), EngineError> {
        let entity_id = entity_id.into();
        if entity_id.trim().is_empty() {
            return Err(faction_error(
                "FACTION_ENTITY_ID_EMPTY",
                "membership entity id cannot be empty",
            ));
        }
        self.require_faction(faction_id)?;
        let key = pair_key(&entity_id, faction_id);
        if self.memberships.contains_key(&key) {
            return Err(faction_error(
                "FACTION_ALREADY_MEMBER",
                format!("entity {entity_id} is already a member of {faction_id}"),
            ));
        }
        self.memberships.insert(
            key,
            FactionMembership {
                entity_id,
                faction_id: faction_id.into(),
                rank,
                joined_at,
            },
        );
        Ok(())
    }

    pub fn leave(
        &mut self,
        entity_id: &str,
        faction_id: &str,
    ) -> Result<FactionMembership, EngineError> {
        self.memberships
            .remove(&pair_key(entity_id, faction_id))
            .ok_or_else(|| {
                faction_error(
                    "FACTION_MEMBERSHIP_MISSING",
                    format!("entity {entity_id} is not a member of {faction_id}"),
                )
            })
    }

    pub fn membership(&self, entity_id: &str, faction_id: &str) -> Option<&FactionMembership> {
        self.memberships.get(&pair_key(entity_id, faction_id))
    }

    pub fn memberships_for(&self, entity_id: &str) -> impl Iterator<Item = &FactionMembership> {
        self.memberships
            .values()
            .filter(move |membership| membership.entity_id == entity_id)
    }

    pub fn reputation(&self, entity_id: &str, faction_id: &str) -> Option<i64> {
        self.reputations
            .get(&pair_key(entity_id, faction_id))
            .copied()
    }

    pub fn set_reputation(
        &mut self,
        entity_id: &str,
        faction_id: &str,
        value: i64,
    ) -> Result<i64, EngineError> {
        if entity_id.trim().is_empty() {
            return Err(faction_error(
                "FACTION_ENTITY_ID_EMPTY",
                "reputation entity id cannot be empty",
            ));
        }
        let faction = self.require_faction(faction_id)?;
        let value = value.clamp(faction.reputation_min, faction.reputation_max);
        self.reputations
            .insert(pair_key(entity_id, faction_id), value);
        Ok(value)
    }

    pub fn adjust_reputation(
        &mut self,
        entity_id: &str,
        faction_id: &str,
        amount: i64,
    ) -> Result<i64, EngineError> {
        let current = self.reputation(entity_id, faction_id).unwrap_or(0);
        let next = current.saturating_add(amount);
        self.set_reputation(entity_id, faction_id, next)
    }

    pub fn relationship(
        &self,
        entity_id: &str,
        faction_id: &str,
    ) -> Result<RelationshipState, EngineError> {
        let faction = self.require_faction(faction_id)?;
        Ok(faction.relationship_at(self.reputation(entity_id, faction_id).unwrap_or(0)))
    }

    pub fn set_relation(
        &mut self,
        faction_a: &str,
        faction_b: &str,
        relationship: RelationshipState,
    ) -> Result<(), EngineError> {
        self.require_faction(faction_a)?;
        self.require_faction(faction_b)?;
        if faction_a == faction_b {
            return Err(faction_error(
                "FACTION_RELATION_SELF",
                "a faction cannot have a relation with itself",
            ));
        }
        self.relations
            .insert(ordered_pair_key(faction_a, faction_b), relationship);
        Ok(())
    }

    pub fn faction_relation(
        &self,
        faction_a: &str,
        faction_b: &str,
    ) -> Result<RelationshipState, EngineError> {
        self.require_faction(faction_a)?;
        self.require_faction(faction_b)?;
        if faction_a == faction_b {
            return Ok(RelationshipState::Allied);
        }
        Ok(self
            .relations
            .get(&ordered_pair_key(faction_a, faction_b))
            .copied()
            .unwrap_or(RelationshipState::Neutral))
    }

    pub fn is_hostile(&self, faction_a: &str, faction_b: &str) -> Result<bool, EngineError> {
        Ok(self.faction_relation(faction_a, faction_b)? == RelationshipState::Hostile)
    }
    pub fn is_ally(&self, faction_a: &str, faction_b: &str) -> Result<bool, EngineError> {
        Ok(matches!(
            self.faction_relation(faction_a, faction_b)?,
            RelationshipState::Allied | RelationshipState::Friendly
        ))
    }

    fn require_faction(&self, faction_id: &str) -> Result<&FactionDefinition, EngineError> {
        self.definitions.get(faction_id).ok_or_else(|| {
            faction_error(
                "FACTION_UNKNOWN",
                format!("faction {faction_id} is not registered"),
            )
        })
    }
}

/// Optional faction package command and query registrations.
pub struct FactionModule;

impl FactionModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-factions", "0.1.0").on_register(register_faction_module)
    }
}

pub fn register_faction_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar
        .commands_mut()
        .register("faction:join", |context, command| {
            let entity_id = required_string(command.payload(), "entity_id")?;
            let faction_id = required_string(command.payload(), "faction_id")?;
            let rank = command
                .payload()
                .get("rank")
                .and_then(Value::as_str)
                .map(str::to_owned);
            context.join_faction(entity_id, faction_id, rank)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("faction:leave", |context, command| {
            context.leave_faction(
                required_string(command.payload(), "entity_id")?,
                required_string(command.payload(), "faction_id")?,
            )?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("faction:adjust_reputation", |context, command| {
            let entity_id = required_string(command.payload(), "entity_id")?;
            let faction_id = required_string(command.payload(), "faction_id")?;
            let amount = command
                .payload()
                .get("amount")
                .and_then(Value::as_i64)
                .ok_or_else(|| {
                    EngineError::validation(
                        "FACTION_COMMAND_ARGUMENT_INVALID",
                        "reputation amount must be an integer",
                    )
                })?;
            context.adjust_faction_reputation(entity_id, faction_id, amount)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .queries_mut()
        .register("faction:reputation", |context, input| {
            let entity_id = required_string(input, "entity_id")?;
            let faction_id = required_string(input, "faction_id")?;
            Ok(context
                .factions()
                .reputation(entity_id, faction_id)
                .map_or(Value::Null, Value::from))
        })?;
    registrar
        .queries_mut()
        .register("faction:relationship", |context, input| {
            let entity_id = required_string(input, "entity_id")?;
            let faction_id = required_string(input, "faction_id")?;
            serde_json::to_value(context.factions().relationship(entity_id, faction_id)?).map_err(
                |error| {
                    EngineError::internal(
                        "FACTION_RELATIONSHIP_SERIALIZE_FAILED",
                        error.to_string(),
                    )
                },
            )
        })?;
    Ok(())
}

fn required_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, EngineError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "FACTION_COMMAND_ARGUMENT_INVALID",
                format!("faction command requires a non-empty {key}"),
            )
        })
}

fn pair_key(a: &str, b: &str) -> String {
    format!("{}:{a}{}:{b}", a.len(), b.len())
}
fn ordered_pair_key(a: &str, b: &str) -> String {
    if a <= b {
        pair_key(a, b)
    } else {
        pair_key(b, a)
    }
}
fn faction_error(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(id: &str) -> FactionDefinition {
        FactionDefinition {
            id: id.into(),
            name_key: format!("{id}.name"),
            reputation_min: -100,
            reputation_max: 100,
            thresholds: vec![
                ReputationThreshold {
                    id: "hostile".into(),
                    minimum: -100,
                    relationship: RelationshipState::Hostile,
                },
                ReputationThreshold {
                    id: "unfriendly".into(),
                    minimum: -50,
                    relationship: RelationshipState::Unfriendly,
                },
                ReputationThreshold {
                    id: "neutral".into(),
                    minimum: 0,
                    relationship: RelationshipState::Neutral,
                },
                ReputationThreshold {
                    id: "friendly".into(),
                    minimum: 50,
                    relationship: RelationshipState::Friendly,
                },
                ReputationThreshold {
                    id: "ally".into(),
                    minimum: 80,
                    relationship: RelationshipState::Allied,
                },
            ],
        }
    }

    #[test]
    fn membership_and_reputation_are_tracked_and_clamped() {
        let mut state = FactionState::default();
        state.register(definition("guild")).unwrap();
        state
            .join("hero", "guild", Some("scout".into()), 12)
            .unwrap();
        assert_eq!(
            state.membership("hero", "guild").unwrap().rank.as_deref(),
            Some("scout")
        );
        assert_eq!(state.adjust_reputation("hero", "guild", 120).unwrap(), 100);
        assert_eq!(
            state.relationship("hero", "guild").unwrap(),
            RelationshipState::Allied
        );
        let encoded = serde_json::to_string(&state).unwrap();
        let restored: FactionState = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.reputation("hero", "guild"), Some(100));
        assert!(restored.membership("hero", "guild").is_some());
        state.leave("hero", "guild").unwrap();
        assert!(state.membership("hero", "guild").is_none());
    }

    #[test]
    fn faction_relations_are_symmetric_and_hostility_is_explicit() {
        let mut state = FactionState::default();
        state.register(definition("guild")).unwrap();
        state.register(definition("cult")).unwrap();
        state
            .set_relation("guild", "cult", RelationshipState::Hostile)
            .unwrap();
        assert!(state.is_hostile("cult", "guild").unwrap());
        assert!(!state.is_ally("guild", "cult").unwrap());
    }

    #[test]
    fn rejects_invalid_thresholds_and_unknown_factions() {
        let mut bad = definition("bad");
        bad.thresholds[1].minimum = -100;
        assert_eq!(
            bad.validate().unwrap_err().code(),
            "FACTION_THRESHOLD_INVALID"
        );
        let state = FactionState::default();
        assert_eq!(
            state.relationship("hero", "missing").unwrap_err().code(),
            "FACTION_UNKNOWN"
        );
    }
}
