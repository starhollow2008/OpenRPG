//! Core mechanics nucleus for OpenRPG.

pub mod ability;
pub mod combat;
pub mod command;
pub mod component;
pub mod config;
pub mod content;
pub mod dialogue;
pub mod dialogue_module;
pub mod economy;
pub mod effects;
pub mod effects_module;
pub mod encounters;
pub mod engine;
pub mod entity;
pub mod equipment;
pub mod event;
pub mod extensions;
pub mod factions;
pub mod interceptor;
pub mod inventory;
pub mod localization;
pub mod loot;
pub mod modding;
pub mod module;
pub mod namespaced_id;
pub mod patch;
pub mod progression;
pub mod query;
pub mod quest;
pub mod rng;
pub mod rules;
pub mod save;
pub mod stats;
pub mod status;
pub mod systems;
pub mod tooling;
pub mod validation;
pub mod world;

pub use ability::{
    AbilityAvailability, AbilityAvailabilityContext, AbilityCondition, AbilityCost,
    AbilityDefinition, AbilityInterruptOutcome, AbilityInterruptRule, AbilityInterruptTrigger,
    AbilityModule, AbilityRuntimeState, AbilityScalingRule, AbilityTarget, AbilityTargeting,
    AbilityType, TargetCount, TargetRelation, use_ability, use_ability_with_context,
    validate_targets,
};
pub use combat::{
    AtbScheduler, AtbSettings, CombatActionBoundary, CombatActionResult, CombatEvent,
    CombatEventKind, CombatFormat, CombatMode, CombatModeConfig, CombatModule, CombatPosition,
    CombatSession, CombatStatus, Combatant, PositioningResolver,
};
pub use command::{Command, CommandContext, CommandOutcome, CommandResult};
pub use component::{ComponentSchema, ComponentValueType};
pub use config::{
    BootstrapConfig, CombatSettings, ConfigFormat, ContentFormatName, EngineSettings,
};
pub use content::{ContentEntry, ContentFormat, ContentPack, ContentTypeRegistryMut};
pub use dialogue::{
    DialogueChoiceResult, DialogueCondition, DialogueConsequence, DialogueContext, DialogueGraph,
    DialogueNode, DialogueOption, DialogueSession, DialogueSkillCheckResult, resolve_skill_check,
};
pub use dialogue_module::DialogueModule;
pub use economy::{
    Balances, Currency, DefaultPriceResolver, PriceModifier, PriceQuoteContext, PriceResolver,
    RestockRule, VendorDefinition, VendorState, calculate_price, resolve_price,
};
pub use effects::{
    DeferredEffect, DeferredEffectEvent, DeferredEffectEventKind, DeferredEffectResolution, Effect,
    EffectEvent, EffectEventKind, EffectResolution, EffectState, Health, resolve_deferred_effects,
    resolve_effects, resolve_effects_with_resistance_rolls, validate_effects,
};
pub use effects_module::EffectsModule;
pub use encounters::{
    EncounterDefinition, EncounterScaling, EncounterState, EncounterStatus, EncounterType,
    SpawnGroup, SpawnedGroup, conditions_met,
};
pub use engine::{
    CommandExecutionTrace, DebugTraceRegistryMut, EngineConfig, EngineError, ModuleRegistrar,
    OpenRPGCore, OpenRpgCore, SaveMigrationRegistryMut, StateSnapshot, SystemSerializerRegistryMut,
    TickHandlerRegistryMut, TickResult,
};
pub use entity::{Entity, EntityId};
pub use equipment::{
    Equipment, EquipmentDefinition, EquipmentRequirements, EquipmentSetBonus, EquipmentSlotGroup,
    EquipmentStatModifier,
};
pub use event::{
    AccessibilityMetadata, AnnouncementPriority, EventBus, EventSubscriptionId, InputRequest,
    OpenRpgEvent,
};
pub use extensions::{
    HookRegistry, HookTrace, MiddlewareRegistry, ResolverRegistry, ResolverResult,
};
pub use factions::{
    FactionDefinition, FactionMembership, FactionModule, FactionRelation, FactionState,
    RelationshipState, ReputationThreshold,
};
pub use interceptor::InterceptorDecision;
pub use inventory::{
    BindingRule, Inventory, InventoryLimits, ItemContainer, ItemInstance, ItemStack, ItemTemplate,
};
pub use localization::LocalizationCatalog;
pub use loot::{
    DropCondition, LootContext, LootDrop, LootEntry, LootSimulation, LootTable, QuantityRange,
    Rarity,
};
pub use modding::{
    ModManifest, ModMetadata, resolve_mod_order, resolve_mod_packs, validate_mod_pack,
};
pub use module::ModuleDescriptor;
pub use namespaced_id::NamespacedId;
pub use patch::{PatchOp, StatePatch, apply_patch_sequence, escape_pointer_segment};
pub use progression::{
    Progression, ProgressionChange, ProgressionConfig, ProgressionGate, ProgressionModel,
    ProgressionModule, ProgressionSignal, SkillNode, SkillTree,
};
pub use query::{QueryContext, QueryRegistryMut};
pub use quest::{
    EventCondition, ObjectiveProgress, QuestDefinition, QuestLog, QuestModule, QuestObjective,
    QuestObjectiveType, QuestOutcomeResult, QuestReward, QuestState, QuestStatus,
};
pub use rng::DeterministicRng;
pub use rules::{FormulaRegistry, RuleEvaluation, RuleTraceEntry, RuleValue};
pub use save::{PartialSnapshot, SaveEnvelope, SaveMigrations};
pub use stats::{
    ResourcePool, ResourceValue, StatBlock, StatModifier, StatModifierKind, StatValue,
};
pub use status::{
    ActiveStatus, PeriodicEffect, StatusCollection, StatusEffectDefinition, StatusStackingRule,
    StatusTick, StatusTickTiming,
};
pub use systems::{EquipmentModule, InventoryModule, StatsModule};
pub use tooling::{
    BalanceReport, CommandLog, Diagnostic, DiagnosticSeverity, EventLog, LootBalanceReport,
    ReplayComparison, ReplayFrame, ReplayMismatch, ReplayRun, ReplayStep, ScenarioFixture,
    ScenarioResult, StateInspector, StateSummary, StructuredError, build_balance_report,
    build_loot_balance_report, run_command_log, run_scenario, validate_content,
};
pub use validation::{ValidationOptions, ValidationReport, validate_pack};
pub use world::{WorldAddress, WorldChange, WorldScope, WorldState, WorldValue};
