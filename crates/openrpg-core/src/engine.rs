use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use thiserror::Error;

use crate::combat::CombatModeConfig;
use crate::command::{
    Command, CommandContext, CommandRegistry, CommandRegistryMut, CommandResult, CommandSuccess,
};
use crate::component::{ComponentRegistry, ComponentRegistryMut};
use crate::config::{BootstrapConfig, ConfigFormat};
use crate::content::{
    ContentEntry, ContentFormat, ContentPack, ContentRegistry, ContentRegistryMut,
    ContentRegistryRef, ContentTypeRegistry, ContentTypeRegistryMut,
};
use crate::entity::{EntityRegistry, EntityRegistryMut, EntityRegistryRef};
use crate::event::{EventBus, EventSubscriptionId, InputRequest, OpenRpgEvent};
use crate::extensions::{HookRegistry, MiddlewareRegistry, ResolverRegistry};
use crate::factions::{FactionDefinition, FactionState};
use crate::interceptor::{InterceptorDecision, InterceptorRegistry, InterceptorRegistryMut};
use crate::inventory::Inventory;
use crate::modding::{ModManifest, resolve_mod_packs};
use crate::module::ModuleDescriptor;
use crate::patch::{StatePatch, escape_pointer_segment};
use crate::progression::Progression;
use crate::query::{QueryContext, QueryRegistry, QueryRegistryMut};
use crate::quest::{QuestDefinition, QuestLog};
use crate::rng::{DeterministicRng, RNG_ALGORITHM_ID, RNG_ALGORITHM_VERSION};
use crate::rules::FormulaRegistry;
use crate::save::SaveEnvelope;
use crate::tooling::EventLog;
use crate::world::{WorldChange, WorldScope, WorldState, WorldValue};

type TickHandler =
    Arc<dyn for<'a> Fn(&mut CommandContext<'a>) -> Result<(), EngineError> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum ScheduledWork {
    Command(Command),
    Event(OpenRpgEvent),
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct ScheduledWorkSnapshot {
    due_tick: u64,
    sequence: u64,
    work: ScheduledWork,
}

#[derive(Clone, Default)]
struct TickHandlerRegistry {
    handlers: Vec<(String, TickHandler)>,
    ids: BTreeSet<String>,
    frozen: bool,
}

pub struct TickHandlerRegistryMut<'a> {
    registry: &'a mut TickHandlerRegistry,
}

impl TickHandlerRegistryMut<'_> {
    pub fn register(
        &mut self,
        id: impl Into<String>,
        handler: impl for<'a> Fn(&mut CommandContext<'a>) -> Result<(), EngineError>
        + Send
        + Sync
        + 'static,
    ) -> Result<(), EngineError> {
        let id = id.into();
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "tick handlers cannot be registered after engine boot",
            ));
        }
        if id.trim().is_empty() {
            return Err(EngineError::validation(
                "TICK_HANDLER_ID_INVALID",
                "tick handler IDs cannot be empty",
            ));
        }
        if !self.registry.ids.insert(id.clone()) {
            return Err(EngineError::validation(
                "TICK_HANDLER_DUPLICATE",
                format!("tick handler {id} is already registered"),
            ));
        }
        self.registry.handlers.push((id, Arc::new(handler)));
        Ok(())
    }
}

fn builtin_tick_handlers() -> TickHandlerRegistry {
    let mut registry = TickHandlerRegistry::default();
    registry.ids.insert("core:quest_expiry".into());
    registry.handlers.push((
        "core:quest_expiry".into(),
        Arc::new(|context| {
            context.expire_due_quests()?;
            Ok(())
        }),
    ));
    registry
}

type SystemSerializeFn = Arc<dyn Fn(&Value) -> Result<Value, EngineError> + Send + Sync>;
type SystemRestoreFn = Arc<dyn Fn(&Value) -> Result<Value, EngineError> + Send + Sync>;
type SaveMigrationFn = Arc<dyn Fn(Value) -> Result<Value, EngineError> + Send + Sync>;
type DebugTraceFn = Arc<dyn Fn(&Value) -> Result<Vec<String>, EngineError> + Send + Sync>;

#[derive(Clone)]
struct SystemSerializer {
    version: u32,
    serialize: SystemSerializeFn,
    restore: SystemRestoreFn,
}

#[derive(Clone, Default)]
struct SystemSerializerRegistry {
    serializers: BTreeMap<String, SystemSerializer>,
    frozen: bool,
}

pub struct SystemSerializerRegistryMut<'a> {
    registry: &'a mut SystemSerializerRegistry,
}

impl SystemSerializerRegistryMut<'_> {
    pub fn register(
        &mut self,
        id: impl Into<String>,
        version: u32,
        serialize: impl Fn(&Value) -> Result<Value, EngineError> + Send + Sync + 'static,
        restore: impl Fn(&Value) -> Result<Value, EngineError> + Send + Sync + 'static,
    ) -> Result<(), EngineError> {
        let id = id.into();
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "system serializers cannot be registered after engine boot",
            ));
        }
        if id.trim().is_empty() || version == 0 {
            return Err(EngineError::validation(
                "SYSTEM_SERIALIZER_INVALID",
                "system serializer IDs and versions must be valid",
            ));
        }
        if self.registry.serializers.contains_key(&id) {
            return Err(EngineError::validation(
                "SYSTEM_SERIALIZER_DUPLICATE",
                format!("system serializer {id} is already registered"),
            ));
        }
        self.registry.serializers.insert(
            id,
            SystemSerializer {
                version,
                serialize: Arc::new(serialize),
                restore: Arc::new(restore),
            },
        );
        Ok(())
    }
}

#[derive(Clone, Default)]
struct SaveMigrationRegistry {
    migrations: BTreeMap<(String, u32), SaveMigrationFn>,
    frozen: bool,
}

pub struct SaveMigrationRegistryMut<'a> {
    registry: &'a mut SaveMigrationRegistry,
}

impl SaveMigrationRegistryMut<'_> {
    pub fn register(
        &mut self,
        system_id: impl Into<String>,
        from_version: u32,
        migration: impl Fn(Value) -> Result<Value, EngineError> + Send + Sync + 'static,
    ) -> Result<(), EngineError> {
        let system_id = system_id.into();
        let key = (system_id.clone(), from_version);
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "save migrations cannot be registered after engine boot",
            ));
        }
        if system_id.trim().is_empty() || from_version == 0 {
            return Err(EngineError::validation(
                "SAVE_MIGRATION_INVALID",
                "migration system ID and source version must be valid",
            ));
        }
        if self.registry.migrations.contains_key(&key) {
            return Err(EngineError::validation(
                "SAVE_MIGRATION_DUPLICATE",
                format!("migration {system_id} from version {from_version} is already registered"),
            ));
        }
        self.registry.migrations.insert(key, Arc::new(migration));
        Ok(())
    }
}

#[derive(Clone, Default)]
struct DebugTraceRegistry {
    providers: BTreeMap<String, DebugTraceFn>,
    frozen: bool,
}

pub struct DebugTraceRegistryMut<'a> {
    registry: &'a mut DebugTraceRegistry,
}

