use serde::{Deserialize, Serialize};

use crate::{
    engine::EngineError,
    entity::EntityId,
    stats::ResourcePool,
    status::{StatusCollection, StatusEffectDefinition},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Effect {
    Damage { amount: f64, damage_type: String },
    Heal { amount: f64 },
    Resource { resource: String, amount: f64 },
    ApplyStatus { definition: StatusEffectDefinition },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub current: f64,
    pub maximum: f64,
}

impl Health {
    pub fn new(maximum: f64, current: f64) -> Result<Self, EngineError> {
        if !maximum.is_finite() || maximum < 0.0 || !current.is_finite() {
            return Err(EngineError::validation(
                "HEALTH_VALUE_INVALID",
                "health values must be finite and maximum must be non-negative",
            ));
        }
        Ok(Self {
            current: current.clamp(0.0, maximum),
            maximum,
        })
    }

    pub fn is_defeated(&self) -> bool {
        self.current <= 0.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EffectState {
    pub health: Option<Health>,
    pub resources: ResourcePool,
    pub statuses: StatusCollection,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EffectEventKind {
    Damage { amount: f64, damage_type: String },
    Heal { amount: f64 },
    Resource { resource: String, delta: f64 },
    StatusApplied { status_id: String },
    StatusRejected { status_id: String },
}

/// A request for a world-facing subsystem to perform an operation that is
/// intentionally outside the local combat/effect state owned by this module.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DeferredEffect {
    Summon {
        template_id: String,
        count: u32,
    },
    ForcedMovement {
        destination: String,
        distance: f64,
    },
    CreateItem {
        item_id: String,
        quantity: u32,
    },
    DestroyItem {
        item_id: String,
        quantity: u32,
    },
    QuestUpdate {
        quest_id: String,
        objective_id: String,
        progress: i64,
    },
    WorldFlag {
        flag: String,
        value: bool,
    },
    DialogueBranch {
        dialogue_id: String,
        branch_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DeferredEffectEventKind {
    SummonRequested {
        template_id: String,
        count: u32,
    },
    ForcedMovementRequested {
        destination: String,
        distance: f64,
    },
    ItemCreationRequested {
        item_id: String,
        quantity: u32,
    },
    ItemDestructionRequested {
        item_id: String,
        quantity: u32,
    },
    QuestUpdateRequested {
        quest_id: String,
        objective_id: String,
        progress: i64,
    },
    WorldFlagChangeRequested {
        flag: String,
        value: bool,
    },
    DialogueBranchRequested {
        dialogue_id: String,
        branch_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeferredEffectEvent {
    pub source: Option<EntityId>,
    pub target: EntityId,
    pub kind: DeferredEffectEventKind,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DeferredEffectResolution {
    pub events: Vec<DeferredEffectEvent>,
    pub trace: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectEvent {
    pub source: Option<EntityId>,
    pub target: EntityId,
    pub kind: EffectEventKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectResolution {
    pub events: Vec<EffectEvent>,
    pub trace: Vec<String>,
}

pub fn resolve_effects(
    source: Option<EntityId>,
    target: &EntityId,
    effects: &[Effect],
    state: &mut EffectState,
) -> Result<EffectResolution, EngineError> {
    resolve_effects_inner(source, target, effects, state, None)
}

pub fn resolve_effects_with_resistance_rolls(
    source: Option<EntityId>,
    target: &EntityId,
    effects: &[Effect],
    state: &mut EffectState,
    rolls: &mut dyn FnMut() -> Result<f64, EngineError>,
) -> Result<EffectResolution, EngineError> {
    resolve_effects_inner(source, target, effects, state, Some(rolls))
}

fn resolve_effects_inner(
    source: Option<EntityId>,
    target: &EntityId,
    effects: &[Effect],
    state: &mut EffectState,
    mut rolls: Option<&mut dyn FnMut() -> Result<f64, EngineError>>,
) -> Result<EffectResolution, EngineError> {
    validate_effects(effects, state)?;
    let mut resolution = EffectResolution {
        events: Vec::new(),
        trace: Vec::new(),
    };
    for effect in effects {
        match effect {
            Effect::Damage {
                amount,
                damage_type,
            } => {
                validate_amount(*amount)?;
                let health = state.health.as_mut().ok_or_else(|| {
                    EngineError::validation(
                        "HEALTH_MISSING",
                        format!("target {target} has no health pool"),
                    )
                })?;
                let applied = amount.max(0.0).min(health.current);
                health.current -= applied;
                resolution.events.push(EffectEvent {
                    source: source.clone(),
                    target: target.clone(),
                    kind: EffectEventKind::Damage {
                        amount: applied,
                        damage_type: damage_type.clone(),
                    },
                });
                resolution
                    .trace
                    .push(format!("damage:{damage_type}:{applied}"));
            }
            Effect::Heal { amount } => {
                validate_amount(*amount)?;
                let health = state.health.as_mut().ok_or_else(|| {
                    EngineError::validation(
                        "HEALTH_MISSING",
                        format!("target {target} has no health pool"),
                    )
                })?;
                let applied = amount.max(0.0).min(health.maximum - health.current);
                health.current += applied;
                resolution.events.push(EffectEvent {
                    source: source.clone(),
                    target: target.clone(),
                    kind: EffectEventKind::Heal { amount: applied },
                });
                resolution.trace.push(format!("heal:{applied}"));
            }
            Effect::Resource { resource, amount } => {
                validate_amount(*amount)?;
                if *amount >= 0.0 {
                    state.resources.restore(resource, *amount)?;
                } else {
                    state.resources.spend(resource, amount.abs())?;
                }
                resolution.events.push(EffectEvent {
                    source: source.clone(),
                    target: target.clone(),
                    kind: EffectEventKind::Resource {
                        resource: resource.clone(),
                        delta: *amount,
                    },
                });
                resolution
                    .trace
                    .push(format!("resource:{resource}:{amount}"));
            }
            Effect::ApplyStatus { definition } => {
                let applied = if let Some(rolls) = rolls.as_deref_mut() {
                    state.statuses.apply_with_resistance_roll(
                        definition,
                        source.clone(),
                        target.clone(),
                        rolls()?,
                    )?
                } else {
                    state
                        .statuses
                        .apply(definition, source.clone(), target.clone())?
                };
                let kind = if applied {
                    EffectEventKind::StatusApplied {
                        status_id: definition.id.clone(),
                    }
                } else {
                    EffectEventKind::StatusRejected {
                        status_id: definition.id.clone(),
                    }
                };
                resolution.events.push(EffectEvent {
                    source: source.clone(),
                    target: target.clone(),
                    kind,
                });
                resolution.trace.push(format!(
                    "status:{}:{}",
                    definition.id,
                    if applied { "applied" } else { "rejected" }
                ));
            }
        }
    }
    Ok(resolution)
}

pub fn validate_effects(effects: &[Effect], state: &EffectState) -> Result<(), EngineError> {
    let mut resource_values = std::collections::BTreeMap::<String, f64>::new();
    for effect in effects {
        match effect {
            Effect::Damage { amount, .. } | Effect::Heal { amount } => {
                if !amount.is_finite() || *amount < 0.0 {
                    return Err(EngineError::validation(
                        "EFFECT_AMOUNT_INVALID",
                        "damage and healing amounts must be finite and non-negative",
                    ));
                }
                if state.health.is_none() {
                    return Err(EngineError::validation(
                        "HEALTH_MISSING",
                        "effect target has no health pool",
                    ));
                }
            }
            Effect::Resource { resource, amount } => {
                validate_amount(*amount)?;
                let current = *resource_values
                    .entry(resource.clone())
                    .or_insert_with(|| state.resources.current(resource).unwrap_or(f64::NAN));
                let maximum = state.resources.max(resource).ok_or_else(|| {
                    EngineError::validation(
                        "RESOURCE_UNKNOWN",
                        format!("resource {resource} is not defined"),
                    )
                })?;
                if !current.is_finite() {
                    return Err(EngineError::validation(
                        "RESOURCE_UNKNOWN",
                        format!("resource {resource} is not defined"),
                    ));
                }
                let next = if *amount >= 0.0 {
                    (current + amount).min(maximum)
                } else {
                    current - amount.abs()
                };
                if next < 0.0 {
                    return Err(EngineError::validation(
                        "RESOURCE_INSUFFICIENT",
                        format!("resource {resource} has insufficient current value"),
                    ));
                }
                resource_values.insert(resource.clone(), next);
            }
            Effect::ApplyStatus { definition } => definition.validate()?,
        }
    }
    Ok(())
}

/// Converts deferred effect intents into deterministic, typed integration
/// events. Registered engine systems must execute these requests and report
/// their outcomes; this function deliberately does not mutate world state.
pub fn resolve_deferred_effects(
    source: Option<EntityId>,
    target: &EntityId,
    effects: &[DeferredEffect],
) -> Result<DeferredEffectResolution, EngineError> {
    let mut resolution = DeferredEffectResolution::default();
    for effect in effects {
        let (kind, trace) = match effect {
            DeferredEffect::Summon { template_id, count } => {
                if template_id.trim().is_empty() || *count == 0 {
                    return Err(invalid_deferred_effect(
                        "summon requires a template id and positive count",
                    ));
                }
                (
                    DeferredEffectEventKind::SummonRequested {
                        template_id: template_id.clone(),
                        count: *count,
                    },
                    format!("summon:{template_id}:{count}"),
                )
            }
            DeferredEffect::ForcedMovement {
                destination,
                distance,
            } => {
                if destination.trim().is_empty() || !distance.is_finite() || *distance < 0.0 {
                    return Err(invalid_deferred_effect(
                        "forced movement requires a destination and finite non-negative distance",
                    ));
                }
                (
                    DeferredEffectEventKind::ForcedMovementRequested {
                        destination: destination.clone(),
                        distance: *distance,
                    },
                    format!("forced_movement:{destination}:{distance}"),
                )
            }
            DeferredEffect::CreateItem { item_id, quantity } => {
                if item_id.trim().is_empty() || *quantity == 0 {
                    return Err(invalid_deferred_effect(
                        "item creation requires an item id and positive quantity",
                    ));
                }
                (
                    DeferredEffectEventKind::ItemCreationRequested {
                        item_id: item_id.clone(),
                        quantity: *quantity,
                    },
                    format!("item_create:{item_id}:{quantity}"),
                )
            }
            DeferredEffect::DestroyItem { item_id, quantity } => {
                if item_id.trim().is_empty() || *quantity == 0 {
                    return Err(invalid_deferred_effect(
                        "item destruction requires an item id and positive quantity",
                    ));
                }
                (
                    DeferredEffectEventKind::ItemDestructionRequested {
                        item_id: item_id.clone(),
                        quantity: *quantity,
                    },
                    format!("item_destroy:{item_id}:{quantity}"),
                )
            }
            DeferredEffect::QuestUpdate {
                quest_id,
                objective_id,
                progress,
            } => {
                if quest_id.trim().is_empty() || objective_id.trim().is_empty() {
                    return Err(invalid_deferred_effect(
                        "quest updates require quest and objective ids",
                    ));
                }
                (
                    DeferredEffectEventKind::QuestUpdateRequested {
                        quest_id: quest_id.clone(),
                        objective_id: objective_id.clone(),
                        progress: *progress,
                    },
                    format!("quest_update:{quest_id}:{objective_id}:{progress}"),
                )
            }
            DeferredEffect::WorldFlag { flag, value } => {
                if flag.trim().is_empty() {
                    return Err(invalid_deferred_effect(
                        "world flag changes require a flag id",
                    ));
                }
                (
                    DeferredEffectEventKind::WorldFlagChangeRequested {
                        flag: flag.clone(),
                        value: *value,
                    },
                    format!("world_flag:{flag}:{value}"),
                )
            }
            DeferredEffect::DialogueBranch {
                dialogue_id,
                branch_id,
            } => {
                if dialogue_id.trim().is_empty() || branch_id.trim().is_empty() {
                    return Err(invalid_deferred_effect(
                        "dialogue branch changes require dialogue and branch ids",
                    ));
                }
                (
                    DeferredEffectEventKind::DialogueBranchRequested {
                        dialogue_id: dialogue_id.clone(),
                        branch_id: branch_id.clone(),
                    },
                    format!("dialogue_branch:{dialogue_id}:{branch_id}"),
                )
            }
        };
        resolution.events.push(DeferredEffectEvent {
            source: source.clone(),
            target: target.clone(),
            kind,
        });
        resolution.trace.push(trace);
    }
    Ok(resolution)
}

fn invalid_deferred_effect(message: &str) -> EngineError {
    EngineError::validation("DEFERRED_EFFECT_INVALID", message)
}

fn validate_amount(amount: f64) -> Result<(), EngineError> {
    if amount.is_finite() {
        Ok(())
    } else {
        Err(EngineError::validation(
            "EFFECT_AMOUNT_INVALID",
            "effect amount must be finite",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_damage_healing_resources_and_statuses() {
        let target = EntityId::new("hero");
        let mut state = EffectState {
            health: Some(Health::new(100.0, 50.0).unwrap()),
            ..Default::default()
        };
        state.resources.define("mana", 20.0, 10.0);
        let status = StatusEffectDefinition::new("burn", Some(2));
        let effects = vec![
            Effect::Damage {
                amount: 12.0,
                damage_type: "fire".into(),
            },
            Effect::Heal { amount: 5.0 },
            Effect::Resource {
                resource: "mana".into(),
                amount: -3.0,
            },
            Effect::ApplyStatus { definition: status },
        ];
        let result =
            resolve_effects(Some(EntityId::new("mage")), &target, &effects, &mut state).unwrap();
        assert_eq!(state.health.unwrap().current, 43.0);
        assert_eq!(state.resources.current("mana"), Some(7.0));
        assert!(state.statuses.contains("burn"));
        assert_eq!(result.events.len(), 4);
    }

    #[test]
    fn rejects_non_finite_amounts_without_mutating_health() {
        let target = EntityId::new("hero");
        let mut state = EffectState {
            health: Some(Health::new(10.0, 10.0).unwrap()),
            ..Default::default()
        };
        assert!(
            resolve_effects(
                None,
                &target,
                &[Effect::Damage {
                    amount: f64::NAN,
                    damage_type: "x".into()
                }],
                &mut state
            )
            .is_err()
        );
        assert_eq!(state.health.unwrap().current, 10.0);
    }

    #[test]
    fn deferred_world_effects_produce_typed_events_without_claiming_execution() {
        let target = EntityId::new("hero");
        let result = resolve_deferred_effects(
            Some(EntityId::new("mage")),
            &target,
            &[
                DeferredEffect::Summon {
                    template_id: "wolf".into(),
                    count: 2,
                },
                DeferredEffect::ForcedMovement {
                    destination: "tile:4,8".into(),
                    distance: 5.0,
                },
                DeferredEffect::CreateItem {
                    item_id: "potion".into(),
                    quantity: 1,
                },
                DeferredEffect::DestroyItem {
                    item_id: "key".into(),
                    quantity: 1,
                },
                DeferredEffect::QuestUpdate {
                    quest_id: "q1".into(),
                    objective_id: "find".into(),
                    progress: 1,
                },
                DeferredEffect::WorldFlag {
                    flag: "gate_open".into(),
                    value: true,
                },
                DeferredEffect::DialogueBranch {
                    dialogue_id: "guard".into(),
                    branch_id: "persuaded".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(result.events.len(), 7);
        assert_eq!(result.trace.len(), 7);
        assert_eq!(result.events[0].target, target);
        assert!(matches!(
            result.events[0].kind,
            DeferredEffectEventKind::SummonRequested { count: 2, .. }
        ));
    }

    #[test]
    fn invalid_deferred_effects_are_rejected_before_events_are_returned() {
        assert!(
            resolve_deferred_effects(
                None,
                &EntityId::new("hero"),
                &[DeferredEffect::CreateItem {
                    item_id: "potion".into(),
                    quantity: 0
                }],
            )
            .is_err()
        );
    }
}
