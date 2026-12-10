use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    effects::Effect,
    engine::{EngineError, ModuleRegistrar},
    entity::EntityId,
    module::ModuleDescriptor,
    stats::ResourcePool,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum AbilityType {
    Attack,
    #[default]
    Skill,
    Spell,
    Reaction,
    Passive,
    Movement,
    Exploration,
    Dialogue,
    Crafting,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum TargetRelation {
    #[default]
    Any,
    SelfOnly,
    Ally,
    Enemy,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum TargetCount {
    #[default]
    Single,
    Multiple,
    SelfTarget,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AbilityTargeting {
    pub count: TargetCount,
    pub relation: TargetRelation,
    pub min_targets: usize,
    pub max_targets: Option<usize>,
}

impl Default for AbilityTargeting {
    fn default() -> Self {
        Self {
            count: TargetCount::Single,
            relation: TargetRelation::Any,
            min_targets: 1,
            max_targets: Some(1),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AbilityCost {
    pub resources: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AbilityDefinition {
    pub id: String,
    pub ability_type: AbilityType,
    pub cost: AbilityCost,
    pub cooldown_turns: u32,
    pub charges: Option<u32>,
    pub targeting: AbilityTargeting,
    pub effects: Vec<Effect>,
    pub tags: Vec<String>,
    #[serde(default)]
    pub conditions: Vec<AbilityCondition>,
    #[serde(default)]
    pub scaling: Vec<AbilityScalingRule>,
    #[serde(default)]
    pub interrupts: Vec<AbilityInterruptRule>,
}

/// Optional ability package that validates ability content and exposes read-only lookup.
pub struct AbilityModule;

impl AbilityModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-abilities", "0.1.0").on_register(register_ability_module)
    }
}

pub fn register_ability_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar.content_types_mut().register("ability", |entry| {
        let definition: AbilityDefinition =
            serde_json::from_value(entry.data().clone()).map_err(|error| {
                EngineError::validation("ABILITY_CONTENT_INVALID", error.to_string())
            })?;
        if definition.id != entry.id() {
            return Err(EngineError::validation(
                "ABILITY_CONTENT_ID_MISMATCH",
                format!(
                    "ability content ID {} does not match definition ID {}",
                    entry.id(),
                    definition.id
                ),
            ));
        }
        definition.validate()
    })?;
    registrar
        .queries_mut()
        .register("ability:get", |context, input| {
            let ability_id = input
                .get("ability_id")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    EngineError::validation(
                        "ABILITY_QUERY_ARGUMENT_INVALID",
                        "ability:get requires a non-empty ability_id",
                    )
                })?;
            Ok(context
                .content_entry(ability_id)
                .filter(|entry| entry.kind() == "ability")
                .map(|entry| entry.data().clone())
                .unwrap_or(Value::Null))
        })?;
    registrar
        .queries_mut()
        .register("ability:validate", |_context, input| {
            let definition: AbilityDefinition = serde_json::from_value(
                input
                    .get("definition")
                    .cloned()
                    .unwrap_or_else(|| input.clone()),
            )
            .map_err(|error| {
                EngineError::validation("ABILITY_CONTENT_INVALID", error.to_string())
            })?;
            definition.validate()?;
            Ok(serde_json::json!({"valid":true,"ability_id":definition.id}))
        })?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AbilityCondition {
    RequiresAbilityTag(String),
    ForbidsAbilityTag(String),
    RequiresActorTag(String),
    ForbidsActorTag(String),
    RequiresStatus(String),
    ForbidsStatus(String),
    ResourceAtLeast { resource: String, amount: f64 },
    HealthRatioAtLeast(f64),
    HealthRatioAtMost(f64),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AbilityScalingRule {
    pub key: String,
    pub coefficient: f64,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum AbilityInterruptTrigger {
    ActorDamaged,
    ActorStunned,
    ActorMoved,
    ConcentrationBroken,
    Explicit,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AbilityInterruptRule {
    pub triggers: BTreeSet<AbilityInterruptTrigger>,
    pub required_interrupter_tags: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AbilityAvailabilityContext {
    pub actor_tags: BTreeSet<String>,
    pub statuses: BTreeSet<String>,
    pub resources: BTreeMap<String, f64>,
    pub health_ratio: Option<f64>,
    pub scaling_values: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AbilityAvailability {
    pub available: bool,
    pub failed_conditions: Vec<usize>,
    pub cooldown_remaining: u32,
    pub charges_exhausted: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AbilityInterruptOutcome {
    pub interrupted: bool,
    pub matched_rule_indices: Vec<usize>,
}

impl AbilityDefinition {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ability_type: AbilityType::Skill,
            cost: AbilityCost::default(),
            cooldown_turns: 0,
            charges: None,
            targeting: AbilityTargeting::default(),
            effects: Vec::new(),
            tags: Vec::new(),
            conditions: Vec::new(),
            scaling: Vec::new(),
            interrupts: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.id.trim().is_empty()
            || self.targeting.min_targets > self.targeting.max_targets.unwrap_or(usize::MAX)
        {
            return Err(EngineError::validation(
                "ABILITY_DEFINITION_INVALID",
                "ability id and target range must be valid",
            ));
        }
        if self.charges == Some(0) {
            return Err(EngineError::validation(
                "ABILITY_CHARGES_INVALID",
                "ability charges must be positive when configured",
            ));
        }
        for (resource, amount) in &self.cost.resources {
            if resource.trim().is_empty() || !amount.is_finite() || *amount < 0.0 {
                return Err(EngineError::validation(
                    "ABILITY_COST_INVALID",
                    "ability resource costs must have a resource id and finite non-negative amount",
                ));
            }
        }
        for condition in &self.conditions {
            match condition {
                AbilityCondition::ResourceAtLeast { resource, amount }
                    if resource.trim().is_empty() || !amount.is_finite() || *amount < 0.0 =>
                {
                    return Err(EngineError::validation(
                        "ABILITY_CONDITION_INVALID",
                        "resource conditions require a resource id and finite non-negative amount",
                    ));
                }
                AbilityCondition::HealthRatioAtLeast(value)
                | AbilityCondition::HealthRatioAtMost(value)
                    if !value.is_finite() || !(0.0..=1.0).contains(value) =>
                {
                    return Err(EngineError::validation(
                        "ABILITY_CONDITION_INVALID",
                        "health ratio conditions must be between zero and one",
                    ));
                }
                _ => {}
            }
        }
        for rule in &self.scaling {
            if rule.key.trim().is_empty()
                || !rule.coefficient.is_finite()
                || rule.minimum.is_some_and(|value| !value.is_finite())
                || rule.maximum.is_some_and(|value| !value.is_finite())
                || matches!((rule.minimum, rule.maximum), (Some(min), Some(max)) if min > max)
            {
                return Err(EngineError::validation(
                    "ABILITY_SCALING_INVALID",
                    "scaling rules require a key, finite coefficient and ordered finite bounds",
                ));
            }
        }
        Ok(())
    }

    pub fn evaluate_availability(
        &self,
        context: &AbilityAvailabilityContext,
    ) -> Result<AbilityAvailability, EngineError> {
        self.validate()?;
        let mut failed_conditions = Vec::new();
        for (index, condition) in self.conditions.iter().enumerate() {
            let passed = match condition {
                AbilityCondition::RequiresAbilityTag(tag) => {
                    self.tags.iter().any(|value| value == tag)
                }
                AbilityCondition::ForbidsAbilityTag(tag) => {
                    !self.tags.iter().any(|value| value == tag)
                }
                AbilityCondition::RequiresActorTag(tag) => context.actor_tags.contains(tag),
                AbilityCondition::ForbidsActorTag(tag) => !context.actor_tags.contains(tag),
                AbilityCondition::RequiresStatus(status) => context.statuses.contains(status),
                AbilityCondition::ForbidsStatus(status) => !context.statuses.contains(status),
                AbilityCondition::ResourceAtLeast { resource, amount } => context
                    .resources
                    .get(resource)
                    .is_some_and(|value| value.is_finite() && value >= amount),
                AbilityCondition::HealthRatioAtLeast(value) => context
                    .health_ratio
                    .is_some_and(|current| current.is_finite() && current >= *value),
                AbilityCondition::HealthRatioAtMost(value) => context
                    .health_ratio
                    .is_some_and(|current| current.is_finite() && current <= *value),
            };
            if !passed {
                failed_conditions.push(index);
            }
        }
        Ok(AbilityAvailability {
            available: failed_conditions.is_empty(),
            failed_conditions,
            cooldown_remaining: 0,
            charges_exhausted: false,
        })
    }

    pub fn evaluate_runtime_availability(
        &self,
        runtime: &AbilityRuntimeState,
        context: &AbilityAvailabilityContext,
    ) -> Result<AbilityAvailability, EngineError> {
        let mut availability = self.evaluate_availability(context)?;
        availability.cooldown_remaining = runtime.cooldown_remaining;
        availability.charges_exhausted = runtime.charges_remaining == Some(0);
        availability.available &=
            availability.cooldown_remaining == 0 && !availability.charges_exhausted;
        Ok(availability)
    }

    pub fn resolve_scaling(
        &self,
        context: &AbilityAvailabilityContext,
    ) -> Result<BTreeMap<String, f64>, EngineError> {
        self.validate()?;
        let mut values = BTreeMap::new();
        for rule in &self.scaling {
            let source = context.scaling_values.get(&rule.key).ok_or_else(|| {
                EngineError::validation(
                    "ABILITY_SCALING_SOURCE_MISSING",
                    format!("scaling source {} is unavailable", rule.key),
                )
            })?;
            if !source.is_finite() {
                return Err(EngineError::validation(
                    "ABILITY_SCALING_SOURCE_INVALID",
                    format!("scaling source {} must be finite", rule.key),
                ));
            }
            let mut scaled = source * rule.coefficient;
            if let Some(minimum) = rule.minimum {
                scaled = scaled.max(minimum);
            }
            if let Some(maximum) = rule.maximum {
                scaled = scaled.min(maximum);
            }
            values.insert(rule.key.clone(), scaled);
        }
        Ok(values)
    }

    pub fn evaluate_interrupt(
        &self,
        trigger: AbilityInterruptTrigger,
        interrupter_tags: &BTreeSet<String>,
    ) -> AbilityInterruptOutcome {
        let matched_rule_indices = self
            .interrupts
            .iter()
            .enumerate()
            .filter_map(|(index, rule)| {
                (rule.triggers.contains(&trigger)
                    && rule.required_interrupter_tags.is_subset(interrupter_tags))
                .then_some(index)
            })
            .collect::<Vec<_>>();
        AbilityInterruptOutcome {
            interrupted: !matched_rule_indices.is_empty(),
            matched_rule_indices,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AbilityTarget {
    pub id: EntityId,
    pub team: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AbilityRuntimeState {
    pub cooldown_remaining: u32,
    pub charges_remaining: Option<u32>,
}

impl AbilityRuntimeState {
    pub fn from_definition(definition: &AbilityDefinition) -> Self {
        Self {
            cooldown_remaining: 0,
            charges_remaining: definition.charges,
        }
    }

    pub fn tick_cooldown(&mut self) {
        self.cooldown_remaining = self.cooldown_remaining.saturating_sub(1);
    }

    pub fn is_available(&self) -> bool {
        self.cooldown_remaining == 0 && self.charges_remaining != Some(0)
    }
}

pub fn validate_targets(
    definition: &AbilityDefinition,
    actor: &AbilityTarget,
    targets: &[AbilityTarget],
) -> Result<(), EngineError> {
    definition.validate()?;
    let count = targets.len();
    let count_valid = match definition.targeting.count {
        TargetCount::Single => count == 1,
        TargetCount::Multiple => count >= 1,
        TargetCount::SelfTarget => count == 1 && targets[0].id == actor.id,
        TargetCount::None => count == 0,
    };
    if !count_valid
        || (definition.targeting.count != TargetCount::None
            && (count < definition.targeting.min_targets
                || count > definition.targeting.max_targets.unwrap_or(usize::MAX)))
    {
        return Err(EngineError::validation(
            "ABILITY_TARGET_COUNT_INVALID",
            format!(
                "ability {} requires between {} and {} targets",
                definition.id,
                definition.targeting.min_targets,
                definition
                    .targeting
                    .max_targets
                    .map_or("unlimited".into(), |n| n.to_string())
            ),
        ));
    }
    let unique_targets = targets
        .iter()
        .map(|target| &target.id)
        .collect::<BTreeSet<_>>();
    if unique_targets.len() != targets.len() {
        return Err(EngineError::validation(
            "ABILITY_TARGET_DUPLICATE",
            "an ability target may only be selected once",
        ));
    }
    if definition.targeting.count == TargetCount::SelfTarget
        && (count != 1 || targets[0].id != actor.id)
    {
        return Err(EngineError::validation(
            "ABILITY_TARGET_INVALID",
            "ability requires the actor as its only target",
        ));
    }
    if definition.targeting.count == TargetCount::None && count != 0 {
        return Err(EngineError::validation(
            "ABILITY_TARGET_INVALID",
            "ability does not accept targets",
        ));
    }
    for target in targets {
        let same_team = actor.team == target.team;
        let valid = match definition.targeting.relation {
            TargetRelation::Any => true,
            TargetRelation::SelfOnly => target.id == actor.id,
            TargetRelation::Ally => same_team,
            TargetRelation::Enemy => !same_team && target.id != actor.id,
        };
        if !valid {
            return Err(EngineError::validation(
                "ABILITY_TARGET_RELATION_INVALID",
                format!(
                    "target {} does not satisfy ability {} targeting rules",
                    target.id, definition.id
                ),
            ));
        }
    }
    Ok(())
}

pub fn use_ability(
    definition: &AbilityDefinition,
    actor: &AbilityTarget,
    targets: &[AbilityTarget],
    resources: &mut ResourcePool,
    runtime: &mut AbilityRuntimeState,
) -> Result<(), EngineError> {
    validate_targets(definition, actor, targets)?;
    if runtime.cooldown_remaining > 0 {
        return Err(EngineError::validation(
            "ABILITY_ON_COOLDOWN",
            format!(
                "ability {} has {} turns remaining",
                definition.id, runtime.cooldown_remaining
            ),
        ));
    }
    if runtime.charges_remaining == Some(0) {
        return Err(EngineError::validation(
            "ABILITY_NO_CHARGES",
            format!("ability {} has no charges remaining", definition.id),
        ));
    }
    for (resource, amount) in &definition.cost.resources {
        let current = resources.current(resource).ok_or_else(|| {
            EngineError::validation(
                "RESOURCE_UNKNOWN",
                format!("resource {resource} is not defined"),
            )
        })?;
        if current < *amount {
            return Err(EngineError::validation(
                "RESOURCE_INSUFFICIENT",
                format!("ability {} requires {amount} {resource}", definition.id),
            ));
        }
    }
    for (resource, amount) in &definition.cost.resources {
        resources.spend(resource, *amount)?;
    }
    runtime.cooldown_remaining = definition.cooldown_turns;
    if let Some(charges) = &mut runtime.charges_remaining {
        *charges = charges.saturating_sub(1);
    }
    Ok(())
}

pub fn use_ability_with_context(
    definition: &AbilityDefinition,
    actor: &AbilityTarget,
    targets: &[AbilityTarget],
    resources: &mut ResourcePool,
    runtime: &mut AbilityRuntimeState,
    context: &AbilityAvailabilityContext,
) -> Result<(), EngineError> {
    let availability = definition.evaluate_runtime_availability(runtime, context)?;
    if !availability.available {
        return Err(EngineError::validation(
            "ABILITY_UNAVAILABLE",
            format!(
                "ability {} is unavailable (failed conditions {:?}, cooldown {}, charges exhausted {})",
                definition.id,
                availability.failed_conditions,
                availability.cooldown_remaining,
                availability.charges_exhausted,
            ),
        ));
    }
    use_ability(definition, actor, targets, resources, runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_validates_targets_cost_cooldown_and_charges() {
        let actor = AbilityTarget {
            id: EntityId::new("mage"),
            team: "blue".into(),
        };
        let enemy = AbilityTarget {
            id: EntityId::new("wolf"),
            team: "red".into(),
        };
        let mut ability = AbilityDefinition::new("firebolt");
        ability.targeting.relation = TargetRelation::Enemy;
        ability.cost.resources.insert("mana".into(), 4.0);
        ability.cooldown_turns = 2;
        ability.charges = Some(2);
        let mut resources = ResourcePool::new();
        resources.define("mana", 10.0, 10.0);
        let mut runtime = AbilityRuntimeState::from_definition(&ability);
        use_ability(
            &ability,
            &actor,
            std::slice::from_ref(&enemy),
            &mut resources,
            &mut runtime,
        )
        .unwrap();
        assert_eq!(resources.current("mana"), Some(6.0));
        assert_eq!(runtime.cooldown_remaining, 2);
        assert_eq!(runtime.charges_remaining, Some(1));
        assert!(use_ability(&ability, &actor, &[enemy], &mut resources, &mut runtime).is_err());
        assert_eq!(resources.current("mana"), Some(6.0));
    }

    #[test]
    fn rejects_friendly_targets() {
        let actor = AbilityTarget {
            id: EntityId::new("a"),
            team: "blue".into(),
        };
        let ally = AbilityTarget {
            id: EntityId::new("b"),
            team: "blue".into(),
        };
        let mut ability = AbilityDefinition::new("strike");
        ability.targeting.relation = TargetRelation::Enemy;
        assert!(validate_targets(&ability, &actor, &[ally]).is_err());
    }

    #[test]
    fn availability_conditions_scaling_tags_and_interrupts_are_deterministic() {
        let mut ability = AbilityDefinition::new("channel");
        ability.tags.push("spell".into());
        ability.conditions = vec![
            AbilityCondition::RequiresAbilityTag("spell".into()),
            AbilityCondition::RequiresActorTag("focused".into()),
            AbilityCondition::ForbidsStatus("silenced".into()),
            AbilityCondition::ResourceAtLeast {
                resource: "mana".into(),
                amount: 4.0,
            },
            AbilityCondition::HealthRatioAtLeast(0.25),
        ];
        ability.scaling.push(AbilityScalingRule {
            key: "intelligence".into(),
            coefficient: 1.5,
            minimum: Some(0.0),
            maximum: Some(30.0),
        });
        let mut interrupt = AbilityInterruptRule::default();
        interrupt
            .triggers
            .insert(AbilityInterruptTrigger::ConcentrationBroken);
        interrupt
            .required_interrupter_tags
            .insert("counterspell".into());
        ability.interrupts.push(interrupt);

        let context = AbilityAvailabilityContext {
            actor_tags: BTreeSet::from(["focused".into()]),
            statuses: BTreeSet::new(),
            resources: BTreeMap::from([("mana".into(), 5.0)]),
            health_ratio: Some(0.75),
            scaling_values: BTreeMap::from([("intelligence".into(), 20.0)]),
        };
        assert!(ability.evaluate_availability(&context).unwrap().available);
        assert_eq!(
            ability.resolve_scaling(&context).unwrap()["intelligence"],
            30.0
        );
        let interrupter_tags = BTreeSet::from(["counterspell".into()]);
        let outcome = ability.evaluate_interrupt(
            AbilityInterruptTrigger::ConcentrationBroken,
            &interrupter_tags,
        );
        assert!(outcome.interrupted);
        assert_eq!(outcome.matched_rule_indices, vec![0]);
    }

    #[test]
    fn context_conditions_reject_before_costs_or_charges_are_spent() {
        let actor = AbilityTarget {
            id: EntityId::new("mage"),
            team: "blue".into(),
        };
        let enemy = AbilityTarget {
            id: EntityId::new("wolf"),
            team: "red".into(),
        };
        let mut ability = AbilityDefinition::new("firebolt");
        ability
            .conditions
            .push(AbilityCondition::RequiresActorTag("focused".into()));
        ability.cost.resources.insert("mana".into(), 3.0);
        ability.charges = Some(2);
        let mut resources = ResourcePool::new();
        resources.define("mana", 10.0, 10.0);
        let mut runtime = AbilityRuntimeState::from_definition(&ability);
        let result = use_ability_with_context(
            &ability,
            &actor,
            &[enemy],
            &mut resources,
            &mut runtime,
            &AbilityAvailabilityContext::default(),
        );
        assert!(result.is_err());
        assert_eq!(resources.current("mana"), Some(10.0));
        assert_eq!(runtime.charges_remaining, Some(2));
    }
}