impl DebugTraceRegistryMut<'_> {
    pub fn register(
        &mut self,
        id: impl Into<String>,
        provider: impl Fn(&Value) -> Result<Vec<String>, EngineError> + Send + Sync + 'static,
    ) -> Result<(), EngineError> {
        let id = id.into();
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "debug trace providers cannot be registered after engine boot",
            ));
        }
        if id.trim().is_empty() {
            return Err(EngineError::validation(
                "DEBUG_TRACE_ID_INVALID",
                "debug trace provider IDs cannot be empty",
            ));
        }
        if self.registry.providers.contains_key(&id) {
            return Err(EngineError::validation(
                "DEBUG_TRACE_DUPLICATE",
                format!("debug trace provider {id} is already registered"),
            ));
        }
        self.registry.providers.insert(id, Arc::new(provider));
        Ok(())
    }
}

/// Staging surface supplied to module callbacks. Boot applies registrations to
/// cloned registries and commits them only after every callback succeeds.
pub struct ModuleRegistrar<'a> {
    content: &'a mut ContentRegistry,
    components: &'a mut ComponentRegistry,
    commands: &'a mut CommandRegistry,
    queries: &'a mut QueryRegistry,
    content_types: &'a mut ContentTypeRegistry,
    strict_validation: bool,
    formulas: &'a mut FormulaRegistry,
    interceptors: &'a mut InterceptorRegistry,
    hooks: &'a mut HookRegistry,
    resolvers: &'a mut ResolverRegistry,
    middleware: &'a mut MiddlewareRegistry,
    tick_handlers: &'a mut TickHandlerRegistry,
    serializers: &'a mut SystemSerializerRegistry,
    migrations: &'a mut SaveMigrationRegistry,
    debug_traces: &'a mut DebugTraceRegistry,
}

