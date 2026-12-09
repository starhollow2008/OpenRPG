//! Core mechanics nucleus for OpenRPG.

pub mod ability;
pub mod combat;
pub mod command;
pub mod component;
pub mod config;
pub mod content;
pub mod dialogue;
pub mod economy;
pub mod effects;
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
pub mod quest;
pub mod rng;
pub mod rules;
pub mod save;
pub mod stats;
pub mod status;
pub mod tooling;
pub mod validation;
pub mod world;

pub use ability::{
    AbilityCost, AbilityDefinition, AbilityRuntimeState, AbilityTarget, AbilityTargeting,
    AbilityType, TargetCount, TargetRelation, use_ability, validate_targets,
};
pub use combat::{
    CombatActionResult, CombatEvent, CombatEventKind, CombatSession, CombatStatus, Combatant,
};
pub use command::{Command, CommandContext, CommandOutcome, CommandResult};
pub use component::{ComponentSchema, ComponentValueType};
pub use config::{BootstrapConfig, ConfigFormat};
pub use content::{ContentEntry, ContentFormat, ContentPack, ContentTypeRegistryMut};
pub use dialogue::{
    DialogueChoiceResult, DialogueCondition, DialogueConsequence, DialogueContext, DialogueGraph,
    DialogueNode, DialogueOption, DialogueSession,
};
pub use economy::{
    Balances, Currency, PriceModifier, RestockRule, VendorDefinition, VendorState, calculate_price,
};
pub use effects::{
    Effect, EffectEvent, EffectEventKind, EffectResolution, EffectState, Health, resolve_effects,
    validate_effects,
};
pub use encounters::{
    EncounterDefinition, EncounterScaling, EncounterState, EncounterStatus, EncounterType,
    SpawnGroup, SpawnedGroup, conditions_met,
};
pub use engine::{EngineConfig, EngineError, OpenRPGCore, OpenRpgCore, StateSnapshot, TickResult};
pub use entity::{Entity, EntityId};
pub use equipment::{
    Equipment, EquipmentDefinition, EquipmentRequirements, EquipmentSetBonus, EquipmentSlotGroup,
    EquipmentStatModifier,
};
pub use event::{EventBus, EventSubscriptionId, InputRequest, OpenRpgEvent};
pub use extensions::{
    HookRegistry, HookTrace, MiddlewareRegistry, ResolverRegistry, ResolverResult,
};
pub use factions::{FactionDefinition, FactionState, RelationshipState, ReputationThreshold};
pub use interceptor::InterceptorDecision;
pub use inventory::{
    BindingRule, Inventory, InventoryLimits, ItemContainer, ItemInstance, ItemStack, ItemTemplate,
};
pub use localization::LocalizationCatalog;
pub use loot::{
    DropCondition, LootContext, LootDrop, LootEntry, LootSimulation, LootTable, QuantityRange,
    Rarity,
};
pub use modding::{ModManifest, ModMetadata, resolve_mod_order, validate_mod_pack};
pub use module::ModuleDescriptor;
pub use namespaced_id::NamespacedId;
pub use patch::{PatchOp, StatePatch, escape_pointer_segment};
pub use progression::{Progression, ProgressionChange, ProgressionConfig, SkillNode, SkillTree};
pub use quest::{
    EventCondition, QuestDefinition, QuestLog, QuestObjective, QuestState, QuestStatus,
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
pub use tooling::{
    AccessibilityMetadata, AnnouncementPriority, Diagnostic, DiagnosticSeverity, EventLog,
    StateInspector, StateSummary, StructuredError, validate_content,
};
pub use validation::{ValidationOptions, ValidationReport, validate_pack};
pub use world::{WorldAddress, WorldChange, WorldScope, WorldState, WorldValue};
