//! Deterministic developer tooling that can be used without a running game frontend.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Command, ContentEntry, ContentPack, DeterministicRng, EngineError, OpenRpgCore, OpenRpgEvent,
    StatePatch, StateSnapshot,
};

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
    pub fn from_events(events: Vec<OpenRpgEvent>) -> Self {
        let ids = events.iter().map(|event| event.id().to_owned()).collect();
        Self { events, ids }
    }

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
    pub fn matching(
        &self,
        event_type: Option<&str>,
        since_tick: Option<u64>,
        entity_id: Option<&str>,
    ) -> impl Iterator<Item = &OpenRpgEvent> {
        self.events.iter().filter(move |event| {
            event_type.is_none_or(|kind| event.event_type() == kind)
                && since_tick.is_none_or(|tick| event.tick() >= tick)
                && entity_id.is_none_or(|id| {
                    event.source().is_some_and(|entity| entity.as_str() == id)
                        || event.target().is_some_and(|entity| entity.as_str() == id)
                })
        })
    }
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(&self.events)
    }
}

/// A deterministic checkpoint used to compare two executions of the same replay.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayFrame {
    pub snapshot: StateSnapshot,
    pub events: Vec<OpenRpgEvent>,
    pub patches: Vec<StatePatch>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayComparison {
    pub snapshot_matches: bool,
    pub events_match: bool,
    pub patches_match: bool,
    pub first_mismatch: Option<ReplayMismatch>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayMismatch {
    pub section: String,
    pub index: Option<usize>,
    pub path: Option<String>,
    pub expected: Option<Value>,
    pub actual: Option<Value>,
}

impl ReplayFrame {
    pub fn compare(&self, other: &Self) -> ReplayComparison {
        let snapshot_matches = self.snapshot == other.snapshot;
        let events_matches = self.events == other.events;
        let patches_match = self.patches == other.patches;
        let first_mismatch = if !snapshot_matches {
            let expected = serde_json::to_value(&self.snapshot).unwrap_or(Value::Null);
            let actual = serde_json::to_value(&other.snapshot).unwrap_or(Value::Null);
            first_json_mismatch("snapshot", &expected, &actual)
        } else if !events_matches {
            first_sequence_mismatch("events", &self.events, &other.events)
        } else if !patches_match {
            first_sequence_mismatch("patches", &self.patches, &other.patches)
        } else {
            None
        };
        ReplayComparison {
            snapshot_matches,
            events_match: events_matches,
            patches_match,
            first_mismatch,
        }
    }
}

fn first_sequence_mismatch<T: Serialize>(
    section: &str,
    expected: &[T],
    actual: &[T],
) -> Option<ReplayMismatch> {
    let length = expected.len().min(actual.len());
    for index in 0..length {
        let expected_value = serde_json::to_value(&expected[index]).ok()?;
        let actual_value = serde_json::to_value(&actual[index]).ok()?;
        if expected_value != actual_value {
            return Some(ReplayMismatch {
                section: section.to_owned(),
                index: Some(index),
                path: None,
                expected: Some(expected_value),
                actual: Some(actual_value),
            });
        }
    }
    (expected.len() != actual.len()).then(|| ReplayMismatch {
        section: section.to_owned(),
        index: Some(length),
        path: None,
        expected: expected
            .get(length)
            .and_then(|value| serde_json::to_value(value).ok()),
        actual: actual
            .get(length)
            .and_then(|value| serde_json::to_value(value).ok()),
    })
}

fn first_json_mismatch(section: &str, expected: &Value, actual: &Value) -> Option<ReplayMismatch> {
    fn walk(path: &str, expected: &Value, actual: &Value) -> Option<String> {
        if expected == actual {
            return None;
        }
        match (expected, actual) {
            (Value::Object(left), Value::Object(right)) => {
                let keys = left.keys().chain(right.keys()).collect::<BTreeSet<_>>();
                for key in keys {
                    let child = format!("{path}/{}", crate::escape_pointer_segment(key));
                    match (left.get(key), right.get(key)) {
                        (Some(a), Some(b)) => {
                            if let Some(found) = walk(&child, a, b) {
                                return Some(found);
                            }
                        }
                        _ => return Some(child),
                    }
                }
                None
            }
            (Value::Array(left), Value::Array(right)) => {
                for index in 0..left.len().min(right.len()) {
                    if let Some(found) =
                        walk(&format!("{path}/{index}"), &left[index], &right[index])
                    {
                        return Some(found);
                    }
                }
                (left.len() != right.len())
                    .then(|| format!("{path}/{}", left.len().min(right.len())))
            }
            _ => Some(path.to_owned()),
        }
    }
    Some(ReplayMismatch {
        section: section.to_owned(),
        index: None,
        path: walk("", expected, actual),
        expected: Some(expected.clone()),
        actual: Some(actual.clone()),
    })
}

/// A versioned, serializable command log. Each command is followed by one fixed-step tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandLog {
    pub version: u32,
    pub seed: u64,
    pub tick_delta_ms: u64,
    #[serde(default)]
    pub initial_content: Vec<ContentEntry>,
    #[serde(default)]
    pub initial_world: BTreeMap<String, Value>,
    pub steps: Vec<ReplayStep>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayStep {
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayRun {
    pub seed: u64,
    pub frame: ReplayFrame,
    pub trace: Vec<String>,
}

/// Runs a command log against an engine configured by the caller. The factory receives
/// the fixture seed so modules and command handlers can be registered identically per run.
pub fn run_command_log<F>(log: &CommandLog, mut engine_factory: F) -> Result<ReplayRun, EngineError>
where
    F: FnMut(u64) -> OpenRpgCore,
{
    if log.version != 1 {
        return Err(EngineError::validation(
            "REPLAY_VERSION_UNSUPPORTED",
            format!("command log version {} is unsupported", log.version),
        ));
    }
    if log.tick_delta_ms == 0 {
        return Err(EngineError::validation(
            "REPLAY_TICK_DELTA_INVALID",
            "fixed tick delta must be greater than zero",
        ));
    }
    let mut engine = engine_factory(log.seed);
    engine.stage_content_pack(ContentPack::new(log.initial_content.clone()))?;
    for (key, value) in &log.initial_world {
        engine.set_world_value(key, value.clone());
    }
    // Fixture setup is part of the initial state, not a command result.
    engine.drain_patches();
    engine.boot()?;
    let mut events = Vec::new();
    let mut patches = Vec::new();
    let mut trace = Vec::new();
    for step in &log.steps {
        // `execute` leaves committed outputs in the engine queues until `tick` drains them.
        // Collecting the command result here as well would duplicate every command output.
        engine.execute(step.command.clone())?;
        let tick = engine.tick(log.tick_delta_ms)?;
        events.extend_from_slice(tick.events());
        patches.extend_from_slice(tick.patches());
        trace.extend_from_slice(tick.trace());
    }
    Ok(ReplayRun {
        seed: log.seed,
        frame: ReplayFrame {
            snapshot: engine.snapshot()?,
            events,
            patches,
        },
        trace,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScenarioFixture {
    pub version: u32,
    pub id: String,
    pub seed: u64,
    pub tick_delta_ms: u64,
    #[serde(default)]
    pub initial_content: Vec<ContentEntry>,
    #[serde(default)]
    pub initial_world: BTreeMap<String, Value>,
    pub steps: Vec<ReplayStep>,
    #[serde(default)]
    pub expected: Option<ReplayFrame>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScenarioResult {
    pub id: String,
    pub seed: u64,
    pub passed: bool,
    pub run: ReplayRun,
    pub comparison: Option<ReplayComparison>,
}

pub fn run_scenario<F>(
    scenario: &ScenarioFixture,
    engine_factory: F,
) -> Result<ScenarioResult, EngineError>
where
    F: FnMut(u64) -> OpenRpgCore,
{
    if scenario.version != 1 {
        return Err(EngineError::validation(
            "SCENARIO_VERSION_UNSUPPORTED",
            format!("scenario version {} is unsupported", scenario.version),
        ));
    }
    if scenario.id.trim().is_empty() {
        return Err(EngineError::validation(
            "SCENARIO_ID_EMPTY",
            "scenario ID must not be empty",
        ));
    }
    let run = run_command_log(
        &CommandLog {
            version: 1,
            seed: scenario.seed,
            tick_delta_ms: scenario.tick_delta_ms,
            initial_content: scenario.initial_content.clone(),
            initial_world: scenario.initial_world.clone(),
            steps: scenario.steps.clone(),
        },
        engine_factory,
    )?;
    let comparison = scenario
        .expected
        .as_ref()
        .map(|expected| run.frame.compare(expected));
    let passed = comparison
        .as_ref()
        .is_none_or(|value| value.first_mismatch.is_none());
    Ok(ScenarioResult {
        id: scenario.id.clone(),
        seed: scenario.seed,
        passed,
        run,
        comparison,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BalanceReport {
    pub version: u32,
    pub seeds: Vec<u64>,
    pub runs: u64,
    pub passed: u64,
    pub failed: u64,
    pub event_counts: BTreeMap<String, u64>,
    pub patch_counts: BTreeMap<String, u64>,
    pub final_tick_total: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LootBalanceReport {
    pub version: u32,
    pub seeds: Vec<u64>,
    pub generations_per_seed: u32,
    pub rolls_per_generation: u32,
    pub total_items: u64,
    pub item_quantities: BTreeMap<String, u64>,
    pub per_seed: Vec<crate::loot::LootSimulation>,
}

pub fn build_loot_balance_report(
    table: &crate::loot::LootTable,
    generations: u32,
    rolls_per_generation: u32,
    context: &crate::loot::LootContext,
    seeds: &[u64],
) -> Result<LootBalanceReport, EngineError> {
    if seeds.is_empty() {
        return Err(EngineError::validation(
            "BALANCE_SEEDS_EMPTY",
            "loot balance report requires at least one seed",
        ));
    }
    let mut report = LootBalanceReport {
        version: 1,
        seeds: seeds.to_vec(),
        generations_per_seed: generations,
        rolls_per_generation,
        total_items: 0,
        item_quantities: BTreeMap::new(),
        per_seed: Vec::new(),
    };
    for seed in seeds {
        let simulation = table.simulate(generations, rolls_per_generation, context, *seed)?;
        report.total_items += simulation.total_items();
        for (item, quantity) in simulation.item_quantities() {
            *report.item_quantities.entry(item.clone()).or_default() += quantity;
        }
        report.per_seed.push(simulation);
    }
    Ok(report)
}

pub fn build_balance_report<F>(
    scenario: &ScenarioFixture,
    seeds: &[u64],
    mut engine_factory: F,
) -> Result<BalanceReport, EngineError>
where
    F: FnMut(u64) -> OpenRpgCore,
{
    if seeds.is_empty() {
        return Err(EngineError::validation(
            "BALANCE_SEEDS_EMPTY",
            "balance report requires at least one seed",
        ));
    }
    let mut report = BalanceReport {
        version: 1,
        seeds: seeds.to_vec(),
        runs: 0,
        passed: 0,
        failed: 0,
        event_counts: BTreeMap::new(),
        patch_counts: BTreeMap::new(),
        final_tick_total: 0,
    };
    for seed in seeds {
        let mut fixture = scenario.clone();
        fixture.seed = *seed;
        fixture.expected = None;
        let result = run_scenario(&fixture, &mut engine_factory)?;
        report.runs += 1;
        if result.passed {
            report.passed += 1;
        } else {
            report.failed += 1;
        }
        report.final_tick_total += result.run.frame.snapshot.tick();
        for event in &result.run.frame.events {
            *report
                .event_counts
                .entry(event.event_type().to_owned())
                .or_default() += 1;
        }
        for patch in &result.run.frame.patches {
            *report
                .patch_counts
                .entry(format!("{:?}", patch.op()))
                .or_default() += 1;
        }
    }
    Ok(report)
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
        let unique_ids = self
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<BTreeSet<_>>();
        if unique_ids.len() != self.entries.len() {
            return Err(StructuredError::new(
                "LOOT_ID_DUPLICATE",
                "loot entry IDs must be unique",
                Some("entries.id"),
            ));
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
    use crate::{Command, CommandContext, CommandOutcome, ContentEntry, EngineConfig, OpenRpgCore};
    use serde_json::json;

    fn replay_engine(seed: u64) -> OpenRpgCore {
        let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(seed));
        engine
            .commands_mut()
            .register("world.set", |context: &mut CommandContext<'_>, command| {
                let key = command.payload()["key"].as_str().unwrap();
                context.set_world_value(key, command.payload()["value"].clone());
                context.emit("world.changed", json!({"key": key}))?;
                Ok(CommandOutcome)
            })
            .unwrap();
        engine
    }

    fn sample_log(seed: u64) -> CommandLog {
        CommandLog {
            version: 1,
            seed,
            tick_delta_ms: 16,
            initial_content: vec![ContentEntry::new(
                "item",
                "game:starter",
                json!({"value": 1}),
            )],
            initial_world: BTreeMap::from([("chapter".into(), json!(1))]),
            steps: vec![ReplayStep {
                command: Command::new("world.set", json!({"key":"chapter", "value":2}))
                    .with_id("cmd:1"),
            }],
        }
    }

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
        log.append(
            OpenRpgEvent::new("evt:1", "combat.hit", 2, json!({"damage": 3}))
                .with_source(crate::EntityId::new("hero-1")),
        )
        .unwrap();
        log.append(OpenRpgEvent::new("evt:2", "quest.updated", 3, json!({})))
            .unwrap();
        assert_eq!(log.by_type("combat.hit").count(), 1);
        assert_eq!(log.since_tick(3).count(), 1);
        assert_eq!(log.matching(Some("combat.hit"), Some(2), None).count(), 1);
        assert_eq!(log.matching(None, None, Some("hero-1")).count(), 1);
        assert_eq!(
            log.append(OpenRpgEvent::new("evt:1", "combat.hit", 4, json!({})))
                .unwrap_err()
                .code,
            "EVENT_ID_DUPLICATE"
        );
    }

    #[test]
    fn replay_frame_compares_snapshot_events_and_patches() {
        let engine = OpenRpgCore::new(EngineConfig::default());
        let frame = ReplayFrame {
            snapshot: engine.snapshot().unwrap(),
            events: vec![OpenRpgEvent::new("evt:1", "world.changed", 1, json!({}))],
            patches: Vec::new(),
        };
        assert_eq!(
            frame.compare(&frame),
            ReplayComparison {
                snapshot_matches: true,
                events_match: true,
                patches_match: true,
                first_mismatch: None,
            }
        );
        let mut changed = frame.clone();
        changed.events.clear();
        assert!(!frame.compare(&changed).events_match);
    }

    #[test]
    fn command_log_replay_is_seeded_and_compares_complete_frames() {
        let log = sample_log(77);
        let first = run_command_log(&log, replay_engine).unwrap();
        let second = run_command_log(&log, replay_engine).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            first
                .frame
                .events
                .iter()
                .filter(|event| event.event_type() == "world.changed")
                .count(),
            1
        );
        assert_eq!(first.frame.patches.len(), 1);
        assert_eq!(first.frame.snapshot.tick(), 1);
        let snapshot = serde_json::to_value(&first.frame.snapshot).unwrap();
        assert_eq!(snapshot["world"]["chapter"], 2);
        assert!(snapshot["content"].get("game:starter").is_some());
        let mut changed = first.frame.clone();
        changed.patches.clear();
        let comparison = first.frame.compare(&changed);
        assert!(!comparison.patches_match);
        assert_eq!(comparison.first_mismatch.unwrap().section, "patches");

        let mut changed_log = sample_log(77);
        changed_log.steps[0].command =
            Command::new("world.set", json!({"key":"chapter", "value":99})).with_id("cmd:1");
        let changed_run = run_command_log(&changed_log, replay_engine).unwrap();
        let changed_snapshot = changed_run.frame;
        let mismatch = first
            .frame
            .compare(&changed_snapshot)
            .first_mismatch
            .unwrap();
        assert_eq!(mismatch.section, "snapshot");
        assert!(mismatch.path.unwrap().contains("/world/chapter"));

        let mut changed_events = first.frame.clone();
        changed_events.events.clear();
        let mismatch = first.frame.compare(&changed_events).first_mismatch.unwrap();
        assert_eq!(mismatch.section, "events");
        assert_eq!(mismatch.index, Some(0));
    }

    #[test]
    fn scenario_runner_and_balance_report_are_repeatable() {
        let log = sample_log(91);
        let baseline = run_command_log(&log, replay_engine).unwrap();
        let scenario = ScenarioFixture {
            version: 1,
            id: "smoke:world-write".into(),
            seed: 91,
            tick_delta_ms: log.tick_delta_ms,
            initial_content: log.initial_content,
            initial_world: log.initial_world,
            steps: log.steps,
            expected: Some(baseline.frame),
        };
        let first = run_scenario(&scenario, replay_engine).unwrap();
        let second = run_scenario(&scenario, replay_engine).unwrap();
        assert!(first.passed);
        assert_eq!(first, second);
        let report_a = build_balance_report(&scenario, &[91, 92, 93], replay_engine).unwrap();
        let report_b = build_balance_report(&scenario, &[91, 92, 93], replay_engine).unwrap();
        assert_eq!(report_a, report_b);
        assert_eq!(report_a.runs, 3);
        assert_eq!(report_a.event_counts["world.changed"], 3);
    }

    #[test]
    fn domain_loot_balance_report_is_repeatable_across_explicit_seeds() {
        let table = crate::loot::LootTable::new("game:balance")
            .unwrap()
            .with_entry(
                crate::loot::LootEntry::new(
                    "game:coin",
                    1,
                    crate::loot::QuantityRange::new(1, 2).unwrap(),
                )
                .unwrap(),
            );
        let first =
            build_loot_balance_report(&table, 5, 2, &crate::loot::LootContext::new(), &[3, 4])
                .unwrap();
        let second =
            build_loot_balance_report(&table, 5, 2, &crate::loot::LootContext::new(), &[3, 4])
                .unwrap();
        assert_eq!(first, second);
        assert_eq!(first.total_items, first.item_quantities["game:coin"]);
        assert_eq!(first.per_seed.len(), 2);
    }

    #[test]
    fn loot_simulation_rejects_duplicate_entry_ids() {
        let table = LootTable {
            entries: vec![
                LootEntry {
                    id: "game:coin".into(),
                    weight: 1,
                },
                LootEntry {
                    id: "game:coin".into(),
                    weight: 2,
                },
            ],
        };
        assert_eq!(table.simulate(1, 7).unwrap_err().code, "LOOT_ID_DUPLICATE");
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
