//! Scoped, serializable world facts and typed variables.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "scope", content = "id", rename_all = "snake_case")]
pub enum WorldScope {
    Global,
    Entity(String),
    Region(String),
    Faction(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum WorldValue {
    Flag(bool),
    Number(f64),
    String(String),
    Enum(String),
    Json(serde_json::Value),
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct WorldAddress {
    pub scope: WorldScope,
    pub key: String,
}

impl WorldAddress {
    fn storage_key(&self) -> String {
        let (kind, id) = match &self.scope {
            WorldScope::Global => ("global", ""),
            WorldScope::Entity(id) => ("entity", id.as_str()),
            WorldScope::Region(id) => ("region", id.as_str()),
            WorldScope::Faction(id) => ("faction", id.as_str()),
        };
        format!(
            "{}:{}{}:{}{}:{}",
            kind.len(),
            kind,
            id.len(),
            id,
            self.key.len(),
            self.key
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldChange {
    pub address: WorldAddress,
    pub previous: Option<WorldValue>,
    pub current: Option<WorldValue>,
    pub tick: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldState {
    values: BTreeMap<String, WorldRecord>,
    #[serde(default)]
    history_enabled: bool,
    #[serde(default)]
    history: Vec<WorldChange>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct WorldRecord {
    address: WorldAddress,
    value: WorldValue,
}

impl WorldState {
    pub fn new(history_enabled: bool) -> Self {
        Self {
            history_enabled,
            ..Self::default()
        }
    }

    pub fn set_history_enabled(&mut self, enabled: bool) {
        self.history_enabled = enabled;
    }

    pub fn get(&self, scope: &WorldScope, key: &str) -> Option<&WorldValue> {
        self.values
            .get(
                &WorldAddress {
                    scope: scope.clone(),
                    key: key.to_owned(),
                }
                .storage_key(),
            )
            .map(|record| &record.value)
    }

    pub fn flag(&self, scope: &WorldScope, key: &str) -> Option<bool> {
        match self.get(scope, key) {
            Some(WorldValue::Flag(value)) => Some(*value),
            _ => None,
        }
    }

    pub fn set(
        &mut self,
        scope: WorldScope,
        key: impl Into<String>,
        value: WorldValue,
        tick: u64,
    ) -> Result<Option<WorldChange>, EngineError> {
        let key = key.into();
        if key.trim().is_empty() {
            return Err(world_error(
                "WORLD_KEY_INVALID",
                "world state key cannot be empty",
            ));
        }
        if matches!(&scope, WorldScope::Entity(id) | WorldScope::Region(id) | WorldScope::Faction(id) if id.trim().is_empty())
        {
            return Err(world_error(
                "WORLD_SCOPE_INVALID",
                "scoped world state IDs cannot be empty",
            ));
        }
        validate_value(&value)?;
        let address = WorldAddress { scope, key };
        let storage_key = address.storage_key();
        let previous = self
            .values
            .get(&storage_key)
            .map(|record| record.value.clone());
        if previous.as_ref() == Some(&value) {
            return Ok(None);
        }
        self.values.insert(
            storage_key,
            WorldRecord {
                address: address.clone(),
                value: value.clone(),
            },
        );
        let change = WorldChange {
            address,
            previous,
            current: Some(value),
            tick,
        };
        if self.history_enabled {
            self.history.push(change.clone());
        }
        Ok(Some(change))
    }

    pub fn remove(&mut self, scope: &WorldScope, key: &str, tick: u64) -> Option<WorldChange> {
        let address = WorldAddress {
            scope: scope.clone(),
            key: key.to_owned(),
        };
        let previous = self.values.remove(&address.storage_key())?.value;
        let change = WorldChange {
            address,
            previous: Some(previous),
            current: None,
            tick,
        };
        if self.history_enabled {
            self.history.push(change.clone());
        }
        Some(change)
    }

    pub fn values(&self) -> impl Iterator<Item = (&WorldAddress, &WorldValue)> {
        self.values
            .values()
            .map(|record| (&record.address, &record.value))
    }
    pub fn history(&self) -> &[WorldChange] {
        &self.history
    }
    pub fn clear_history(&mut self) {
        self.history.clear();
    }
}

fn validate_value(value: &WorldValue) -> Result<(), EngineError> {
    match value {
        WorldValue::Number(number) if !number.is_finite() => Err(world_error(
            "WORLD_NUMBER_INVALID",
            "world numeric values must be finite",
        )),
        WorldValue::String(value) | WorldValue::Enum(value) if value.trim().is_empty() => {
            Err(world_error(
                "WORLD_VALUE_INVALID",
                "world string and enum values cannot be empty",
            ))
        }
        _ => Ok(()),
    }
}

fn world_error(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_values_are_independent_and_history_is_optional() {
        let global = WorldScope::Global;
        let hero = WorldScope::Entity("entity:hero".into());
        let mut world = WorldState::new(true);
        world
            .set(global.clone(), "gate.open", WorldValue::Flag(true), 1)
            .unwrap();
        world
            .set(hero.clone(), "gate.open", WorldValue::Flag(false), 1)
            .unwrap();
        assert_eq!(world.flag(&global, "gate.open"), Some(true));
        assert_eq!(world.flag(&hero, "gate.open"), Some(false));
        assert_eq!(world.history().len(), 2);
        let encoded = serde_json::to_string(&world).unwrap();
        let restored: WorldState = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.flag(&hero, "gate.open"), Some(false));
        assert!(
            world
                .set(global, "bad", WorldValue::Number(f64::NAN), 2)
                .is_err()
        );
    }

    #[test]
    fn unchanged_values_do_not_emit_history_entries() {
        let mut world = WorldState::new(true);
        let scope = WorldScope::Global;
        world
            .set(scope.clone(), "ritual.done", WorldValue::Flag(true), 4)
            .unwrap();
        assert!(
            world
                .set(scope, "ritual.done", WorldValue::Flag(true), 5)
                .unwrap()
                .is_none()
        );
        assert_eq!(world.history().len(), 1);
    }
}
