use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;
use crate::entity::EntityId;
use crate::event::{InputRequest, OpenRpgEvent};
use crate::patch::{StatePatch, escape_pointer_segment};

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
}

impl CommandSuccess {
    pub(crate) fn new(patches: Vec<StatePatch>, events: Vec<OpenRpgEvent>) -> Self {
        Self { patches, events }
    }

    pub fn patches(&self) -> &[StatePatch] {
        &self.patches
    }

    pub fn events(&self) -> &[OpenRpgEvent] {
        &self.events
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CommandResult {
    Success(CommandSuccess),
}

pub struct CommandContext<'a> {
    pub(crate) tick: u64,
    pub(crate) next_event_id: &'a mut u64,
    pub(crate) world: &'a mut BTreeMap<String, Value>,
    pub(crate) events: &'a mut VecDeque<OpenRpgEvent>,
    pub(crate) patches: &'a mut Vec<StatePatch>,
    pub(crate) pending_input_requests: &'a mut Vec<InputRequest>,
    pub(crate) trace: &'a mut Vec<String>,
}

impl CommandContext<'_> {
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

    pub fn emit(&mut self, event_type: impl Into<String>, payload: Value) {
        let id = format!("event:{}", *self.next_event_id);
        *self.next_event_id += 1;
        self.events
            .push_back(OpenRpgEvent::new(id, event_type, self.tick, payload));
    }

    pub fn emit_from(
        &mut self,
        event_type: impl Into<String>,
        source: EntityId,
        target: Option<EntityId>,
        payload: Value,
    ) {
        let id = format!("event:{}", *self.next_event_id);
        *self.next_event_id += 1;
        let mut event = OpenRpgEvent::new(id, event_type, self.tick, payload).with_source(source);
        if let Some(target) = target {
            event = event.with_target(target);
        }
        self.events.push_back(event);
    }

    pub fn request_input(&mut self, request: InputRequest) {
        self.pending_input_requests.push(request);
    }

    pub fn add_trace(&mut self, entry: impl Into<String>) {
        self.trace.push(entry.into());
    }
}

pub(crate) type CommandHandler = Arc<
    dyn for<'a> Fn(&mut CommandContext<'a>, &Command) -> Result<CommandOutcome, EngineError>
        + Send
        + Sync,
>;

#[derive(Default)]
pub(crate) struct CommandRegistry {
    handlers: BTreeMap<String, CommandHandler>,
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
    ) {
        self.registry
            .handlers
            .insert(command_type.into(), Arc::new(handler));
    }
}