impl ModuleRegistrar<'_> {
    pub fn content_mut(&mut self) -> ContentRegistryMut<'_> {
        ContentRegistryMut {
            registry: self.content,
            types: self.content_types,
            strict: self.strict_validation,
        }
    }
    pub fn components_mut(&mut self) -> ComponentRegistryMut<'_> {
        ComponentRegistryMut {
            registry: self.components,
        }
    }
    pub fn commands_mut(&mut self) -> CommandRegistryMut<'_> {
        CommandRegistryMut {
            registry: self.commands,
        }
    }
    pub fn queries_mut(&mut self) -> QueryRegistryMut<'_> {
        QueryRegistryMut {
            registry: self.queries,
        }
    }
    pub fn content_types_mut(&mut self) -> ContentTypeRegistryMut<'_> {
        ContentTypeRegistryMut {
            registry: self.content_types,
        }
    }
    pub fn formulas_mut(&mut self) -> &mut FormulaRegistry {
        self.formulas
    }
    pub fn interceptors_mut(&mut self) -> InterceptorRegistryMut<'_> {
        InterceptorRegistryMut {
            registry: self.interceptors,
        }
    }
    pub fn hooks_mut(&mut self) -> &mut HookRegistry {
        self.hooks
    }
    pub fn resolvers_mut(&mut self) -> &mut ResolverRegistry {
        self.resolvers
    }
    pub fn middleware_mut(&mut self) -> &mut MiddlewareRegistry {
        self.middleware
    }
    pub fn tick_handlers_mut(&mut self) -> TickHandlerRegistryMut<'_> {
        TickHandlerRegistryMut {
            registry: self.tick_handlers,
        }
    }
    pub fn serializers_mut(&mut self) -> SystemSerializerRegistryMut<'_> {
        SystemSerializerRegistryMut {
            registry: self.serializers,
        }
    }
    pub fn migrations_mut(&mut self) -> SaveMigrationRegistryMut<'_> {
        SaveMigrationRegistryMut {
            registry: self.migrations,
        }
    }
    pub fn debug_traces_mut(&mut self) -> DebugTraceRegistryMut<'_> {
        DebugTraceRegistryMut {
            registry: self.debug_traces,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EngineConfig {
    seed: u64,
    tick_rate_ms: u64,
    max_catch_up_steps: u32,
}

impl EngineConfig {
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    pub fn with_tick_rate_ms(mut self, tick_rate_ms: u64) -> Self {
        self.tick_rate_ms = tick_rate_ms.max(1);
        self
    }

    pub fn with_max_catch_up_steps(mut self, max_steps: u32) -> Self {
        self.max_catch_up_steps = max_steps.max(1);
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
    simulation_steps: u32,
    command_errors: Vec<EngineError>,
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
    pub fn simulation_steps(&self) -> u32 {
        self.simulation_steps
    }
    pub fn command_errors(&self) -> &[EngineError] {
        &self.command_errors
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CommandExecutionTrace {
    pub command_id: Option<String>,
    pub command_type: String,
    pub tick: u64,
    pub entries: Vec<String>,
}

pub struct OpenRpgCore {
    booted: bool,
    tick: u64,
    tick_accumulator_ms: u64,
    tick_rate_ms: u64,
    max_catch_up_steps: u32,
    paused: bool,
    next_event_id: u64,
    rng: DeterministicRng,
    modules: Vec<ModuleDescriptor>,
    module_order: Vec<String>,
    content: ContentRegistry,
    content_types: ContentTypeRegistry,
    components: ComponentRegistry,
    entities: EntityRegistry,
    commands: CommandRegistry,
    queries: QueryRegistry,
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
    pending_commands: VecDeque<Command>,
    scheduled_work: BTreeMap<(u64, u64), ScheduledWork>,
    next_scheduled_sequence: u64,
    tick_handlers: TickHandlerRegistry,
    serializers: SystemSerializerRegistry,
    migrations: SaveMigrationRegistry,
    debug_traces: DebugTraceRegistry,
    system_state: BTreeMap<String, Value>,
    event_history: Vec<OpenRpgEvent>,
    command_traces: Vec<CommandExecutionTrace>,
    progression: Progression,
    quest_log: QuestLog,
    factions: FactionState,
    quest_inventory: Inventory,
    bootstrap_config: Option<BootstrapConfig>,
    pending_bootstrap_pack: Option<ContentPack>,
    pending_external_packs: Vec<ContentPack>,
    pending_mod_packs: Option<(Vec<ModManifest>, BTreeMap<String, ContentPack>)>,
    default_combat_config: CombatModeConfig,
    strict_validation: bool,
    dev_hot_reload: bool,
    default_locale: String,
}

impl OpenRpgCore {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            booted: false,
            tick: 0,
            tick_accumulator_ms: 0,
            tick_rate_ms: if config.tick_rate_ms == 0 {
                16
            } else {
                config.tick_rate_ms
            },
            max_catch_up_steps: if config.max_catch_up_steps == 0 {
                5
            } else {
                config.max_catch_up_steps
            },
            paused: false,
            next_event_id: 0,
            rng: DeterministicRng::seeded(config.seed),
            modules: Vec::new(),
            module_order: Vec::new(),
            content: ContentRegistry::default(),
            content_types: ContentTypeRegistry::with_builtins(),
            components: ComponentRegistry::with_builtins(),
            entities: EntityRegistry::default(),
            commands: CommandRegistry::default(),
            queries: QueryRegistry::default(),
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
            pending_commands: VecDeque::new(),
            scheduled_work: BTreeMap::new(),
            next_scheduled_sequence: 0,
            tick_handlers: builtin_tick_handlers(),
            serializers: SystemSerializerRegistry::default(),
            migrations: SaveMigrationRegistry::default(),
            debug_traces: DebugTraceRegistry::default(),
            system_state: BTreeMap::new(),
            event_history: Vec::new(),
            command_traces: Vec::new(),
            progression: Progression::new(),
            quest_log: QuestLog::new(),
            factions: FactionState::default(),
            quest_inventory: Inventory::new(),
            bootstrap_config: None,
            pending_bootstrap_pack: None,
            pending_external_packs: Vec::new(),
            pending_mod_packs: None,
            default_combat_config: CombatModeConfig::default(),
            strict_validation: true,
            dev_hot_reload: false,
            default_locale: "en".into(),
        }
    }

    pub fn register_module(&mut self, module: ModuleDescriptor) -> Result<(), EngineError> {
        if self.booted {
            return Err(EngineError::forbidden(
                "MODULE_REGISTRY_FROZEN",
                "modules cannot be registered after engine boot",
            ));
        }
        if self
            .bootstrap_config
            .as_ref()
            .is_some_and(|config| config.modules.get(module.id()) == Some(&false))
        {
            return Err(EngineError::validation(
                "MODULE_DISABLED",
                format!(
                    "module {} is disabled by bootstrap configuration",
                    module.id()
                ),
            ));
        }
        self.modules.push(module);
        Ok(())
    }

    pub fn from_bootstrap_config(config: BootstrapConfig) -> Result<Self, EngineError> {
        config.validate()?;
        let seed = if config.engine.rng_seed.eq_ignore_ascii_case("auto") {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| EngineError::internal("RNG_SEED_CLOCK_FAILED", error.to_string()))?
                .as_nanos() as u64
                ^ u64::from(std::process::id())
        } else if let Some(hex) = config.engine.rng_seed.strip_prefix("0x") {
            u64::from_str_radix(hex, 16).map_err(|error| {
                EngineError::validation("CONFIG_RNG_SEED_INVALID", error.to_string())
            })?
        } else {
            config.engine.rng_seed.parse::<u64>().map_err(|error| {
                EngineError::validation("CONFIG_RNG_SEED_INVALID", error.to_string())
            })?
        };
        let formats = config
            .content
            .formats
            .iter()
            .copied()
            .map(ContentFormat::from)
            .collect::<Vec<_>>();
        let pack = ContentPack::from_directory(Path::new(&config.content.root), &formats)?;
        let mut engine = Self::new(
            EngineConfig::default()
                .with_seed(seed)
                .with_tick_rate_ms(config.engine.tick_rate_ms),
        );
        engine.default_combat_config = config.combat.mode_config();
        engine.strict_validation = config.engine.strict_validation;
        engine.dev_hot_reload = config.engine.dev_hot_reload;
        engine.default_locale = config.localization.default_locale.clone();
        engine.bootstrap_config = Some(config);
        engine.pending_bootstrap_pack = Some(pack);
        Ok(engine)
    }

    pub fn from_bootstrap_str(input: &str, format: ConfigFormat) -> Result<Self, EngineError> {
        Self::from_bootstrap_config(BootstrapConfig::from_str(input, format)?)
    }

    pub fn load_mod_packs(
        &mut self,
        manifests: Vec<ModManifest>,
        packs: BTreeMap<String, ContentPack>,
    ) -> Result<(), EngineError> {
        if self.booted {
            return Err(EngineError::forbidden(
                "CONTENT_REGISTRY_FROZEN",
                "mod packs must be resolved before engine boot",
            ));
        }
        self.pending_mod_packs = Some((manifests, packs));
        Ok(())
    }

    pub fn default_combat_config(&self) -> CombatModeConfig {
        self.default_combat_config
    }
    pub fn strict_validation(&self) -> bool {
        self.strict_validation
    }
    pub fn dev_hot_reload_enabled(&self) -> bool {
        self.dev_hot_reload
    }
    pub fn default_locale(&self) -> &str {
        &self.default_locale
    }

    pub fn boot(&mut self) -> Result<(), EngineError> {
        let engine_version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .map_err(|error| EngineError::internal("ENGINE_VERSION_INVALID", error.to_string()))?;
        let mut unique_ids = BTreeSet::new();
        if let Some(config) = &self.bootstrap_config {
            for (id, enabled) in &config.modules {
                if *enabled && !self.modules.iter().any(|module| module.id() == id) {
                    return Err(EngineError::validation(
                        "MODULE_ENABLED_MISSING",
                        format!(
                            "bootstrap configuration enables module {id}, but it was not registered"
                        ),
                    ));
                }
            }
        }
        for module in &self.modules {
            if module.id().trim().is_empty() || module.version().trim().is_empty() {
                return Err(EngineError::validation(
                    "MODULE_DESCRIPTOR_INVALID",
                    "module IDs and versions cannot be empty",
                ));
            }
            semver::Version::parse(module.version()).map_err(|error| {
                EngineError::validation(
                    "MODULE_VERSION_INVALID",
                    format!(
                        "module {} has invalid semantic version {}: {error}",
                        module.id(),
                        module.version()
                    ),
                )
            })?;
            if let Some(requirement) = module.engine_version_requirement() {
                let requirement = semver::VersionReq::parse(requirement).map_err(|error| {
                    EngineError::validation(
                        "MODULE_ENGINE_REQUIREMENT_INVALID",
                        format!(
                            "module {} has invalid engine version requirement: {error}",
                            module.id()
                        ),
                    )
                })?;
                if !requirement.matches(&engine_version) {
                    return Err(EngineError::validation(
                        "MODULE_ENGINE_VERSION_INCOMPATIBLE",
                        format!(
                            "module {} requires engine {}, current engine is {}",
                            module.id(),
                            requirement,
                            engine_version
                        ),
                    ));
                }
            }
            if !unique_ids.insert(module.id()) {
                return Err(EngineError::validation(
                    "MODULE_ID_DUPLICATE",
                    format!("module {} is registered more than once", module.id()),
                ));
            }
        }
        for module in &self.modules {
            for required in module.required_modules() {
                let dependency = self
                    .modules
                    .iter()
                    .find(|candidate| candidate.id() == required);
                let Some(dependency) = dependency else {
                    return Err(EngineError::validation(
                        "MODULE_DEPENDENCY_MISSING",
                        format!("module {} requires missing module {required}", module.id()),
                    ));
                };
                validate_module_dependency(module, dependency)?;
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
                if let Some(dependency) = self
                    .modules
                    .iter()
                    .find(|candidate| candidate.id() == optional)
                {
                    validate_module_dependency(module, dependency)?;
                }
            }
        }

        let module_order = sort_modules(&self.modules)?;
        let mut components = self.components.clone();
        let mut content = self.content.clone();
        let mut commands = self.commands.clone();
        let mut queries = self.queries.clone();
        let mut content_types = self.content_types.clone();
        let mut formulas = self.formulas.clone();
        let mut interceptors = self.interceptors.clone();
        let mut hooks = self.hooks.clone();
        let mut resolvers = self.resolvers.clone();
        let mut middleware = self.middleware.clone();
        let mut tick_handlers = self.tick_handlers.clone();
        let mut serializers = self.serializers.clone();
        let mut migrations = self.migrations.clone();
        let mut debug_traces = self.debug_traces.clone();

        for module_id in &module_order {
            let module = self
                .modules
                .iter()
                .find(|module| module.id() == module_id)
                .ok_or_else(|| {
                    EngineError::internal(
                        "MODULE_ORDER_INVALID",
                        format!("module {module_id} is missing from the registration set"),
                    )
                })?;
            let mut registrar = ModuleRegistrar {
                content: &mut content,
                components: &mut components,
                commands: &mut commands,
                queries: &mut queries,
                content_types: &mut content_types,
                strict_validation: self.strict_validation,
                formulas: &mut formulas,
                interceptors: &mut interceptors,
                hooks: &mut hooks,
                resolvers: &mut resolvers,
                middleware: &mut middleware,
                tick_handlers: &mut tick_handlers,
                serializers: &mut serializers,
                migrations: &mut migrations,
                debug_traces: &mut debug_traces,
            };
            module.run_registration(&mut registrar)?;
        }

        if let Some(pack) = &self.pending_bootstrap_pack {
            content.load_pack(pack.clone(), &content_types, self.strict_validation)?;
        }
        for pack in &self.pending_external_packs {
            content.load_pack(pack.clone(), &content_types, self.strict_validation)?;
        }
        if let Some((manifests, packs)) = &self.pending_mod_packs {
            let base = ContentPack::new(content.entries().into_values().collect());
            let resolved = resolve_mod_packs(&base, manifests, packs, env!("CARGO_PKG_VERSION"))?;
            content = ContentRegistry::default();
            content.load_pack(resolved, &content_types, self.strict_validation)?;
        }
        content.validate_all(&content_types, self.strict_validation)?;

        let mut quest_log = QuestLog::new();
        let mut factions = FactionState::default();
        for entry in content.entries().values() {
            match entry.kind() {
                "quest" => {
                    let definition: QuestDefinition = serde_json::from_value(entry.data().clone())
                        .map_err(|error| {
                            EngineError::validation(
                                "QUEST_CONTENT_INVALID",
                                format!("quest {} cannot be decoded: {error}", entry.id()),
                            )
                        })?;
                    if definition.id() != entry.id() {
                        return Err(EngineError::validation(
                            "QUEST_CONTENT_ID_MISMATCH",
                            format!(
                                "quest content ID {} does not match definition ID {}",
                                entry.id(),
                                definition.id()
                            ),
                        ));
                    }
                    quest_log.register(definition)?;
                }
                "faction" => {
                    let definition: FactionDefinition =
                        serde_json::from_value(entry.data().clone()).map_err(|error| {
                            EngineError::validation(
                                "FACTION_CONTENT_INVALID",
                                format!("faction {} cannot be decoded: {error}", entry.id()),
                            )
                        })?;
                    if definition.id != entry.id() {
                        return Err(EngineError::validation(
                            "FACTION_CONTENT_ID_MISMATCH",
                            format!(
                                "faction content ID {} does not match definition ID {}",
                                entry.id(),
                                definition.id
                            ),
                        ));
                    }
                    factions.register(definition)?;
                }
                _ => {}
            }
        }
        quest_log.validate_graph()?;

        self.module_order = module_order;
        self.content = content;
        self.quest_log = quest_log;
        self.factions = factions;
        self.pending_bootstrap_pack = None;
        self.pending_external_packs.clear();
        self.pending_mod_packs = None;
        self.components = components;
        self.commands = commands;
        self.queries = queries;
        self.content_types = content_types;
        self.formulas = formulas;
        self.interceptors = interceptors;
        self.hooks = hooks;
        self.resolvers = resolvers;
        self.middleware = middleware;
        self.tick_handlers = tick_handlers;
        self.serializers = serializers;
        self.migrations = migrations;
        self.debug_traces = debug_traces;
        for id in self.serializers.serializers.keys() {
            self.system_state.entry(id.clone()).or_insert(Value::Null);
        }
        self.components.freeze();
        self.content.freeze();
        self.content_types.freeze();
        self.commands.frozen = true;
        self.queries.frozen = true;
        self.interceptors.freeze();
        self.hooks.freeze();
        self.resolvers.freeze();
        self.middleware.freeze();
        self.formulas.freeze();
        self.tick_handlers.frozen = true;
        self.serializers.frozen = true;
        self.migrations.frozen = true;
        self.debug_traces.frozen = true;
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
            strict: self.strict_validation,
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
        self.content
            .load_pack(pack, &self.content_types, self.strict_validation)
    }

    pub fn stage_content_pack(&mut self, pack: ContentPack) -> Result<(), EngineError> {
        if self.booted {
            return Err(EngineError::forbidden(
                "CONTENT_REGISTRY_FROZEN",
                "content packs must be staged before engine boot",
            ));
        }
        self.pending_external_packs.push(pack);
        Ok(())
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

    pub fn queries_mut(&mut self) -> QueryRegistryMut<'_> {
        QueryRegistryMut {
            registry: &mut self.queries,
        }
    }

    pub fn tick_handlers_mut(&mut self) -> TickHandlerRegistryMut<'_> {
        TickHandlerRegistryMut {
            registry: &mut self.tick_handlers,
        }
    }

    pub fn query(&self, query: &str, input: &Value) -> Result<Value, EngineError> {
        self.queries.execute(
            QueryContext {
                tick: self.tick,
                world: &self.world,
                entities: &self.entities,
                world_state: &self.world_state,
                progression: &self.progression,
                quest_log: &self.quest_log,
                factions: &self.factions,
                quest_inventory: &self.quest_inventory,
                system_state: &self.system_state,
                content: &self.content,
            },
            query,
            input,
        )
    }

    pub fn interceptors_mut(&mut self) -> InterceptorRegistryMut<'_> {
        InterceptorRegistryMut {
            registry: &mut self.interceptors,
        }
    }

    pub fn execute(&mut self, command: Command) -> Result<CommandResult, EngineError> {
        let trace_start = self.trace.len();
        let mut interceptor_trace = Vec::new();
        for interceptor in self.interceptors.handlers_for(command.command_type()) {
            interceptor_trace.push(format!("interceptor:{}", interceptor.id));
            match (interceptor.handler)(&command) {
                InterceptorDecision::Continue => {}
                InterceptorDecision::Deny(error) => {
                    return Err(error.with_detail("trace", serde_json::json!(interceptor_trace)));
                }
            }
        }

        let handler = self.commands.get(command.command_type()).ok_or_else(|| {
            EngineError::validation(
                "COMMAND_UNKNOWN",
                format!("command {} has not been registered", command.command_type()),
            )
        })?;

        let hook_context = serde_json::to_value(&command).map_err(|error| {
            EngineError::internal("COMMAND_SERIALIZE_FAILED", error.to_string())
        })?;
        let before_hooks = self.hooks.emit("command.before", &hook_context)?;
        self.trace.extend(interceptor_trace);
        self.trace.extend(
            before_hooks
                .iter()
                .map(|entry| format!("hook:{}:{}", entry.event(), entry.id())),
        );

        let patch_start = self.patches.len();
        let event_start = self.events.len();
        let input_start = self.pending_input_requests.len();
        let world_before = self.world.clone();
        let world_state_before = self.world_state.clone();
        let entities_before = self.entities.clone();
        let rng_before = self.rng.clone();
        let system_state_before = self.system_state.clone();
        let progression_before = self.progression.clone();
        let quest_log_before = self.quest_log.clone();
        let factions_before = self.factions.clone();
        let quest_inventory_before = self.quest_inventory.clone();
        let scheduled_work_before = self.scheduled_work.clone();
        let next_scheduled_sequence_before = self.next_scheduled_sequence;
        let next_event_id_before = self.next_event_id;
        let mut context = CommandContext {
            tick: self.tick,
            tick_delta_ms: self.tick_rate_ms,
            paused: self.paused,
            default_combat_config: self.default_combat_config,
            next_event_id: &mut self.next_event_id,
            world: &mut self.world,
            world_state: &mut self.world_state,
            entities: &mut self.entities,
            components: &self.components,
            rng: &mut self.rng,
            system_state: &mut self.system_state,
            content: &self.content,
            progression: &mut self.progression,
            quest_log: &mut self.quest_log,
            factions: &mut self.factions,
            quest_inventory: &mut self.quest_inventory,
            resolvers: &self.resolvers,
            scheduled_work: &mut self.scheduled_work,
            next_scheduled_sequence: &mut self.next_scheduled_sequence,
            accessibility: None,
            include_snapshot: false,
            events: &mut self.events,
            patches: &mut self.patches,
            pending_input_requests: &mut self.pending_input_requests,
            trace: &mut self.trace,
        };

        let middleware = &self.middleware;
        let mut middleware_trace = Vec::new();
        let execution = middleware.execute_traced(
            &command,
            |current_command| {
                handler(&mut context, current_command)?;
                Ok(Value::Null)
            },
            &mut middleware_trace,
        );
        let accessibility = context.accessibility.clone();
        let include_snapshot = context.include_snapshot;
        drop(context);
        let handler_trace = self.trace[trace_start + before_hooks.len()..].to_vec();
        self.trace.truncate(trace_start + before_hooks.len());
        self.trace.extend(
            middleware_trace
                .into_iter()
                .map(|id| format!("middleware:{id}")),
        );
        self.trace.extend(handler_trace);

        let after_hooks = match execution {
            Ok(_) => self.hooks.emit("command.after", &hook_context),
            Err(error) => Err(error),
        };
        let after_hooks = match after_hooks {
            Ok(hooks) => hooks,
            Err(error) => {
                self.world = world_before;
                self.world_state = world_state_before;
                self.entities = entities_before;
                self.rng = rng_before;
                self.system_state = system_state_before;
                self.progression = progression_before;
                self.quest_log = quest_log_before;
                self.factions = factions_before;
                self.quest_inventory = quest_inventory_before;
                self.scheduled_work = scheduled_work_before;
                self.next_scheduled_sequence = next_scheduled_sequence_before;
                self.events.truncate(event_start);
                self.patches.truncate(patch_start);
                self.pending_input_requests.truncate(input_start);
                self.trace.truncate(trace_start);
                self.next_event_id = next_event_id_before;
                return Err(error);
            }
        };

        self.trace.extend(
            after_hooks
                .into_iter()
                .map(|entry| format!("hook:{}:{}", entry.event(), entry.id())),
        );

        let snapshot = if include_snapshot {
            match self.snapshot().and_then(|snapshot| {
                serde_json::to_value(snapshot).map_err(|error| {
                    EngineError::internal("COMMAND_SNAPSHOT_FAILED", error.to_string())
                })
            }) {
                Ok(snapshot) => Some(snapshot),
                Err(error) => {
                    self.world = world_before;
                    self.world_state = world_state_before;
                    self.entities = entities_before;
                    self.rng = rng_before;
                    self.system_state = system_state_before;
                    self.progression = progression_before;
                    self.quest_log = quest_log_before;
                    self.factions = factions_before;
                    self.quest_inventory = quest_inventory_before;
                    self.scheduled_work = scheduled_work_before;
                    self.next_scheduled_sequence = next_scheduled_sequence_before;
                    self.events.truncate(event_start);
                    self.patches.truncate(patch_start);
                    self.pending_input_requests.truncate(input_start);
                    self.trace.truncate(trace_start);
                    self.next_event_id = next_event_id_before;
                    return Err(error);
                }
            }
        } else {
            None
        };

        let patches = self.patches[patch_start..].to_vec();
        let events = self
            .events
            .iter()
            .skip(event_start)
            .cloned()
            .collect::<Vec<_>>();
        let trace = self.trace[trace_start..].to_vec();
        for event in &events {
            self.event_bus.dispatch(event);
        }
        self.event_history.extend(events.iter().cloned());
        self.command_traces.push(CommandExecutionTrace {
            command_id: command.id().map(str::to_owned),
            command_type: command.command_type().to_owned(),
            tick: self.tick,
            entries: trace.clone(),
        });
        Ok(CommandResult::Success(CommandSuccess::new(
            patches,
            events,
            trace,
            accessibility,
            snapshot,
        )))
    }

    fn process_scheduled_event(&mut self, event: OpenRpgEvent) -> Result<(), EngineError> {
        let quest_before = self.quest_log.clone();
        let next_event_id_before = self.next_event_id;
        let event_start = self.events.len();
        let patch_start = self.patches.len();
        let trace_start = self.trace.len();
        self.events.push_back(event.clone());
        let mut context = CommandContext {
            tick: self.tick,
            tick_delta_ms: self.tick_rate_ms,
            paused: self.paused,
            default_combat_config: self.default_combat_config,
            next_event_id: &mut self.next_event_id,
            world: &mut self.world,
            world_state: &mut self.world_state,
            entities: &mut self.entities,
            components: &self.components,
            rng: &mut self.rng,
            system_state: &mut self.system_state,
            content: &self.content,
            progression: &mut self.progression,
            quest_log: &mut self.quest_log,
            factions: &mut self.factions,
            quest_inventory: &mut self.quest_inventory,
            resolvers: &self.resolvers,
            scheduled_work: &mut self.scheduled_work,
            next_scheduled_sequence: &mut self.next_scheduled_sequence,
            accessibility: None,
            include_snapshot: false,
            events: &mut self.events,
            patches: &mut self.patches,
            pending_input_requests: &mut self.pending_input_requests,
            trace: &mut self.trace,
        };
        let result = context.process_quest_event(&event);
        drop(context);
        if let Err(error) = result {
            self.quest_log = quest_before;
            self.next_event_id = next_event_id_before;
            self.events.truncate(event_start);
            self.patches.truncate(patch_start);
            self.trace.truncate(trace_start);
            return Err(error);
        }
        let committed = self
            .events
            .iter()
            .skip(event_start)
            .cloned()
            .collect::<Vec<_>>();
        for committed_event in &committed {
            self.event_bus.dispatch(committed_event);
        }
        self.event_history.extend(committed);
        Ok(())
    }

    pub fn enqueue_command(&mut self, command: Command) {
        self.pending_commands.push_back(command);
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn tick(&mut self, delta_ms: u64) -> Result<TickResult, EngineError> {
        let mut simulation_steps = 0;
        let mut command_errors = Vec::new();
        if !self.paused {
            self.tick_accumulator_ms =
                self.tick_accumulator_ms
                    .checked_add(delta_ms)
                    .ok_or_else(|| {
                        EngineError::validation(
                            "TICK_DELTA_OVERFLOW",
                            "accumulated host delta exceeded u64 milliseconds",
                        )
                    })?;
            while self.tick_accumulator_ms >= self.tick_rate_ms
                && simulation_steps < self.max_catch_up_steps
            {
                self.tick = self.tick.checked_add(1).ok_or_else(|| {
                    EngineError::validation(
                        "TICK_COUNTER_EXHAUSTED",
                        "simulation tick counter is exhausted",
                    )
                })?;
                self.tick_accumulator_ms -= self.tick_rate_ms;
                simulation_steps += 1;
                let due_work = self
                    .scheduled_work
                    .range(..=(self.tick, u64::MAX))
                    .map(|(key, _)| *key)
                    .collect::<Vec<_>>();
                for key in due_work {
                    let Some(work) = self.scheduled_work.remove(&key) else {
                        continue;
                    };
                    match work {
                        ScheduledWork::Command(command) => {
                            if let Err(error) = self.execute(command) {
                                command_errors.push(error);
                            }
                        }
                        ScheduledWork::Event(event) => {
                            if let Err(error) = self.process_scheduled_event(event) {
                                command_errors.push(error);
                            }
                        }
                    }
                }
                while let Some(command) = self.pending_commands.pop_front() {
                    if let Err(error) = self.execute(command) {
                        command_errors.push(error);
                    }
                }
                for (id, handler) in self.tick_handlers.handlers.clone() {
                    let patch_start = self.patches.len();
                    let event_start = self.events.len();
                    let input_start = self.pending_input_requests.len();
                    let trace_start = self.trace.len();
                    let world_before = self.world.clone();
                    let world_state_before = self.world_state.clone();
                    let entities_before = self.entities.clone();
                    let rng_before = self.rng.clone();
                    let system_state_before = self.system_state.clone();
                    let progression_before = self.progression.clone();
                    let quest_log_before = self.quest_log.clone();
                    let factions_before = self.factions.clone();
                    let quest_inventory_before = self.quest_inventory.clone();
                    let scheduled_work_before = self.scheduled_work.clone();
                    let next_scheduled_sequence_before = self.next_scheduled_sequence;
                    let next_event_id_before = self.next_event_id;
                    let mut context = CommandContext {
                        tick: self.tick,
                        tick_delta_ms: self.tick_rate_ms,
                        paused: self.paused,
                        default_combat_config: self.default_combat_config,
                        next_event_id: &mut self.next_event_id,
                        world: &mut self.world,
                        world_state: &mut self.world_state,
                        entities: &mut self.entities,
                        components: &self.components,
                        rng: &mut self.rng,
                        system_state: &mut self.system_state,
                        content: &self.content,
                        progression: &mut self.progression,
                        quest_log: &mut self.quest_log,
                        factions: &mut self.factions,
                        quest_inventory: &mut self.quest_inventory,
                        resolvers: &self.resolvers,
                        scheduled_work: &mut self.scheduled_work,
                        next_scheduled_sequence: &mut self.next_scheduled_sequence,
                        accessibility: None,
                        include_snapshot: false,
                        events: &mut self.events,
                        patches: &mut self.patches,
                        pending_input_requests: &mut self.pending_input_requests,
                        trace: &mut self.trace,
                    };
                    let result = handler(&mut context);
                    drop(context);
                    match result {
                        Ok(()) => {
                            if id != "core:quest_expiry" {
                                self.trace.push(format!("tick_handler:{id}"));
                            }
                            let committed_events = self
                                .events
                                .iter()
                                .skip(event_start)
                                .cloned()
                                .collect::<Vec<_>>();
                            for event in &committed_events {
                                self.event_bus.dispatch(event);
                            }
                            self.event_history.extend(committed_events);
                        }
                        Err(error) => {
                            self.world = world_before;
                            self.world_state = world_state_before;
                            self.entities = entities_before;
                            self.rng = rng_before;
                            self.system_state = system_state_before;
                            self.progression = progression_before;
                            self.quest_log = quest_log_before;
                            self.factions = factions_before;
                            self.quest_inventory = quest_inventory_before;
                            self.scheduled_work = scheduled_work_before;
                            self.next_scheduled_sequence = next_scheduled_sequence_before;
                            self.events.truncate(event_start);
                            self.patches.truncate(patch_start);
                            self.pending_input_requests.truncate(input_start);
                            self.trace.truncate(trace_start);
                            self.next_event_id = next_event_id_before;
                            command_errors.push(error);
                        }
                    }
                }
            }
        }
        Ok(TickResult {
            tick: self.tick,
            delta_ms,
            events: self.events.drain(..).collect(),
            patches: self.drain_patches(),
            pending_input_requests: std::mem::take(&mut self.pending_input_requests),
            trace: std::mem::take(&mut self.trace),
            simulation_steps,
            command_errors,
        })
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
        if self.world_state.get(&scope, &key) == Some(&value) {
            return Ok(None);
        }
        let next_event_id = self.next_event_id.checked_add(1).ok_or_else(|| {
            EngineError::validation("EVENT_COUNTER_EXHAUSTED", "event ID counter is exhausted")
        })?;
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
            self.next_event_id = next_event_id;
            self.event_bus.dispatch(&event);
            self.event_history.push(event.clone());
            self.events.push_back(event);
        }
        Ok(change)
    }

    pub fn remove_scoped_world_value(
        &mut self,
        scope: &WorldScope,
        key: &str,
    ) -> Result<Option<WorldChange>, EngineError> {
        if self.world_state.get(scope, key).is_none() {
            return Ok(None);
        }
        let next_event_id = self.next_event_id.checked_add(1).ok_or_else(|| {
            EngineError::validation("EVENT_COUNTER_EXHAUSTED", "event ID counter is exhausted")
        })?;
        let Some(change) = self.world_state.remove(scope, key, self.tick) else {
            return Ok(None);
        };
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
        self.next_event_id = next_event_id;
        self.event_bus.dispatch(&event);
        self.event_history.push(event.clone());
        self.events.push_back(event);
        Ok(Some(change))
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
        let system_state = self
            .system_state
            .iter()
            .map(|(id, state)| {
                let serializer = self.serializers.serializers.get(id).ok_or_else(|| {
                    EngineError::validation(
                        "SYSTEM_SERIALIZER_MISSING",
                        format!("system {id} has state but no registered serializer"),
                    )
                })?;
                Ok((
                    id.clone(),
                    SystemStatePayload {
                        version: serializer.version,
                        payload: (serializer.serialize)(state)?,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>, EngineError>>()?;
        let module_versions = self
            .modules
            .iter()
            .map(|module| (module.id().to_owned(), module.version().to_owned()))
            .collect();
        Ok(StateSnapshot {
            schema_version: 1,
            rng_algorithm: RNG_ALGORITHM_ID.to_owned(),
            rng_algorithm_version: RNG_ALGORITHM_VERSION,
            module_versions,
            system_state,
            progression: self.progression.clone(),
            quest_log: self.quest_log.clone(),
            factions: self.factions.clone(),
            quest_inventory: self.quest_inventory.clone(),
            event_history: self.event_history.clone(),
            command_traces: self.command_traces.clone(),
            tick: self.tick,
            tick_accumulator_ms: self.tick_accumulator_ms,
            pending_commands: self.pending_commands.clone(),
            scheduled_work: self
                .scheduled_work
                .iter()
                .map(|((due_tick, sequence), work)| ScheduledWorkSnapshot {
                    due_tick: *due_tick,
                    sequence: *sequence,
                    work: work.clone(),
                })
                .collect(),
            next_scheduled_sequence: self.next_scheduled_sequence,
            paused: self.paused,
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

    pub fn save_envelope(&self) -> Result<SaveEnvelope, EngineError> {
        let snapshot = self.snapshot()?;
        let module_versions =
            serde_json::to_value(snapshot.module_versions()).map_err(|error| {
                EngineError::internal("SAVE_METADATA_SERIALIZE_FAILED", error.to_string())
            })?;
        SaveEnvelope::new(1, snapshot.tick(), &snapshot)
            .map(|envelope| envelope.with_metadata("module_versions", module_versions))
    }

    pub fn restore_envelope(&mut self, envelope: &SaveEnvelope) -> Result<(), EngineError> {
        if envelope.schema_version() != 1 {
            return Err(EngineError::validation(
                "SAVE_SCHEMA_UNSUPPORTED",
                format!("save schema {} is not supported", envelope.schema_version()),
            ));
        }
        let snapshot: StateSnapshot = envelope.snapshot()?;
        if envelope.tick() != snapshot.tick() {
            return Err(EngineError::validation(
                "SAVE_TICK_MISMATCH",
                "save envelope tick does not match the embedded snapshot tick",
            ));
        }
        self.restore_snapshot(snapshot)
    }

    pub fn restore_snapshot(&mut self, snapshot: StateSnapshot) -> Result<(), EngineError> {
        if snapshot.schema_version != 1 {
            return Err(EngineError::validation(
                "SAVE_SCHEMA_UNSUPPORTED",
                format!("save schema {} is not supported", snapshot.schema_version),
            ));
        }
        if snapshot.rng_algorithm != RNG_ALGORITHM_ID
            || snapshot.rng_algorithm_version != RNG_ALGORITHM_VERSION
        {
            return Err(EngineError::validation(
                "SAVE_RNG_ALGORITHM_UNSUPPORTED",
                format!(
                    "snapshot uses RNG {} version {}, but this engine supports {} version {}",
                    snapshot.rng_algorithm,
                    snapshot.rng_algorithm_version,
                    RNG_ALGORITHM_ID,
                    RNG_ALGORITHM_VERSION
                ),
            ));
        }
        if !DeterministicRng::is_valid_state(&snapshot.rng_state) {
            return Err(EngineError::validation(
                "SAVE_RNG_STATE_INVALID",
                "snapshot RNG state cannot be all zeroes",
            ));
        }
        if !self.modules.is_empty() {
            for module in &self.modules {
                if snapshot.module_versions.get(module.id()) != Some(&module.version().to_owned()) {
                    return Err(EngineError::validation(
                        "SAVE_MODULE_VERSION_MISMATCH",
                        format!(
                            "snapshot module {} version does not match the registered module",
                            module.id()
                        ),
                    ));
                }
            }
            if snapshot.module_versions.len() != self.modules.len() {
                return Err(EngineError::validation(
                    "SAVE_MODULE_SET_MISMATCH",
                    "snapshot module set does not match the registered module set",
                ));
            }
        }

        let mut restored_system_state = BTreeMap::new();
        for (id, mut payload) in snapshot.system_state {
            let serializer = self.serializers.serializers.get(&id).ok_or_else(|| {
                EngineError::validation(
                    "SYSTEM_SERIALIZER_UNKNOWN",
                    format!("save contains unregistered system {id}"),
                )
            })?;
            while payload.version < serializer.version {
                let migration = self
                    .migrations
                    .migrations
                    .get(&(id.clone(), payload.version))
                    .ok_or_else(|| {
                        EngineError::validation(
                            "SAVE_MIGRATION_MISSING",
                            format!(
                                "system {id} has no migration from version {}",
                                payload.version
                            ),
                        )
                    })?;
                payload.payload = migration(payload.payload)?;
                payload.version = payload.version.checked_add(1).ok_or_else(|| {
                    EngineError::validation(
                        "SAVE_VERSION_OVERFLOW",
                        "system save version overflowed",
                    )
                })?;
            }
            if payload.version != serializer.version {
                return Err(EngineError::validation(
                    "SAVE_SYSTEM_VERSION_UNSUPPORTED",
                    format!(
                        "system {id} save version {} is newer than supported version {}",
                        payload.version, serializer.version
                    ),
                ));
            }
            restored_system_state.insert(id, (serializer.restore)(&payload.payload)?);
        }
        for id in self.serializers.serializers.keys() {
            if !restored_system_state.contains_key(id) {
                return Err(EngineError::validation(
                    "SAVE_SYSTEM_STATE_MISSING",
                    format!("save does not contain registered system {id}"),
                ));
            }
        }

        let restored_content = ContentRegistry::restore(snapshot.content.clone());
        restored_content.validate_all(&self.content_types, self.strict_validation)?;
        let restored_entities = EntityRegistry::restore(snapshot.entities.clone());
        restored_entities.validate_components(&self.components)?;
        let restored_quest_log = snapshot.quest_log.clone();
        restored_quest_log.validate_graph()?;
        for faction in snapshot.factions.factions() {
            faction.validate()?;
        }

        if self.booted {
            for command in &snapshot.pending_commands {
                if self.commands.get(command.command_type()).is_none() {
                    return Err(EngineError::validation(
                        "SAVE_COMMAND_UNKNOWN",
                        format!(
                            "snapshot queues unregistered command {}",
                            command.command_type()
                        ),
                    ));
                }
            }
            for entry in &snapshot.scheduled_work {
                if let ScheduledWork::Command(command) = &entry.work
                    && self.commands.get(command.command_type()).is_none()
                {
                    return Err(EngineError::validation(
                        "SAVE_COMMAND_UNKNOWN",
                        format!(
                            "snapshot schedules unregistered command {}",
                            command.command_type()
                        ),
                    ));
                }
            }
        }

        let mut event_ids = BTreeSet::new();
        let mut maximum_event_id = None;
        for event in &snapshot.event_history {
            if !event_ids.insert(event.id()) {
                return Err(EngineError::validation(
                    "SAVE_EVENT_ID_DUPLICATE",
                    format!("snapshot event history repeats event {}", event.id()),
                ));
            }
            if let Some(value) = event
                .id()
                .strip_prefix("event:")
                .and_then(|value| value.parse::<u64>().ok())
            {
                maximum_event_id =
                    Some(maximum_event_id.map_or(value, |maximum: u64| maximum.max(value)));
            }
        }
        let mut pending_event_ids = BTreeSet::new();
        for event in &snapshot.events {
            if !pending_event_ids.insert(event.id()) {
                return Err(EngineError::validation(
                    "SAVE_EVENT_ID_DUPLICATE",
                    format!("snapshot pending events repeat event {}", event.id()),
                ));
            }
            if let Some(value) = event
                .id()
                .strip_prefix("event:")
                .and_then(|value| value.parse::<u64>().ok())
            {
                maximum_event_id =
                    Some(maximum_event_id.map_or(value, |maximum: u64| maximum.max(value)));
            }
        }
        let mut maximum_sequence = 0;
        let mut restored_scheduled_work = BTreeMap::new();
        for entry in &snapshot.scheduled_work {
            if entry.due_tick <= snapshot.tick
                || entry.sequence == 0
                || entry.sequence > snapshot.next_scheduled_sequence
            {
                return Err(EngineError::validation(
                    "SAVE_SCHEDULE_INVALID",
                    "snapshot contains scheduled work with an invalid due tick or sequence",
                ));
            }
            maximum_sequence = maximum_sequence.max(entry.sequence);
            if restored_scheduled_work
                .insert((entry.due_tick, entry.sequence), entry.work.clone())
                .is_some()
            {
                return Err(EngineError::validation(
                    "SAVE_SCHEDULE_DUPLICATE",
                    "snapshot repeats a scheduled work sequence",
                ));
            }
            if let ScheduledWork::Event(event) = &entry.work {
                if event_ids.contains(event.id())
                    || pending_event_ids.contains(event.id())
                    || !event_ids.insert(event.id())
                {
                    return Err(EngineError::validation(
                        "SAVE_EVENT_ID_DUPLICATE",
                        format!(
                            "scheduled event {} duplicates an existing event",
                            event.id()
                        ),
                    ));
                }
                if let Some(value) = event
                    .id()
                    .strip_prefix("event:")
                    .and_then(|value| value.parse::<u64>().ok())
                {
                    maximum_event_id =
                        Some(maximum_event_id.map_or(value, |maximum: u64| maximum.max(value)));
                }
            }
        }
        if maximum_sequence > snapshot.next_scheduled_sequence
            || maximum_event_id.is_some_and(|maximum| snapshot.next_event_id <= maximum)
        {
            return Err(EngineError::validation(
                "SAVE_COUNTER_INVALID",
                "snapshot event or scheduled-work counters would reuse an existing ID",
            ));
        }

        self.tick = snapshot.tick;
        self.tick_accumulator_ms = snapshot.tick_accumulator_ms;
        self.pending_commands = snapshot.pending_commands;
        self.scheduled_work = restored_scheduled_work;
        self.next_scheduled_sequence = snapshot.next_scheduled_sequence;
        self.paused = snapshot.paused;
        self.next_event_id = snapshot.next_event_id;
        self.rng = DeterministicRng::from_state(snapshot.rng_state)?;
        self.world = snapshot.world;
        self.world_state = snapshot.world_state;
        self.content = restored_content;
        if self.booted {
            self.content.freeze();
        }
        self.entities = restored_entities;
        self.events = snapshot.events;
        self.patches = snapshot.patches;
        self.pending_input_requests = snapshot.pending_input_requests;
        self.trace = snapshot.trace;
        self.system_state = restored_system_state;
        self.progression = snapshot.progression;
        self.quest_log = restored_quest_log;
        self.factions = snapshot.factions;
        self.quest_inventory = snapshot.quest_inventory;
        self.event_history = snapshot.event_history;
        self.command_traces = snapshot.command_traces;
        Ok(())
    }

    pub fn rng_mut(&mut self) -> &mut DeterministicRng {
        &mut self.rng
    }

    pub fn subscribe_event(
        &mut self,
        event_type: impl Into<String>,
        listener: impl Fn(&OpenRpgEvent) + Send + Sync + 'static,
    ) -> Result<EventSubscriptionId, EngineError> {
        self.event_bus.subscribe(event_type, listener)
    }

    pub fn event_listener_failure_count(&self) -> u64 {
        self.event_bus.listener_failure_count()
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

    pub fn serializers_mut(&mut self) -> SystemSerializerRegistryMut<'_> {
        SystemSerializerRegistryMut {
            registry: &mut self.serializers,
        }
    }

    pub fn migrations_mut(&mut self) -> SaveMigrationRegistryMut<'_> {
        SaveMigrationRegistryMut {
            registry: &mut self.migrations,
        }
    }

    pub fn debug_traces_mut(&mut self) -> DebugTraceRegistryMut<'_> {
        DebugTraceRegistryMut {
            registry: &mut self.debug_traces,
        }
    }

    pub fn set_system_value(&mut self, system_id: &str, value: Value) -> Result<(), EngineError> {
        if !self.serializers.serializers.contains_key(system_id) {
            return Err(EngineError::validation(
                "SYSTEM_SERIALIZER_UNKNOWN",
                format!("system {system_id} has no registered serializer"),
            ));
        }
        self.system_state.insert(system_id.to_owned(), value);
        Ok(())
    }

    pub fn system_value(&self, system_id: &str) -> Option<&Value> {
        self.system_state.get(system_id)
    }

    pub fn system_state(&self) -> &BTreeMap<String, Value> {
        &self.system_state
    }

    pub fn progression(&self) -> &Progression {
        &self.progression
    }
    pub fn quest_log(&self) -> &QuestLog {
        &self.quest_log
    }
    pub fn factions(&self) -> &FactionState {
        &self.factions
    }
    pub fn quest_inventory(&self) -> &Inventory {
        &self.quest_inventory
    }

    pub fn event_history(&self) -> &[OpenRpgEvent] {
        &self.event_history
    }

    pub fn event_log(&self) -> EventLog {
        EventLog::from_events(self.event_history.clone())
    }

    pub fn command_traces(&self) -> &[CommandExecutionTrace] {
        &self.command_traces
    }

    pub fn debug_trace(&self) -> Result<Vec<String>, EngineError> {
        let mut trace = Vec::new();
        for (id, provider) in &self.debug_traces.providers {
            let state = self.system_state.get(id).unwrap_or(&Value::Null);
            trace.extend(provider(state)?);
        }
        Ok(trace)
    }
}

pub type OpenRPGCore = OpenRpgCore;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StateSnapshot {
    schema_version: u32,
    #[serde(default = "default_rng_algorithm")]
    rng_algorithm: String,
    #[serde(default = "default_rng_algorithm_version")]
    rng_algorithm_version: u32,
    #[serde(default)]
    module_versions: BTreeMap<String, String>,
    #[serde(default)]
    system_state: BTreeMap<String, SystemStatePayload>,
    #[serde(default)]
    progression: Progression,
    #[serde(default)]
    quest_log: QuestLog,
    #[serde(default)]
    factions: FactionState,
    #[serde(default)]
    quest_inventory: Inventory,
    #[serde(default)]
    event_history: Vec<OpenRpgEvent>,
    #[serde(default)]
    command_traces: Vec<CommandExecutionTrace>,
    tick: u64,
    #[serde(default)]
    tick_accumulator_ms: u64,
    #[serde(default)]
    pending_commands: VecDeque<Command>,
    #[serde(default)]
    scheduled_work: Vec<ScheduledWorkSnapshot>,
    #[serde(default)]
    next_scheduled_sequence: u64,
    #[serde(default)]
    paused: bool,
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

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct SystemStatePayload {
    version: u32,
    payload: Value,
}

impl StateSnapshot {
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn rng_algorithm(&self) -> &str {
        &self.rng_algorithm
    }

    pub fn rng_algorithm_version(&self) -> u32 {
        self.rng_algorithm_version
    }

    pub fn module_versions(&self) -> &BTreeMap<String, String> {
        &self.module_versions
    }

    pub fn system_state_count(&self) -> usize {
        self.system_state.len()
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

fn default_rng_algorithm() -> String {
    RNG_ALGORITHM_ID.to_owned()
}

fn default_rng_algorithm_version() -> u32 {
    RNG_ALGORITHM_VERSION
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

fn validate_module_dependency(
    module: &ModuleDescriptor,
    dependency: &ModuleDescriptor,
) -> Result<(), EngineError> {
    let Some(requirement) = module.dependency_version_requirement(dependency.id()) else {
        return Ok(());
    };
    let requirement = semver::VersionReq::parse(requirement).map_err(|error| {
        EngineError::validation(
            "MODULE_DEPENDENCY_REQUIREMENT_INVALID",
            format!(
                "module {} has invalid version requirement for {}: {error}",
                module.id(),
                dependency.id()
            ),
        )
    })?;
    let version = semver::Version::parse(dependency.version()).map_err(|error| {
        EngineError::validation(
            "MODULE_VERSION_INVALID",
            format!(
                "dependency {} has invalid semantic version: {error}",
                dependency.id()
            ),
        )
    })?;
    if !requirement.matches(&version) {
        return Err(EngineError::validation(
            "MODULE_DEPENDENCY_VERSION_INCOMPATIBLE",
            format!(
                "module {} requires {} {}, registered version is {}",
                module.id(),
                dependency.id(),
                requirement,
                version
            ),
        ));
    }
    Ok(())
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
