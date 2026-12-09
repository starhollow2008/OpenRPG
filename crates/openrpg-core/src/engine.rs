use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::Value;
use thiserror::Error;

use crate::command::{
    Command, CommandContext, CommandRegistry, CommandRegistryMut, CommandResult, CommandSuccess,
};
use crate::component::{ComponentRegistry, ComponentRegistryMut};
use crate::content::{
    ContentEntry, ContentPack, ContentRegistry, ContentRegistryMut, ContentRegistryRef,
    ContentTypeRegistry, ContentTypeRegistryMut,
};
use crate::entity::{EntityRegistry, EntityRegistryMut, EntityRegistryRef};
use crate::event::{EventBus, EventSubscriptionId, InputRequest, OpenRpgEvent};
use crate::extensions::{HookRegistry, MiddlewareRegistry, ResolverRegistry};
use crate::interceptor::{InterceptorDecision, InterceptorRegistry, InterceptorRegistryMut};
use crate::module::ModuleDescriptor;
use crate::patch::{StatePatch, escape_pointer_segment};
use crate::rng::DeterministicRng;
use crate::rules::FormulaRegistry;
use crate::world::{WorldChange, WorldScope, WorldState, WorldValue};

#[derive(Clone, Debug, Default)]
pub struct EngineConfig {
    seed: u64,
}

impl EngineConfig {
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
#[error("{code}: {message}")]
pub struct EngineError {
    code: String,
    message: String,
    details: Option<BTreeMap<String, Value>>,
    path: Option<String>,
}

impl EngineError {
    pub fn validation(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            path: None,
        }
    }

