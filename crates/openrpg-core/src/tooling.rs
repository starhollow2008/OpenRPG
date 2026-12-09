//! Deterministic developer tooling that can be used without a running game frontend.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ContentEntry, DeterministicRng, OpenRpgEvent, StateSnapshot};

/// A machine-readable diagnostic produced by offline content validation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

/// Validates generic content contracts understood by the core. Domain modules can add
/// their own validators without making this baseline validator guess their schemas.
pub fn validate_content(entries: &[ContentEntry]) -> Vec<Diagnostic> {
    let ids = entries
        .iter()
        .map(|entry| entry.id())
        .collect::<BTreeSet<_>>();
    let mut diagnostics = Vec::new();

    for (index, entry) in entries.iter().enumerate() {
        let path = format!("entries[{index}]");
        if entry.kind().trim().is_empty() {
            diagnostics.push(diagnostic(
                "CONTENT_KIND_EMPTY",
                "content kind must not be empty",
                format!("{path}.kind"),
            ));
        }
        if let Err(error) = crate::NamespacedId::parse(entry.id()) {
            diagnostics.push(diagnostic(
                "CONTENT_ID_INVALID",
                error.message(),
                format!("{path}.id"),
            ));
        }
        if !entry.data().is_object() {
            diagnostics.push(diagnostic(
                "CONTENT_DATA_NOT_OBJECT",
                "content data must be a JSON object",
                format!("{path}.data"),
            ));
        }
        if let Some(references) = entry.data().get("references") {
            match references.as_array() {
                Some(references) => {
                    for (reference_index, reference) in references.iter().enumerate() {
                        match reference.as_str() {
                            Some(id) if ids.contains(&id) => {}
                            Some(id) => diagnostics.push(diagnostic(
                                "CONTENT_REFERENCE_MISSING",
                                format!("referenced content {id} does not exist"),
                                format!("{path}.data.references[{reference_index}]"),
                            )),
                            None => diagnostics.push(diagnostic(
                                "CONTENT_REFERENCE_INVALID",
                                "content references must be namespaced ID strings",
                                format!("{path}.data.references[{reference_index}]"),
                            )),
                        }
                    }
                }
                None => diagnostics.push(diagnostic(
                    "CONTENT_REFERENCES_NOT_ARRAY",
                    "references must be an array",
                    format!("{path}.data.references"),
                )),
            }
        }
    }
    diagnostics
}

fn diagnostic(code: &str, message: impl Into<String>, path: String) -> Diagnostic {
    Diagnostic {
        severity: DiagnosticSeverity::Error,
        code: code.to_string(),
        message: message.into(),
        path,
    }
}

/// A JSON view of a serialized engine snapshot, suitable for inspectors and editors.
#[derive(Clone, Debug, PartialEq)]
pub struct StateInspector {
    document: Value,
}

impl StateInspector {
    pub fn from_snapshot(snapshot: &StateSnapshot) -> Result<Self, serde_json::Error> {
        Ok(Self {
            document: serde_json::to_value(snapshot)?,
        })
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        Ok(Self {
            document: serde_json::from_str(json)?,
        })
    }

    pub fn document(&self) -> &Value {
        &self.document
    }

    /// Reads a value using a JSON Pointer (for example `/world/tutorial.done`).
    pub fn get(&self, pointer: &str) -> Option<&Value> {
        self.document.pointer(pointer)
    }

