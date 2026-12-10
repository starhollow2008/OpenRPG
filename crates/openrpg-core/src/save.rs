//! Versioned save envelopes and composable partial snapshots.
//!
//! The envelope deliberately stores the engine snapshot as JSON so it can wrap
//! `engine::StateSnapshot` without coupling save format evolution to that type.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::engine::EngineError;

pub const SAVE_FORMAT: &str = "openrpg-save";
const MAX_SAVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_SAVE_DEPTH: usize = 64;
const MAX_SAVE_METADATA_ENTRIES: usize = 1_024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SaveEnvelopeWire")]
pub struct SaveEnvelope {
    format: String,
    schema_version: u32,
    tick: u64,
    metadata: BTreeMap<String, Value>,
    snapshot: Value,
}

#[derive(Deserialize)]
struct SaveEnvelopeWire {
    format: String,
    schema_version: u32,
    tick: u64,
    #[serde(default)]
    metadata: BTreeMap<String, Value>,
    snapshot: Value,
}

impl TryFrom<SaveEnvelopeWire> for SaveEnvelope {
    type Error = String;

    fn try_from(wire: SaveEnvelopeWire) -> Result<Self, Self::Error> {
        if wire.format != SAVE_FORMAT {
            return Err(format!("expected {SAVE_FORMAT}, found {}", wire.format));
        }
        if wire.schema_version == 0 {
            return Err("save schema versions start at 1".into());
        }
        if !wire.snapshot.is_object() {
            return Err("snapshot payload must be a JSON object".into());
        }
        if wire.metadata.len() > MAX_SAVE_METADATA_ENTRIES {
            return Err(format!(
                "save metadata exceeds {MAX_SAVE_METADATA_ENTRIES} entries"
            ));
        }
        for key in wire.metadata.keys() {
            if key.trim().is_empty() {
                return Err("save metadata keys cannot be empty".into());
            }
        }
        validate_save_depth(&wire.snapshot, 0)?;
        for value in wire.metadata.values() {
            validate_save_depth(value, 0)?;
        }
        Ok(Self {
            format: wire.format,
            schema_version: wire.schema_version,
            tick: wire.tick,
            metadata: wire.metadata,
            snapshot: wire.snapshot,
        })
    }
}

fn validate_save_depth(value: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_SAVE_DEPTH {
        return Err(format!(
            "save payload exceeds maximum nesting depth {MAX_SAVE_DEPTH}"
        ));
    }
    match value {
        Value::Array(values) => {
            for value in values {
                validate_save_depth(value, depth + 1)?;
            }
        }
        Value::Object(values) => {
            for value in values.values() {
                validate_save_depth(value, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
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
        if !snapshot.is_object() {
            return Err(save_error(
                "SAVE_SNAPSHOT_INVALID",
                "snapshot payload must be a JSON object",
            ));
        }
        validate_save_depth(&snapshot, 0)
            .map_err(|message| save_error("SAVE_SNAPSHOT_INVALID", message))?;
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

    fn validate(&self) -> Result<(), EngineError> {
        if self.format != SAVE_FORMAT {
            return Err(save_error(
                "SAVE_FORMAT_UNSUPPORTED",
                format!("expected {SAVE_FORMAT}, found {}", self.format),
            ));
        }
        if self.schema_version == 0 {
            return Err(save_error(
                "SAVE_SCHEMA_INVALID",
                "save schema versions start at 1",
            ));
        }
        if !self.snapshot.is_object() {
            return Err(save_error(
                "SAVE_SNAPSHOT_INVALID",
                "snapshot payload must be a JSON object",
            ));
        }
        if self.metadata.len() > MAX_SAVE_METADATA_ENTRIES
            || self.metadata.keys().any(|key| key.trim().is_empty())
        {
            return Err(save_error(
                "SAVE_METADATA_INVALID",
                "save metadata must have non-empty keys and stay within the entry limit",
            ));
        }
        validate_save_depth(&self.snapshot, 0)
            .map_err(|message| save_error("SAVE_SNAPSHOT_INVALID", message))?;
        for value in self.metadata.values() {
            validate_save_depth(value, 0)
                .map_err(|message| save_error("SAVE_METADATA_INVALID", message))?;
        }
        Ok(())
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
        self.validate()?;
        let encoded = serde_json::to_string(self)
            .map_err(|error| save_error("SAVE_SERIALIZE_FAILED", error.to_string()))?;
        if encoded.len() > MAX_SAVE_BYTES {
            return Err(save_error(
                "SAVE_SIZE_LIMIT_EXCEEDED",
                format!("encoded save exceeds {MAX_SAVE_BYTES} bytes"),
            ));
        }
        Ok(encoded)
    }

    pub fn from_json(input: &str) -> Result<Self, EngineError> {
        if input.len() > MAX_SAVE_BYTES {
            return Err(save_error(
                "SAVE_SIZE_LIMIT_EXCEEDED",
                format!(
                    "save input is {} bytes; limit is {MAX_SAVE_BYTES}",
                    input.len()
                ),
            ));
        }
        serde_json::from_str(input).map_err(|error| {
            let message = error.to_string();
            let code = if message.contains("expected openrpg-save") {
                "SAVE_FORMAT_UNSUPPORTED"
            } else if message.contains("schema versions start") {
                "SAVE_SCHEMA_INVALID"
            } else if message.contains("snapshot payload must be a JSON object")
                || message.contains("nesting depth")
            {
                "SAVE_SNAPSHOT_INVALID"
            } else {
                "SAVE_PARSE_FAILED"
            };
            save_error(
                code,
                format!("save data is not a valid envelope: {message}"),
            )
        })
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
        envelope.validate()?;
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
            envelope.validate()?;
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

    #[test]
    fn direct_deserialization_cannot_bypass_envelope_validation() {
        let invalid = json!({
            "format": "other-save",
            "schema_version": 1,
            "tick": 0,
            "metadata": {},
            "snapshot": {}
        });
        assert!(serde_json::from_value::<SaveEnvelope>(invalid).is_err());
    }

    #[test]
    fn rejects_non_object_snapshots_at_construction() {
        assert_eq!(
            SaveEnvelope::new(1, 0, &json!("not an object"))
                .unwrap_err()
                .code(),
            "SAVE_SNAPSHOT_INVALID"
        );
    }

    #[test]
    fn rejects_save_input_over_the_byte_limit() {
        let input = " ".repeat(MAX_SAVE_BYTES + 1);
        assert_eq!(
            SaveEnvelope::from_json(&input).unwrap_err().code(),
            "SAVE_SIZE_LIMIT_EXCEEDED"
        );
    }
}
