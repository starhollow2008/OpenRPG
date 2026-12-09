//! Versioned save envelopes and composable partial snapshots.
//!
//! The envelope deliberately stores the engine snapshot as JSON so it can wrap
//! `engine::StateSnapshot` without coupling save format evolution to that type.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::engine::EngineError;

pub const SAVE_FORMAT: &str = "openrpg-save";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveEnvelope {
    format: String,
    schema_version: u32,
    tick: u64,
    metadata: BTreeMap<String, Value>,
    snapshot: Value,
}

impl SaveEnvelope {
    pub fn new<T: Serialize>(
        schema_version: u32,
        tick: u64,
        snapshot: &T,
    ) -> Result<Self, EngineError> {
        if schema_version == 0 {
            return Err(save_error(
                "SAVE_SCHEMA_INVALID",
                "save schema versions start at 1",
            ));
        }
        let snapshot = serde_json::to_value(snapshot).map_err(|error| {
            save_error(
                "SAVE_SERIALIZE_FAILED",
                format!("could not serialize snapshot: {error}"),
            )
        })?;
        Ok(Self {
            format: SAVE_FORMAT.to_owned(),
            schema_version,
            tick,
            metadata: BTreeMap::new(),
            snapshot,
        })
    }

    pub fn with_metadata(mut self, key: impl Into<String>, value: Value) -> Self {
        self.metadata.insert(key.into(), value);
        self
    }

    pub fn format(&self) -> &str {
        &self.format
    }
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn metadata(&self) -> &BTreeMap<String, Value> {
        &self.metadata
    }
    pub fn snapshot_value(&self) -> &Value {
        &self.snapshot
    }

    pub fn snapshot<T: DeserializeOwned>(&self) -> Result<T, EngineError> {
        serde_json::from_value(self.snapshot.clone()).map_err(|error| {
            save_error(
                "SAVE_SNAPSHOT_INVALID",
                format!("snapshot does not match the requested state type: {error}"),
            )
        })
    }

    pub fn to_json(&self) -> Result<String, EngineError> {
        serde_json::to_string(self)
            .map_err(|error| save_error("SAVE_SERIALIZE_FAILED", error.to_string()))
    }

    pub fn from_json(input: &str) -> Result<Self, EngineError> {
        let envelope: Self = serde_json::from_str(input).map_err(|error| {
            save_error(
                "SAVE_PARSE_FAILED",
                format!("save data is not a valid envelope: {error}"),
            )
        })?;
        if envelope.format != SAVE_FORMAT {
            return Err(save_error(
                "SAVE_FORMAT_UNSUPPORTED",
                format!("expected {SAVE_FORMAT}, found {}", envelope.format),
            ));
        }
        if envelope.schema_version == 0 {
            return Err(save_error(
                "SAVE_SCHEMA_INVALID",
                "save schema versions start at 1",
            ));
        }
        if !envelope.snapshot.is_object() {
            return Err(save_error(
                "SAVE_SNAPSHOT_INVALID",
                "snapshot payload must be a JSON object",
            ));
        }
        Ok(envelope)
    }
}

/// A named subset of runtime state, suitable for checkpoints or system-level saves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartialSnapshot {
    tick: u64,
    systems: BTreeMap<String, Value>,
}

impl PartialSnapshot {
    pub fn new(tick: u64) -> Self {
        Self {
            tick,
            systems: BTreeMap::new(),
        }
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn systems(&self) -> &BTreeMap<String, Value> {
        &self.systems
    }
    pub fn get(&self, system: &str) -> Option<&Value> {
        self.systems.get(system)
    }

    pub fn insert<T: Serialize>(
        &mut self,
        system: impl Into<String>,
        state: &T,
    ) -> Result<Option<Value>, EngineError> {
        let system = system.into();
        if system.trim().is_empty() {
            return Err(save_error(
                "SAVE_SYSTEM_ID_INVALID",
                "partial snapshot system id cannot be empty",
            ));
        }
        let value = serde_json::to_value(state).map_err(|error| {
            save_error(
                "SAVE_SERIALIZE_FAILED",
                format!("could not serialize system {system}: {error}"),
            )
        })?;
        Ok(self.systems.insert(system, value))
    }

    pub fn decode<T: DeserializeOwned>(&self, system: &str) -> Result<Option<T>, EngineError> {
        self.systems
            .get(system)
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| {
                save_error(
                    "SAVE_SECTION_INVALID",
                    format!("system {system} could not be decoded: {error}"),
                )
            })
    }