    pub fn summary(&self) -> StateSummary {
        StateSummary {
            schema_version: self
                .document
                .get("schema_version")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u32,
            tick: self
                .document
                .get("tick")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            entity_count: self
                .document
                .get("entities")
                .and_then(Value::as_object)
                .map_or(0, |v| v.len()),
            content_count: self
                .document
                .get("content")
                .and_then(Value::as_object)
                .map_or(0, |v| v.len()),
            world_value_count: self
                .document
                .get("world")
                .and_then(Value::as_object)
                .map_or(0, |v| v.len())
                + self
                    .document
                    .pointer("/world_state/values")
                    .and_then(Value::as_object)
                    .map_or(0, |v| v.len()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct StateSummary {
    pub schema_version: u32,
    pub tick: u64,
    pub entity_count: usize,
    pub content_count: usize,
    pub world_value_count: usize,
}

/// An append-only in-memory event log with deterministic filtering and JSON export.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventLog {
    events: Vec<OpenRpgEvent>,
    ids: BTreeSet<String>,
}

impl EventLog {
    pub fn append(&mut self, event: OpenRpgEvent) -> Result<(), StructuredError> {
        if !self.ids.insert(event.id().to_owned()) {
            return Err(StructuredError::new(
                "EVENT_ID_DUPLICATE",
                "event IDs must be unique",
                Some("id"),
            ));
        }
        self.events.push(event);
        Ok(())
    }
    pub fn events(&self) -> &[OpenRpgEvent] {
        &self.events
    }
    pub fn by_type<'a>(
        &'a self,
        event_type: &'a str,
    ) -> impl Iterator<Item = &'a OpenRpgEvent> + 'a {
        self.events
            .iter()
            .filter(move |event| event.event_type() == event_type)
    }
    pub fn since_tick(&self, tick: u64) -> impl Iterator<Item = &OpenRpgEvent> {
        self.events.iter().filter(move |event| event.tick() >= tick)
    }
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(&self.events)
    }
}

/// One weighted outcome in a loot table. A zero weight is allowed and never selected.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootEntry {
    pub id: String,
    pub weight: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootTable {
    pub entries: Vec<LootEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootSimulation {
    pub seed: u64,
    pub rolls: u64,
    pub counts: BTreeMap<String, u64>,
}

impl LootTable {
    pub fn simulate(&self, rolls: u64, seed: u64) -> Result<LootSimulation, StructuredError> {
        if self.entries.is_empty() {
            return Err(StructuredError::new(
                "LOOT_TABLE_EMPTY",
                "loot table must contain at least one entry",
                Some("entries"),
            ));
        }
        let mut total = 0_u32;
        for entry in &self.entries {
            if crate::NamespacedId::parse(&entry.id).is_err() {
                return Err(StructuredError::new(
                    "LOOT_ID_INVALID",
                    format!("loot entry {} is not a valid namespaced ID", entry.id),
                    Some("entries.id"),
                ));
            }
            total = total.checked_add(entry.weight).ok_or_else(|| {
                StructuredError::new(
                    "LOOT_WEIGHT_OVERFLOW",
                    "sum of loot weights exceeds u32",
                    Some("entries.weight"),
                )
            })?;
        }
        if total == 0 {
            return Err(StructuredError::new(
                "LOOT_WEIGHT_ZERO",
                "at least one loot entry must have a positive weight",
                Some("entries.weight"),
            ));
        }

        let mut rng = DeterministicRng::seeded(seed);
        let mut counts = self
            .entries
            .iter()
            .map(|entry| (entry.id.clone(), 0_u64))
            .collect::<BTreeMap<_, _>>();
        for _ in 0..rolls {
            let roll = rng.range_u32(0..=total - 1);
            let mut cursor = 0;
            for entry in &self.entries {
                cursor += entry.weight;
                if roll < cursor {
                    *counts
                        .get_mut(&entry.id)
                        .expect("entry IDs initialized above") += 1;
                    break;
                }
            }
        }
        Ok(LootSimulation {
            seed,
            rolls,
            counts,
        })
    }
}

/// Serializable error data intended for logs and frontend action feedback.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StructuredError {
    pub code: String,
    pub message: String,
    pub path: Option<String>,
}

impl StructuredError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, path: Option<&str>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            path: path.map(str::to_owned),
        }
    }
}

/// Presentation-neutral accessibility hints for frontends consuming events or requests.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AccessibilityMetadata {
    pub announcement_key: Option<String>,
    pub detail_key: Option<String>,
    pub priority: AnnouncementPriority,
    pub interrupt: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementPriority {
    Low,
    #[default]
    Normal,
    High,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentEntry, EngineConfig, OpenRpgCore};
    use serde_json::json;

    #[test]
    fn validator_reports_invalid_ids_and_dangling_references() {
        let entries = vec![ContentEntry::new(
            "item",
            "broken-id",
            json!({ "references": ["missing:thing", 7] }),
        )];
        let diagnostics = validate_content(&entries);
        let codes = diagnostics
            .iter()
            .map(|item| item.code.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            [
                "CONTENT_ID_INVALID",
                "CONTENT_REFERENCE_MISSING",
                "CONTENT_REFERENCE_INVALID"
            ]
        );
    }

    #[test]
    fn inspector_summarizes_snapshot_and_reads_json_pointer() {
        let mut engine = OpenRpgCore::new(EngineConfig::default());
        engine.set_world_value("chapter", json!(2));
        let inspector = StateInspector::from_snapshot(&engine.snapshot().unwrap()).unwrap();
        assert_eq!(inspector.get("/world/chapter"), Some(&json!(2)));
        assert_eq!(inspector.summary().world_value_count, 1);
    }

    #[test]
    fn event_log_filters_and_rejects_duplicate_ids() {
        let mut log = EventLog::default();
        log.append(OpenRpgEvent::new(
            "evt:1",
            "combat.hit",
            2,
            json!({"damage": 3}),
        ))
        .unwrap();
        log.append(OpenRpgEvent::new("evt:2", "quest.updated", 3, json!({})))
            .unwrap();
        assert_eq!(log.by_type("combat.hit").count(), 1);
        assert_eq!(log.since_tick(3).count(), 1);
        assert_eq!(
            log.append(OpenRpgEvent::new("evt:1", "combat.hit", 4, json!({})))
                .unwrap_err()
                .code,
            "EVENT_ID_DUPLICATE"
        );
    }

    #[test]
    fn loot_simulation_is_seeded_and_reports_distribution() {
        let table = LootTable {
            entries: vec![
                LootEntry {
                    id: "game:common".into(),
                    weight: 3,
                },
                LootEntry {
                    id: "game:rare".into(),
                    weight: 1,
                },
            ],
        };
        let first = table.simulate(100, 42).unwrap();
        let second = table.simulate(100, 42).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.counts.values().sum::<u64>(), 100);
    }

    #[test]
    fn accessibility_metadata_and_errors_are_json_serializable() {
        let metadata = AccessibilityMetadata {
            announcement_key: Some("combat.hit".into()),
            priority: AnnouncementPriority::High,
            interrupt: true,
            ..Default::default()
        };
        let value = serde_json::to_value(metadata).unwrap();
        assert_eq!(value["priority"], "high");
        let error = StructuredError::new("INVALID", "bad input", Some("payload.target"));
        assert_eq!(
            serde_json::to_value(error).unwrap()["path"],
            "payload.target"
        );
    }
}
