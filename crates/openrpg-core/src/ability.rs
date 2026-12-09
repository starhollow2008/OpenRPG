use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{effects::Effect, engine::EngineError, entity::EntityId, stats::ResourcePool};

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
        Ok(())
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
}