    pub fn forbidden(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            path: None,
        }
    }

    pub(crate) fn internal(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            path: None,
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    pub fn with_detail(mut self, key: impl Into<String>, value: Value) -> Self {
        self.details
            .get_or_insert_with(BTreeMap::new)
            .insert(key.into(), value);
        self
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn details(&self) -> Option<&BTreeMap<String, Value>> {
        self.details.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TickResult {
    tick: u64,
    delta_ms: u64,
    events: Vec<OpenRpgEvent>,
    patches: Vec<StatePatch>,
    pending_input_requests: Vec<InputRequest>,
    trace: Vec<String>,
}

impl TickResult {
    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn delta_ms(&self) -> u64 {
        self.delta_ms
    }

    pub fn events(&self) -> &[OpenRpgEvent] {
        &self.events
    }

    pub fn patches(&self) -> &[StatePatch] {
        &self.patches
    }

    pub fn pending_input_requests(&self) -> &[InputRequest] {
        &self.pending_input_requests
    }
    pub fn trace(&self) -> &[String] {
        &self.trace
    }
}

pub struct OpenRpgCore {
    booted: bool,
    tick: u64,
    next_event_id: u64,
    rng: DeterministicRng,
    modules: Vec<ModuleDescriptor>,
    module_order: Vec<String>,
    content: ContentRegistry,
    content_types: ContentTypeRegistry,
    components: ComponentRegistry,
    entities: EntityRegistry,
    commands: CommandRegistry,
    interceptors: InterceptorRegistry,
    world: BTreeMap<String, Value>,
    world_state: WorldState,
    events: VecDeque<OpenRpgEvent>,
    event_bus: EventBus,
    hooks: HookRegistry,
    resolvers: ResolverRegistry,
    middleware: MiddlewareRegistry,
    formulas: FormulaRegistry,
    patches: Vec<StatePatch>,
    pending_input_requests: Vec<InputRequest>,
    trace: Vec<String>,
}

impl OpenRpgCore {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            booted: false,
            tick: 0,
            next_event_id: 0,
            rng: DeterministicRng::seeded(config.seed),
            modules: Vec::new(),
            module_order: Vec::new(),
            content: ContentRegistry::default(),
            content_types: ContentTypeRegistry::default(),
            components: ComponentRegistry::default(),
            entities: EntityRegistry::default(),
            commands: CommandRegistry::default(),
            interceptors: InterceptorRegistry::default(),
            world: BTreeMap::new(),
            world_state: WorldState::default(),
            events: VecDeque::new(),
            event_bus: EventBus::new(),
            hooks: HookRegistry::new(),
            resolvers: ResolverRegistry::new(),
            middleware: MiddlewareRegistry::new(),
            formulas: FormulaRegistry::new(),
            patches: Vec::new(),
            pending_input_requests: Vec::new(),
            trace: Vec::new(),
        }
    }

    pub fn register_module(&mut self, module: ModuleDescriptor) {
        self.modules.push(module);
    }

    pub fn boot(&mut self) -> Result<(), EngineError> {
        let mut unique_ids = BTreeSet::new();
        for module in &self.modules {
            if module.id().trim().is_empty() || module.version().trim().is_empty() {
                return Err(EngineError::validation(
                    "MODULE_DESCRIPTOR_INVALID",
                    "module IDs and versions cannot be empty",
                ));
            }
            if !unique_ids.insert(module.id()) {
                return Err(EngineError::validation(
                    "MODULE_ID_DUPLICATE",
                    format!("module {} is registered more than once", module.id()),
                ));
            }
        }
        let ids = self
            .modules
            .iter()
            .map(|module| module.id().to_string())
            .collect::<BTreeSet<_>>();

        for module in &self.modules {
            for required in module.required_modules() {
                if !ids.contains(required) {
                    return Err(EngineError::validation(
                        "MODULE_DEPENDENCY_MISSING",
                        format!("module {} requires missing module {required}", module.id()),
                    ));
                }
            }
            for optional in module.optional_modules() {
                if optional.is_empty() {
                    return Err(EngineError::validation(
                        "MODULE_OPTIONAL_DEPENDENCY_INVALID",
                        format!(
                            "module {} declares an empty optional dependency",
                            module.id()
                        ),
                    ));
                }
            }
        }

        self.module_order = sort_modules(&self.modules)?;
        self.booted = true;
        Ok(())
    }

    pub fn is_booted(&self) -> bool {
        self.booted
    }

    pub fn module_order(&self) -> Vec<&str> {
        self.module_order.iter().map(String::as_str).collect()
    }

    pub fn components_mut(&mut self) -> ComponentRegistryMut<'_> {
        ComponentRegistryMut {
            registry: &mut self.components,
        }
    }

    pub fn content_mut(&mut self) -> ContentRegistryMut<'_> {
        ContentRegistryMut {
            registry: &mut self.content,
            types: &self.content_types,
        }
    }

    pub fn content_types_mut(&mut self) -> ContentTypeRegistryMut<'_> {
        ContentTypeRegistryMut {
            registry: &mut self.content_types,
        }
    }

    pub fn content(&self) -> ContentRegistryRef<'_> {
        ContentRegistryRef {
            registry: &self.content,
        }
    }

    pub fn load_content_pack(&mut self, pack: ContentPack) -> Result<(), EngineError> {
        self.content.load_pack(pack, &self.content_types)
    }

    pub fn load_content_pack_json(&mut self, input: &str) -> Result<(), EngineError> {
        self.load_content_pack(ContentPack::from_json_str(input)?)
    }

    pub fn entities(&self) -> EntityRegistryRef<'_> {
        EntityRegistryRef {
            registry: &self.entities,
        }
    }

    pub fn entities_mut(&mut self) -> EntityRegistryMut<'_> {
        EntityRegistryMut {
            registry: &mut self.entities,
            components: &self.components,
            patches: &mut self.patches,
        }
    }

    pub fn commands_mut(&mut self) -> CommandRegistryMut<'_> {
        CommandRegistryMut {
            registry: &mut self.commands,
        }
    }

    pub fn interceptors_mut(&mut self) -> InterceptorRegistryMut<'_> {
        InterceptorRegistryMut {
            registry: &mut self.interceptors,
        }
    }

    pub fn execute(&mut self, command: Command) -> Result<CommandResult, EngineError> {
        for interceptor in self.interceptors.handlers_for(command.command_type()) {
            match interceptor(&command) {
                InterceptorDecision::Continue => {}
                InterceptorDecision::Deny(error) => return Err(error),
            }
        }

        let handler = self.commands.get(command.command_type()).ok_or_else(|| {
            EngineError::validation(
                "COMMAND_UNKNOWN",
                format!("command {} has not been registered", command.command_type()),
            )
        })?;

        let patch_start = self.patches.len();
        let event_start = self.events.len();
        let input_start = self.pending_input_requests.len();
        let trace_start = self.trace.len();
        let world_before = self.world.clone();
        let next_event_id_before = self.next_event_id;
        let mut context = CommandContext {
            tick: self.tick,
            next_event_id: &mut self.next_event_id,
            world: &mut self.world,
            events: &mut self.events,
            patches: &mut self.patches,
            pending_input_requests: &mut self.pending_input_requests,
            trace: &mut self.trace,
        };

        if let Err(error) = handler(&mut context, &command) {
            self.world = world_before;
            self.events.truncate(event_start);
            self.patches.truncate(patch_start);
            self.pending_input_requests.truncate(input_start);
            self.trace.truncate(trace_start);
            self.next_event_id = next_event_id_before;
            return Err(error);
        }

        let patches = self.patches[patch_start..].to_vec();
        let events = self.events.iter().skip(event_start).cloned().collect();
        for event in &events {
            self.event_bus.dispatch(event);
        }
        Ok(CommandResult::Success(CommandSuccess::new(patches, events)))
    }

    pub fn tick(&mut self, delta_ms: u64) -> TickResult {
        self.tick += 1;
        TickResult {
            tick: self.tick,
            delta_ms,
            events: self.events.drain(..).collect(),
            patches: self.drain_patches(),
            pending_input_requests: std::mem::take(&mut self.pending_input_requests),
            trace: std::mem::take(&mut self.trace),
        }
    }

    pub fn drain_patches(&mut self) -> Vec<StatePatch> {
        std::mem::take(&mut self.patches)
    }

    pub fn world_value(&self, key: &str) -> Option<&Value> {
        self.world.get(key)
    }

    pub fn world_values(&self) -> &BTreeMap<String, Value> {
        &self.world
    }

    pub fn world_state(&self) -> &WorldState {
        &self.world_state
    }

    pub fn set_world_history_enabled(&mut self, enabled: bool) {
        self.world_state.set_history_enabled(enabled);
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
            let path = scoped_world_path(&change.address.scope, &key);
            let current = serde_json::to_value(&change.current).map_err(|error| {
                EngineError::internal("WORLD_SERIALIZE_FAILED", error.to_string())
            })?;
            let previous = serde_json::to_value(&change.previous).map_err(|error| {
                EngineError::internal("WORLD_SERIALIZE_FAILED", error.to_string())
            })?;
            self.patches.push(match &change.previous {
                Some(_) => StatePatch::replace(path, current, Some(previous)),
                None => StatePatch::add(path, current),
            });
            let payload = serde_json::to_value(change).map_err(|error| {
                EngineError::internal("WORLD_SERIALIZE_FAILED", error.to_string())
            })?;
            let event = OpenRpgEvent::new(
                format!("event:{}", self.next_event_id),
                "world.stateChanged",
                self.tick,
                payload,
            );
            self.next_event_id = self.next_event_id.saturating_add(1);
            self.event_bus.dispatch(&event);
            self.events.push_back(event);
        }
        Ok(change)
    }

    pub fn remove_scoped_world_value(
        &mut self,
        scope: &WorldScope,
        key: &str,
    ) -> Option<WorldChange> {
        let change = self.world_state.remove(scope, key, self.tick)?;
        let path = scoped_world_path(scope, key);
        let previous = serde_json::to_value(&change.previous).expect("world values serialize");
        self.patches.push(StatePatch::remove(path, previous));
        let payload = serde_json::to_value(&change).expect("world changes serialize");
        let event = OpenRpgEvent::new(
            format!("event:{}", self.next_event_id),
            "world.stateChanged",
            self.tick,
            payload,
        );
        self.next_event_id = self.next_event_id.saturating_add(1);
        self.event_bus.dispatch(&event);
        self.events.push_back(event);
        Some(change)
    }

    pub fn world_flag(&self, key: &str) -> bool {
        self.world
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_world_flag(&mut self, key: &str, enabled: bool) {
        self.set_world_value(key, Value::Bool(enabled));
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

    pub fn current_tick(&self) -> u64 {
        self.tick
    }

    pub fn snapshot(&self) -> Result<StateSnapshot, EngineError> {
        Ok(StateSnapshot {
            schema_version: 1,
            tick: self.tick,
            next_event_id: self.next_event_id,
            rng_state: self.rng.state(),
            world: self.world.clone(),
            world_state: self.world_state.clone(),
            content: self.content.entries(),
            entities: self.entities.entries(),
            events: self.events.clone(),
            patches: self.patches.clone(),
            pending_input_requests: self.pending_input_requests.clone(),
            trace: self.trace.clone(),
        })
    }

    pub fn restore_snapshot(&mut self, snapshot: StateSnapshot) -> Result<(), EngineError> {
        if snapshot.schema_version != 1 {
            return Err(EngineError::validation(
                "SAVE_SCHEMA_UNSUPPORTED",
                format!("save schema {} is not supported", snapshot.schema_version),
            ));
        }

        self.tick = snapshot.tick;
        self.next_event_id = snapshot.next_event_id;
        self.rng = DeterministicRng::from_state(snapshot.rng_state);
        self.world = snapshot.world;
        self.world_state = snapshot.world_state;
        self.content = ContentRegistry::restore(snapshot.content);
        self.entities = EntityRegistry::restore(snapshot.entities);
        self.events = snapshot.events;
        self.patches = snapshot.patches;
        self.pending_input_requests = snapshot.pending_input_requests;
        self.trace = snapshot.trace;
        Ok(())
    }

    pub fn rng_mut(&mut self) -> &mut DeterministicRng {
        &mut self.rng
    }

    pub fn subscribe_event(
        &mut self,
        event_type: impl Into<String>,
        listener: impl Fn(&OpenRpgEvent) + Send + Sync + 'static,
    ) -> EventSubscriptionId {
        self.event_bus.subscribe(event_type, listener)
    }

    pub fn unsubscribe_event(&mut self, subscription: EventSubscriptionId) -> bool {
        self.event_bus.unsubscribe(subscription)
    }

    pub fn event_listener_count(&self, event_type: &str) -> usize {
        self.event_bus.listener_count(event_type)
    }

    pub fn hooks_mut(&mut self) -> &mut HookRegistry {
        &mut self.hooks
    }
    pub fn resolvers_mut(&mut self) -> &mut ResolverRegistry {
        &mut self.resolvers
    }
    pub fn middleware_mut(&mut self) -> &mut MiddlewareRegistry {
        &mut self.middleware
    }
    pub fn formulas_mut(&mut self) -> &mut FormulaRegistry {
        &mut self.formulas
    }
}

pub type OpenRPGCore = OpenRpgCore;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StateSnapshot {
    schema_version: u32,
    tick: u64,
    #[serde(default)]
    next_event_id: u64,
    #[serde(default)]
    rng_state: [u64; 4],
    world: BTreeMap<String, Value>,
    #[serde(default)]
    world_state: WorldState,
    content: BTreeMap<String, ContentEntry>,
    entities: BTreeMap<crate::entity::EntityId, crate::entity::Entity>,
    #[serde(default)]
    events: VecDeque<OpenRpgEvent>,
    #[serde(default)]
    patches: Vec<StatePatch>,
    #[serde(default)]
    pending_input_requests: Vec<InputRequest>,
    #[serde(default)]
    trace: Vec<String>,
}

impl StateSnapshot {
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn rng_state(&self) -> [u64; 4] {
        self.rng_state
    }

    pub fn pending_event_count(&self) -> usize {
        self.events.len()
    }
    pub fn pending_patch_count(&self) -> usize {
        self.patches.len()
    }
}

fn sort_modules(modules: &[ModuleDescriptor]) -> Result<Vec<String>, EngineError> {
    let by_id = modules
        .iter()
        .map(|module| (module.id().to_string(), module))
        .collect::<BTreeMap<_, _>>();
    let mut ordered = Vec::new();
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();

    for module in modules {
        visit_module(
            module.id(),
            &by_id,
            &mut visiting,
            &mut visited,
            &mut ordered,
        )?;
    }

    Ok(ordered)
}

fn scoped_world_path(scope: &WorldScope, key: &str) -> String {
    let scope_path = match scope {
        WorldScope::Global => "global".to_owned(),
        WorldScope::Entity(id) => format!("entity/{}", escape_pointer_segment(id)),
        WorldScope::Region(id) => format!("region/{}", escape_pointer_segment(id)),
        WorldScope::Faction(id) => format!("faction/{}", escape_pointer_segment(id)),
    };
    format!("/world/scopes/{scope_path}/{}", escape_pointer_segment(key))
}

fn visit_module(
    id: &str,
    by_id: &BTreeMap<String, &ModuleDescriptor>,
    visiting: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
    ordered: &mut Vec<String>,
) -> Result<(), EngineError> {
    if visited.contains(id) {
        return Ok(());
    }
    if !visiting.insert(id.to_string()) {
        return Err(EngineError::validation(
            "MODULE_DEPENDENCY_CYCLE",
            format!("module dependency cycle includes {id}"),
        ));
    }

    let module = by_id
        .get(id)
        .ok_or_else(|| EngineError::validation("MODULE_UNKNOWN", format!("unknown module {id}")))?;
    for required in module.required_modules() {
        visit_module(required, by_id, visiting, visited, ordered)?;
    }
    for optional in module.optional_modules() {
        if by_id.contains_key(optional) {
            visit_module(optional, by_id, visiting, visited, ordered)?;
        }
    }

    visiting.remove(id);
    visited.insert(id.to_string());
    ordered.push(id.to_string());
    Ok(())
}