    pub fn into_envelope(self, schema_version: u32) -> Result<SaveEnvelope, EngineError> {
        SaveEnvelope::new(schema_version, self.tick, &self)
    }
}

type Migration = Box<dyn Fn(Value) -> Result<Value, EngineError> + Send + Sync>;

/// Applies explicitly registered, one-version-at-a-time migrations.
#[derive(Default)]
pub struct SaveMigrations {
    migrations: BTreeMap<u32, Migration>,
}

impl SaveMigrations {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the migration from `from_version` to `from_version + 1`.
    pub fn register<F>(&mut self, from_version: u32, migration: F) -> Result<(), EngineError>
    where
        F: Fn(Value) -> Result<Value, EngineError> + Send + Sync + 'static,
    {
        if from_version == 0 {
            return Err(save_error(
                "SAVE_MIGRATION_VERSION_INVALID",
                "migration source version must be at least 1",
            ));
        }
        if self.migrations.contains_key(&from_version) {
            return Err(save_error(
                "SAVE_MIGRATION_DUPLICATE",
                format!("migration from version {from_version} is already registered"),
            ));
        }
        self.migrations.insert(from_version, Box::new(migration));
        Ok(())
    }

    pub fn migrate(
        &self,
        mut envelope: SaveEnvelope,
        target_version: u32,
    ) -> Result<SaveEnvelope, EngineError> {
        if target_version == 0 {
            return Err(save_error(
                "SAVE_SCHEMA_INVALID",
                "target schema version must be at least 1",
            ));
        }
        if envelope.schema_version > target_version {
            return Err(save_error(
                "SAVE_VERSION_NEWER",
                format!(
                    "save schema {} is newer than supported schema {target_version}",
                    envelope.schema_version
                ),
            ));
        }
        while envelope.schema_version < target_version {
            let version = envelope.schema_version;
            let migration = self.migrations.get(&version).ok_or_else(|| {
                save_error(
                    "SAVE_MIGRATION_MISSING",
                    format!(
                        "no migration registered from schema {version} to {}",
                        version + 1
                    ),
                )
            })?;
            envelope.snapshot = migration(envelope.snapshot).map_err(|error| {
                save_error(
                    "SAVE_MIGRATION_FAILED",
                    format!("migration {version} -> {} failed: {error}", version + 1),
                )
            })?;
            if !envelope.snapshot.is_object() {
                return Err(save_error(
                    "SAVE_MIGRATION_INVALID",
                    format!(
                        "migration {version} -> {} returned a non-object snapshot",
                        version + 1
                    ),
                ));
            }
            envelope.schema_version += 1;
        }
        Ok(envelope)
    }
}

fn save_error(code: impl Into<String>, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn envelope_round_trips_and_checks_format() {
        let envelope = SaveEnvelope::new(1, 42, &json!({"world": {"door": true}})).unwrap();
        let decoded = SaveEnvelope::from_json(&envelope.to_json().unwrap()).unwrap();
        assert_eq!(decoded.tick(), 42);
        assert_eq!(decoded.snapshot_value()["world"]["door"], true);
        let invalid = envelope
            .to_json()
            .unwrap()
            .replace(SAVE_FORMAT, "other-save");
        assert_eq!(
            SaveEnvelope::from_json(&invalid).unwrap_err().code(),
            "SAVE_FORMAT_UNSUPPORTED"
        );
    }

    #[test]
    fn migrations_run_sequentially_and_preserve_metadata() {
        let envelope = SaveEnvelope::new(1, 7, &json!({"value": 2}))
            .unwrap()
            .with_metadata("slot", json!("quick"));
        let mut migrations = SaveMigrations::new();
        migrations
            .register(1, |mut value| {
                value["value"] = json!(value["value"].as_i64().unwrap() + 1);
                Ok(value)
            })
            .unwrap();
        migrations
            .register(2, |mut value| {
                value["done"] = json!(true);
                Ok(value)
            })
            .unwrap();
        let migrated = migrations.migrate(envelope, 3).unwrap();
        assert_eq!(migrated.schema_version(), 3);
        assert_eq!(
            migrated.snapshot_value(),
            &json!({"value": 3, "done": true})
        );
        assert_eq!(migrated.metadata()["slot"], "quick");
    }

    #[test]
    fn partial_snapshots_are_named_and_typed() {
        let mut partial = PartialSnapshot::new(12);
        partial.insert("combat", &json!({"round": 3})).unwrap();
        assert_eq!(
            partial.decode::<Value>("combat").unwrap().unwrap()["round"],
            3
        );
        assert!(partial.decode::<Value>("world").unwrap().is_none());
    }
}
