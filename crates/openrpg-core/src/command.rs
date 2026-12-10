use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::combat::CombatModeConfig;
use crate::component::ComponentRegistry;
use crate::content::{ContentEntry, ContentRegistry};
use crate::engine::{EngineError, ScheduledWork};
use crate::entity::EntityId;
use crate::entity::{EntityRegistry, EntityRegistryMut, EntityRegistryRef};
use crate::event::{AccessibilityMetadata, InputRequest, OpenRpgEvent};
use crate::extensions::ResolverRegistry;
use crate::factions::FactionState;
use crate::inventory::Inventory;
use crate::patch::{StatePatch, escape_pointer_segment};
use crate::progression::{Progression, ProgressionModel, ProgressionSignal};
use crate::quest::{QuestLog, QuestReward, QuestStatus};
use crate::rng::DeterministicRng;
use crate::world::{WorldChange, WorldScope, WorldState, WorldValue};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Command {
    id: Option<String>,
    command_type: String,
    actor_id: Option<EntityId>,
    payload: Value,
    #[serde(default)]
    metadata: BTreeMap<String, Value>,
}

impl Command {
    pub fn new(command_type: impl Into<String>, payload: Value) -> Self {
        Self {
            id: None,
            command_type: command_type.into(),
            actor_id: None,
            payload,
            metadata: BTreeMap::new(),
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with_actor(mut self, actor_id: EntityId) -> Self {
        self.actor_id = Some(actor_id);
        self
    }

    pub fn with_metadata(mut self, key: impl Into<String>, value: Value) -> Self {
        self.metadata.insert(key.into(), value);
        self
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn command_type(&self) -> &str {
        &self.command_type
    }

    pub fn payload(&self) -> &Value {
        &self.payload
    }

    pub fn actor_id(&self) -> Option<&EntityId> {
        self.actor_id.as_ref()
    }
    pub fn metadata(&self) -> &BTreeMap<String, Value> {
        &self.metadata
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandOutcome;

#[derive(Clone, Debug, PartialEq)]
pub struct CommandSuccess {
    patches: Vec<StatePatch>,
    events: Vec<OpenRpgEvent>,
    trace: Vec<String>,
    accessibility: Option<AccessibilityMetadata>,
    snapshot: Option<Value>,
}

impl CommandSuccess {
    pub(crate) fn new(
        patches: Vec<StatePatch>,
        events: Vec<OpenRpgEvent>,
        trace: Vec<String>,
        accessibility: Option<AccessibilityMetadata>,
        snapshot: Option<Value>,
    ) -> Self {
        Self {
            patches,
            events,
            trace,
            accessibility,
            snapshot,
        }
    }

    pub fn patches(&self) -> &[StatePatch] {
        &self.patches
    }

    pub fn events(&self) -> &[OpenRpgEvent] {
        &self.events
    }

    pub fn trace(&self) -> &[String] {
        &self.trace
    }
    pub fn accessibility(&self) -> Option<&AccessibilityMetadata> {
        self.accessibility.as_ref()
    }
    pub fn snapshot(&self) -> Option<&Value> {
        self.snapshot.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CommandResult {
    Success(CommandSuccess),
}

pub struct CommandContext<'a> {
    pub(crate) tick: u64,
    pub(crate) tick_delta_ms: u64,
    pub(crate) paused: bool,
    pub(crate) default_combat_config: CombatModeConfig,
    pub(crate) next_event_id: &'a mut u64,
    pub(crate) world: &'a mut BTreeMap<String, Value>,
    pub(crate) world_state: &'a mut WorldState,
    pub(crate) entities: &'a mut EntityRegistry,
    pub(crate) components: &'a ComponentRegistry,
    pub(crate) rng: &'a mut DeterministicRng,
    pub(crate) system_state: &'a mut BTreeMap<String, Value>,
    pub(crate) content: &'a ContentRegistry,
    pub(crate) progression: &'a mut Progression,
    pub(crate) quest_log: &'a mut QuestLog,
    pub(crate) factions: &'a mut FactionState,
    pub(crate) quest_inventory: &'a mut Inventory,
    pub(crate) resolvers: &'a ResolverRegistry,
    pub(crate) scheduled_work: &'a mut BTreeMap<(u64, u64), ScheduledWork>,
    pub(crate) next_scheduled_sequence: &'a mut u64,
    pub(crate) accessibility: Option<AccessibilityMetadata>,
    pub(crate) include_snapshot: bool,
    pub(crate) events: &'a mut VecDeque<OpenRpgEvent>,
    pub(crate) patches: &'a mut Vec<StatePatch>,
    pub(crate) pending_input_requests: &'a mut Vec<InputRequest>,
    pub(crate) trace: &'a mut Vec<String>,
}

impl CommandContext<'_> {
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn tick_delta_ms(&self) -> u64 {
        self.tick_delta_ms
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    pub fn default_combat_config(&self) -> CombatModeConfig {
        self.default_combat_config
    }

    pub fn entities_mut(&mut self) -> EntityRegistryMut<'_> {
        EntityRegistryMut {
            registry: self.entities,
            components: self.components,
            patches: self.patches,
        }
    }

    pub fn next_random_u64(&mut self) -> Result<u64, EngineError> {
        let previous = self.rng.state();
        let value = self.rng.next_u64();
        let current = self.rng.state();
        self.patches.push(StatePatch::replace(
            "/rng_state",
            serde_json::json!(current),
            Some(serde_json::json!(previous)),
        ));
        self.trace.push(format!("rng:next_u64:{value}"));
        Ok(value)
    }

    pub fn next_random_unit_f64(&mut self) -> Result<f64, EngineError> {
        let value = self.next_random_u64()?;
        Ok((value >> 11) as f64 / ((1u64 << 53) as f64))
    }

    pub fn next_random_range_u32(
        &mut self,
        range: std::ops::RangeInclusive<u32>,
    ) -> Result<u32, EngineError> {
        let previous = self.rng.state();
        let value = self.rng.range_u32(range);
        let current = self.rng.state();
        self.patches.push(StatePatch::replace(
            "/rng_state",
            serde_json::json!(current),
            Some(serde_json::json!(previous)),
        ));
        self.trace.push(format!("rng:range_u32:{value}"));
        Ok(value)
    }

    pub fn with_rng<T>(
        &mut self,
        operation: impl FnOnce(&mut DeterministicRng) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let previous = self.rng.state();
        let result = operation(self.rng)?;
        let current = self.rng.state();
        if current != previous {
            self.patches.push(StatePatch::replace(
                "/rng_state",
                serde_json::json!(current),
                Some(serde_json::json!(previous)),
            ));
            self.trace.push("rng:operation".into());
        }
        Ok(result)
    }

    pub fn resolve(&mut self, resolver: &str, input: &Value) -> Result<Value, EngineError> {
        let result = self.resolvers.resolve(resolver, input)?;
        self.trace.push(format!(
            "resolver:{resolver}:{}:{}",
            result.resolver_id(),
            serde_json::to_string(result.value()).unwrap_or_default()
        ));
        Ok(result.into_value())
    }

    pub fn schedule_command_after(
        &mut self,
        delay_steps: u64,
        command: Command,
    ) -> Result<(), EngineError> {
        let due_tick = self.tick.checked_add(delay_steps.max(1)).ok_or_else(|| {
            EngineError::validation(
                "SCHEDULE_TICK_OVERFLOW",
                "scheduled command due tick overflowed",
            )
        })?;
        let sequence = self.next_scheduled_sequence.checked_add(1).ok_or_else(|| {
            EngineError::validation(
                "SCHEDULE_SEQUENCE_EXHAUSTED",
                "scheduled work sequence is exhausted",
            )
        })?;
        *self.next_scheduled_sequence = sequence;
        self.scheduled_work
            .insert((due_tick, sequence), ScheduledWork::Command(command));
        Ok(())
    }

    pub fn schedule_event_after(
        &mut self,
        delay_steps: u64,
        event_type: impl Into<String>,
        payload: Value,
    ) -> Result<(), EngineError> {
        let due_tick = self.tick.checked_add(delay_steps.max(1)).ok_or_else(|| {
            EngineError::validation(
                "SCHEDULE_TICK_OVERFLOW",
                "scheduled event due tick overflowed",
            )
        })?;
        let next_event_id = self.next_event_id.checked_add(1).ok_or_else(|| {
            EngineError::validation("EVENT_COUNTER_EXHAUSTED", "event ID counter is exhausted")
        })?;
        let sequence = self.next_scheduled_sequence.checked_add(1).ok_or_else(|| {
            EngineError::validation(
                "SCHEDULE_SEQUENCE_EXHAUSTED",
                "scheduled work sequence is exhausted",
            )
        })?;
        let event = OpenRpgEvent::new(
            format!("event:{}", *self.next_event_id),
            event_type,
            due_tick,
            payload,
        );
        *self.next_event_id = next_event_id;
        *self.next_scheduled_sequence = sequence;
        self.scheduled_work
            .insert((due_tick, sequence), ScheduledWork::Event(event));
        Ok(())
    }

    pub fn system_value(&self, system_id: &str) -> Option<&Value> {
        self.system_state.get(system_id)
    }
    pub fn content_entry(&self, id: &str) -> Option<&ContentEntry> {
        self.content.get(id)
    }
    pub fn content_entries(&self) -> impl Iterator<Item = &ContentEntry> {
        self.content.iter()
    }
    pub fn entity_component(&self, entity_id: &EntityId, component_id: &str) -> Option<&Value> {
        self.entities
            .get(entity_id)
            .and_then(|entity| entity.component(component_id))
    }
    pub fn entities(&self) -> EntityRegistryRef<'_> {
        EntityRegistryRef {
            registry: self.entities,
        }
    }
    pub fn progression(&self) -> &Progression {
        self.progression
    }
    pub fn quest_log(&self) -> &QuestLog {
        self.quest_log
    }
    pub fn factions(&self) -> &FactionState {
        self.factions
    }
    pub fn quest_inventory(&self) -> &Inventory {
        self.quest_inventory
    }

    pub fn join_faction(
        &mut self,
        entity_id: &str,
        faction_id: &str,
        rank: Option<String>,
    ) -> Result<(), EngineError> {
        let before = self.factions.clone();
        self.factions.join(entity_id, faction_id, rank, self.tick)?;
        let after = self.factions.clone();
        self.record_replace("/factions", &before, &after)?;
        self.push_event_raw(
            "faction.joined",
            serde_json::json!({"entity_id":entity_id,"faction_id":faction_id}),
        )
    }

    pub fn leave_faction(&mut self, entity_id: &str, faction_id: &str) -> Result<(), EngineError> {
        let before = self.factions.clone();
        self.factions.leave(entity_id, faction_id)?;
        let after = self.factions.clone();
        self.record_replace("/factions", &before, &after)?;
        self.push_event_raw(
            "faction.left",
            serde_json::json!({"entity_id":entity_id,"faction_id":faction_id}),
        )
    }

    pub fn adjust_faction_reputation(
        &mut self,
        entity_id: &str,
        faction_id: &str,
        amount: i64,
    ) -> Result<i64, EngineError> {
        let before = self.factions.clone();
        let reputation = self
            .factions
            .adjust_reputation(entity_id, faction_id, amount)?;
        let after = self.factions.clone();
        self.record_replace("/factions", &before, &after)?;
        self.push_event_raw("faction.reputation_changed", serde_json::json!({"entity_id":entity_id,"faction_id":faction_id,"reputation":reputation}))?;
        Ok(reputation)
    }

    pub fn apply_progression_signal(
        &mut self,
        model: &ProgressionModel,
        signal: ProgressionSignal,
    ) -> Result<u32, EngineError> {
        let before = self.progression.clone();
        let gained = self.progression.apply_signal(model, signal)?;
        let after = self.progression.clone();
        self.record_replace("/progression", &before, &after)?;
        self.push_event_raw(
            "progression.changed",
            serde_json::json!({"points_gained": gained}),
        )?;
        Ok(gained)
    }

    pub fn accept_quest(&mut self, quest_id: &str) -> Result<(), EngineError> {
        let before = self.quest_log.clone();
        self.quest_log.accept_at(quest_id, self.tick)?;
        let after = self.quest_log.clone();
        self.record_replace("/quest_log", &before, &after)?;
        self.push_event_raw("quest.accepted", serde_json::json!({"quest_id": quest_id}))
    }

    pub fn fail_quest(&mut self, quest_id: &str) -> Result<(), EngineError> {
        let before = self.quest_log.clone();
        self.quest_log.fail(quest_id)?;
        let after = self.quest_log.clone();
        self.record_replace("/quest_log", &before, &after)?;
        self.push_event_raw("quest.failed", serde_json::json!({"quest_id": quest_id}))
    }

    pub fn choose_quest_outcome(
        &mut self,
        quest_id: &str,
        outcome_id: &str,
    ) -> Result<(), EngineError> {
        let quest_before = self.quest_log.clone();
        let result = self.quest_log.choose_outcome_result(quest_id, outcome_id)?;
        for reward in &result.rewards {
            match reward {
                QuestReward::Experience { amount } => {
                    let before = self.progression.clone();
                    self.progression.add_xp_total(*amount)?;
                    let after = self.progression.clone();
                    self.record_replace("/progression", &before, &after)?;
                }
                QuestReward::Item { item_id, quantity } => {
                    let before = self.quest_inventory.clone();
                    self.quest_inventory
                        .add_stack(item_id, *quantity, u32::MAX)?;
                    let after = self.quest_inventory.clone();
                    self.record_replace("/quest_inventory", &before, &after)?;
                }
                QuestReward::WorldFlag { key, value } => {
                    self.set_scoped_world_value(WorldScope::Global, key, WorldValue::Flag(*value))?;
                }
                QuestReward::Reputation { faction_id, amount } => {
                    let before = self.factions.clone();
                    self.factions
                        .adjust_reputation("party", faction_id, *amount)?;
                    let after = self.factions.clone();
                    self.record_replace("/factions", &before, &after)?;
                }
            }
        }
        let quest_after = self.quest_log.clone();
        self.record_replace("/quest_log", &quest_before, &quest_after)?;
        self.push_event_raw(
            "quest.outcome_selected",
            serde_json::to_value(result).map_err(|error| {
                EngineError::internal("QUEST_OUTCOME_SERIALIZE_FAILED", error.to_string())
            })?,
        )
    }

    pub fn expire_due_quests(&mut self) -> Result<Vec<String>, EngineError> {
        let before = self.quest_log.clone();
        let expired = self.quest_log.expire_due(self.tick);
        if !expired.is_empty() {
            let after = self.quest_log.clone();
            self.record_replace("/quest_log", &before, &after)?;
            for quest_id in &expired {
                self.push_event_raw(
                    "quest.failed",
                    serde_json::json!({"quest_id": quest_id, "reason":"expired"}),
                )?;
            }
        }
        Ok(expired)
    }

    pub(crate) fn process_quest_event(&mut self, event: &OpenRpgEvent) -> Result<(), EngineError> {
        let before = self.quest_log.clone();
        let changes = self.quest_log.process_event(event);
        if changes.is_empty() {
            return Ok(());
        }
        let after = self.quest_log.clone();
        self.record_replace("/quest_log", &before, &after)?;
        for change in changes {
            let quest_id = change
                .rsplit_once(':')
                .map_or(change.as_str(), |(quest_id, _)| quest_id);
            let status = self.quest_log.state(quest_id).map(|state| state.status());
            let (event_type, reason) = match status {
                Some(QuestStatus::Completed) => ("quest.completed", "completed"),
                Some(QuestStatus::Failed) => ("quest.failed", "failed"),
                _ => ("quest.objective_progressed", "progressed"),
            };
            self.push_event_raw(
                event_type,
                serde_json::json!({"quest_id": quest_id, "change": change, "reason": reason}),
            )?;
            self.trace.push(format!("quest:{change}"));
        }
        Ok(())
    }

    fn record_replace<T: Serialize>(
        &mut self,
        path: &str,
        before: &T,
        after: &T,
    ) -> Result<(), EngineError> {
        let previous = serde_json::to_value(before)
            .map_err(|error| EngineError::internal("STATE_SERIALIZE_FAILED", error.to_string()))?;
        let current = serde_json::to_value(after)
            .map_err(|error| EngineError::internal("STATE_SERIALIZE_FAILED", error.to_string()))?;
        if previous != current {
            self.patches
                .push(StatePatch::replace(path, current, Some(previous)));
        }
        Ok(())
    }

    fn push_event_raw(&mut self, event_type: &str, payload: Value) -> Result<(), EngineError> {
        let next_event_id = self.next_event_id.checked_add(1).ok_or_else(|| {
            EngineError::validation("EVENT_COUNTER_EXHAUSTED", "event ID counter is exhausted")
        })?;
        let mut event = OpenRpgEvent::new(
            format!("event:{}", *self.next_event_id),
            event_type,
            self.tick,
            payload,
        );
        if let Some(metadata) = &self.accessibility {
            event = event.with_accessibility(metadata.clone());
        }
        *self.next_event_id = next_event_id;
        self.events.push_back(event);
        Ok(())
    }

    pub fn set_system_value(
        &mut self,
        system_id: impl Into<String>,
        value: Value,
    ) -> Result<(), EngineError> {
        let system_id = system_id.into();
        if system_id.trim().is_empty() {
            return Err(EngineError::validation(
                "SYSTEM_STATE_ID_INVALID",
                "system state IDs cannot be empty",
            ));
        }
        let previous = self.system_state.get(&system_id).cloned();
        if previous.as_ref() == Some(&value) {
            return Ok(());
        }
        let path = format!("/system_state/{}", escape_pointer_segment(&system_id));
        self.patches.push(if let Some(previous) = &previous {
            StatePatch::replace(path, value.clone(), Some(previous.clone()))
        } else {
            StatePatch::add(path, value.clone())
        });
        self.system_state.insert(system_id.clone(), value.clone());
        self.emit(
            "system.stateChanged",
            serde_json::json!({"system_id": system_id, "previous": previous, "current": value}),
        )?;
        Ok(())
    }

    pub fn set_accessibility(&mut self, metadata: AccessibilityMetadata) {
        self.accessibility = Some(metadata);
    }

    pub fn request_snapshot(&mut self) {
        self.include_snapshot = true;
    }

    pub fn remove_system_value(&mut self, system_id: &str) -> Result<Option<Value>, EngineError> {
        let Some(previous) = self.system_state.remove(system_id) else {
            return Ok(None);
        };
        self.patches.push(StatePatch::remove(
            format!("/system_state/{}", escape_pointer_segment(system_id)),
            previous.clone(),
        ));
        self.emit(
            "system.stateRemoved",
            serde_json::json!({"system_id": system_id, "previous": previous}),
        )?;
        Ok(Some(previous))
    }

    pub fn set_scoped_world_value(
        &mut self,
        scope: WorldScope,
        key: impl Into<String>,
        value: WorldValue,
    ) -> Result<Option<WorldChange>, EngineError> {
        let key = key.into();
        let change = self.world_state.set(scope, key.clone(), value, self.tick)?;
        if let Some(change) = &change {
            let current = serde_json::to_value(&change.current).map_err(|error| {
                EngineError::internal("WORLD_SERIALIZE_FAILED", error.to_string())
            })?;
            let previous = serde_json::to_value(&change.previous).map_err(|error| {
                EngineError::internal("WORLD_SERIALIZE_FAILED", error.to_string())
            })?;
            let path = command_scoped_world_path(&change.address.scope, &key);
            self.patches.push(if change.previous.is_some() {
                StatePatch::replace(path, current, Some(previous))
            } else {
                StatePatch::add(path, current)
            });
            self.emit(
                "world.stateChanged",
                serde_json::to_value(change).map_err(|error| {
                    EngineError::internal("WORLD_SERIALIZE_FAILED", error.to_string())
                })?,
            )?;
        }
        Ok(change)
    }

    pub fn set_world_value(&mut self, key: &str, value: Value) {
        let previous = self.world.insert(key.to_string(), value.clone());
        let path = format!("/world/{}", escape_pointer_segment(key));
        self.patches.push(match previous {
            Some(previous) => StatePatch::replace(path, value, Some(previous)),
            None => StatePatch::add(path, value),
        });
    }

    pub fn remove_world_value(&mut self, key: &str) -> Option<Value> {
        let previous = self.world.remove(key)?;
        self.patches.push(StatePatch::remove(
            format!("/world/{}", escape_pointer_segment(key)),
            previous.clone(),
        ));
        Some(previous)
    }

    pub fn emit(
        &mut self,
        event_type: impl Into<String>,
        payload: Value,
    ) -> Result<(), EngineError> {
        let next_event_id = self.next_event_id.checked_add(1).ok_or_else(|| {
            EngineError::validation("EVENT_COUNTER_EXHAUSTED", "event ID counter is exhausted")
        })?;
        let id = format!("event:{}", *self.next_event_id);
        *self.next_event_id = next_event_id;
        let mut event = OpenRpgEvent::new(id, event_type, self.tick, payload);
        if let Some(metadata) = &self.accessibility {
            event = event.with_accessibility(metadata.clone());
        }
        self.events.push_back(event.clone());
        self.process_quest_event(&event)?;
        Ok(())
    }

    pub fn emit_from(
        &mut self,
        event_type: impl Into<String>,
        source: EntityId,
        target: Option<EntityId>,
        payload: Value,
    ) -> Result<(), EngineError> {
        let next_event_id = self.next_event_id.checked_add(1).ok_or_else(|| {
            EngineError::validation("EVENT_COUNTER_EXHAUSTED", "event ID counter is exhausted")
        })?;
        let id = format!("event:{}", *self.next_event_id);
        *self.next_event_id = next_event_id;
        let mut event = OpenRpgEvent::new(id, event_type, self.tick, payload).with_source(source);
        if let Some(target) = target {
            event = event.with_target(target);
        }
        if let Some(metadata) = &self.accessibility {
            event = event.with_accessibility(metadata.clone());
        }
        self.events.push_back(event.clone());
        self.process_quest_event(&event)?;
        Ok(())
    }

    pub fn request_input(&mut self, request: InputRequest) {
        let request = if let Some(metadata) = &self.accessibility {
            request.with_accessibility(metadata.clone())
        } else {
            request
        };
        self.pending_input_requests.push(request);
    }

    pub fn add_trace(&mut self, entry: impl Into<String>) {
        self.trace.push(entry.into());
    }
}

fn command_scoped_world_path(scope: &WorldScope, key: &str) -> String {
    let scope_path = match scope {
        WorldScope::Global => "global".to_owned(),
        WorldScope::Entity(id) => format!("entity/{}", escape_pointer_segment(id)),
        WorldScope::Region(id) => format!("region/{}", escape_pointer_segment(id)),
        WorldScope::Faction(id) => format!("faction/{}", escape_pointer_segment(id)),
    };
    format!("/world/scopes/{scope_path}/{}", escape_pointer_segment(key))
}

pub(crate) type CommandHandler = Arc<
    dyn for<'a> Fn(&mut CommandContext<'a>, &Command) -> Result<CommandOutcome, EngineError>
        + Send
        + Sync,
>;

#[derive(Clone, Default)]
pub(crate) struct CommandRegistry {
    handlers: BTreeMap<String, CommandHandler>,
    pub(crate) frozen: bool,
}

impl CommandRegistry {
    pub(crate) fn get(&self, command_type: &str) -> Option<CommandHandler> {
        self.handlers.get(command_type).cloned()
    }
}

pub struct CommandRegistryMut<'a> {
    pub(crate) registry: &'a mut CommandRegistry,
}

impl CommandRegistryMut<'_> {
    pub fn register(
        &mut self,
        command_type: impl Into<String>,
        handler: impl for<'a> Fn(
            &mut CommandContext<'a>,
            &Command,
        ) -> Result<CommandOutcome, EngineError>
        + Send
        + Sync
        + 'static,
    ) -> Result<(), EngineError> {
        let command_type = command_type.into();
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "commands cannot be registered after engine boot",
            ));
        }
        if command_type.trim().is_empty() {
            return Err(EngineError::validation(
                "COMMAND_TYPE_INVALID",
                "command type cannot be empty",
            ));
        }
        if self.registry.handlers.contains_key(&command_type) {
            return Err(EngineError::validation(
                "COMMAND_DUPLICATE",
                format!("command {command_type} is already registered"),
            ));
        }
        self.registry
            .handlers
            .insert(command_type, Arc::new(handler));
        Ok(())
    }
}
