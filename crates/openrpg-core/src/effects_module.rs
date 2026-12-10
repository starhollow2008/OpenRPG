use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{
    command::{CommandContext, CommandOutcome},
    effects::{
        Effect, EffectEvent, EffectState, Health, resolve_effects,
        resolve_effects_with_resistance_rolls,
    },
    engine::{EngineError, ModuleRegistrar},
    entity::EntityId,
    module::ModuleDescriptor,
    query::QueryContext,
    stats::ResourcePool,
    status::{PeriodicEffect, StatusCollection, StatusEffectDefinition, StatusTickTiming},
};

pub struct EffectsModule;

impl EffectsModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-effects", "0.1.0").on_register(register_effects_module)
    }
}

pub fn register_effects_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar.content_types_mut().register("status", |entry| {
        let definition: StatusEffectDefinition = serde_json::from_value(entry.data().clone())
            .map_err(|error| {
                EngineError::validation("STATUS_DEFINITION_INVALID", error.to_string())
            })?;
        if definition.id != entry.id() {
            return Err(EngineError::validation(
                "STATUS_DEFINITION_ID_MISMATCH",
                format!(
                    "status content ID {} does not match definition ID {}",
                    entry.id(),
                    definition.id
                ),
            ));
        }
        definition.validate()
    })?;

    registrar
        .commands_mut()
        .register("effects:apply", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let source = optional_entity_id(command.payload(), "source_id")?;
            let effects: Vec<Effect> = serde_json::from_value(
                command.payload().get("effects").cloned().ok_or_else(|| {
                    EngineError::validation(
                        "EFFECTS_REQUIRED",
                        "effects:apply requires an effects array",
                    )
                })?,
            )
            .map_err(|error| EngineError::validation("EFFECTS_INVALID", error.to_string()))?;
            let mut state = load_effect_state(context, &entity_id)?;
            let resolution = {
                let mut rolls = || context.next_random_unit_f64();
                resolve_effects_with_resistance_rolls(
                    source, &entity_id, &effects, &mut state, &mut rolls,
                )?
            };
            for trace in &resolution.trace {
                context.trace.push(format!("effect:{trace}"));
            }
            store_effect_state(context, &entity_id, state)?;
            emit_effect_events(context, resolution.events)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("status:apply", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let source = optional_entity_id(command.payload(), "source_id")?;
            let definition = if let Some(value) = command.payload().get("definition") {
                serde_json::from_value::<StatusEffectDefinition>(value.clone()).map_err(
                    |error| EngineError::validation("STATUS_DEFINITION_INVALID", error.to_string()),
                )?
            } else {
                status_definition(context, required_string(command.payload(), "status_id")?)?
            };
            definition.validate()?;
            let mut state = load_effect_state(context, &entity_id)?;
            let roll = context.next_random_unit_f64()?;
            let applied = state.statuses.apply_with_resistance_roll(
                &definition,
                source.clone(),
                entity_id.clone(),
                roll,
            )?;
            store_effect_state(context, &entity_id, state)?;
            context.emit(
                if applied {
                    "status.applied"
                } else {
                    "status.rejected"
                },
                json!({"entity_id":entity_id,"source_id":source,"status_id":definition.id}),
            )?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("status:dispel", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let status_id = required_string(command.payload(), "status_id")?;
            let mut state = load_effect_state(context, &entity_id)?;
            let outcome = state
                .statuses
                .dispel(status_id, context.next_random_unit_f64()?)?;
            store_effect_state(context, &entity_id, state)?;
            context.emit(
                "status.dispel_result",
                serde_json::to_value(outcome).map_err(|error| {
                    EngineError::internal("STATUS_EVENT_SERIALIZE_FAILED", error.to_string())
                })?,
            )?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("status:dispel_tag", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let tag = required_string(command.payload(), "tag")?;
            let mut state = load_effect_state(context, &entity_id)?;
            let outcome = state
                .statuses
                .dispel_by_tag(tag, context.next_random_unit_f64()?)?;
            store_effect_state(context, &entity_id, state)?;
            context.emit(
                "status.dispel_tag_result",
                serde_json::to_value(outcome).map_err(|error| {
                    EngineError::internal("STATUS_EVENT_SERIALIZE_FAILED", error.to_string())
                })?,
            )?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("status:set_immunity", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let status_id = required_string(command.payload(), "status_id")?;
            let immune = command
                .payload()
                .get("immune")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    EngineError::validation("STATUS_IMMUNITY_INVALID", "immune must be a boolean")
                })?;
            let mut state = load_effect_state(context, &entity_id)?;
            state.statuses.set_immune(status_id, immune);
            store_effect_state(context, &entity_id, state)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("status:set_resistance", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let status_id = required_string(command.payload(), "status_id")?;
            let resistance = required_number(command.payload(), "resistance")?;
            let mut state = load_effect_state(context, &entity_id)?;
            state
                .statuses
                .set_status_resistance(status_id, resistance)?;
            store_effect_state(context, &entity_id, state)?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("status:set_tag_resistance", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let tag = required_string(command.payload(), "tag")?;
            let resistance = required_number(command.payload(), "resistance")?;
            let mut state = load_effect_state(context, &entity_id)?;
            state.statuses.set_tag_resistance(tag, resistance)?;
            store_effect_state(context, &entity_id, state)?;
            Ok(CommandOutcome)
        })?;

    registrar.commands_mut().register("status:tick", |context, command| {
        let entity_id = required_entity_id(command.payload(), "entity_id")?;
        let timing: StatusTickTiming = serde_json::from_value(command.payload().get("timing").cloned().ok_or_else(|| EngineError::validation("STATUS_TICK_TIMING_INVALID", "status:tick requires timing"))?)
            .map_err(|error| EngineError::validation("STATUS_TICK_TIMING_INVALID", error.to_string()))?;
        let definitions = status_definitions(context)?;
        let mut state = load_effect_state(context, &entity_id)?;
        let resolution = state.statuses.tick_with_events(timing, &definitions);
        for tick in resolution.ticks {
            if let Some(periodic) = tick.effect {
                let effect = match periodic {
                    PeriodicEffect::Damage { amount, damage_type } => Effect::Damage { amount: amount * tick.stacks as f64, damage_type },
                    PeriodicEffect::Heal { amount } => Effect::Heal { amount: amount * tick.stacks as f64 },
                    PeriodicEffect::Resource { resource, amount } => Effect::Resource { resource, amount: amount * tick.stacks as f64 },
                };
                let result = resolve_effects(tick.source.clone(), &entity_id, &[effect], &mut state)?;
                emit_effect_events(context, result.events)?;
            }
            context.emit("status.tick", json!({"entity_id":entity_id,"status_id":tick.status_id,"stacks":tick.stacks}))?;
        }
        for expired in resolution.expired {
            context.emit("status.expired", json!({"entity_id":entity_id,"status_id":expired.status_id,"source_id":expired.source}))?;
        }
        store_effect_state(context, &entity_id, state)?;
        Ok(CommandOutcome)
    })?;

    registrar
        .queries_mut()
        .register("effects:state", |context, input| {
            let entity_id = required_entity_id(input, "entity_id")?;
            serde_json::to_value(load_effect_state_query(context, &entity_id)?).map_err(|error| {
                EngineError::internal("EFFECT_STATE_SERIALIZE_FAILED", error.to_string())
            })
        })?;
    registrar.queries_mut().register("status:state", |context, input| {
        let entity_id = required_entity_id(input, "entity_id")?;
        Ok(context.entity_component(&entity_id, "core:status_effects").cloned().unwrap_or_else(|| json!({"active":{},"immunities":[],"status_resistance":{},"tag_resistance":{}})))
    })?;
    Ok(())
}

fn load_effect_state(
    context: &CommandContext<'_>,
    entity_id: &EntityId,
) -> Result<EffectState, EngineError> {
    let health = context
        .entity_component(entity_id, "core:health")
        .map(|value| serde_json::from_value::<Health>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::validation("HEALTH_COMPONENT_INVALID", error.to_string()))?;
    let resources = context
        .entity_component(entity_id, "core:resources")
        .map(|value| serde_json::from_value::<ResourcePool>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::validation("RESOURCE_POOL_INVALID", error.to_string()))?
        .unwrap_or_default();
    let statuses = context
        .entity_component(entity_id, "core:status_effects")
        .map(|value| serde_json::from_value::<StatusCollection>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::validation("STATUS_COMPONENT_INVALID", error.to_string()))?
        .unwrap_or_default();
    Ok(EffectState {
        health,
        resources,
        statuses,
    })
}

fn load_effect_state_query(
    context: &QueryContext<'_>,
    entity_id: &EntityId,
) -> Result<EffectState, EngineError> {
    let health = context
        .entity_component(entity_id, "core:health")
        .map(|value| serde_json::from_value::<Health>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::validation("HEALTH_COMPONENT_INVALID", error.to_string()))?;
    let resources = context
        .entity_component(entity_id, "core:resources")
        .map(|value| serde_json::from_value::<ResourcePool>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::validation("RESOURCE_POOL_INVALID", error.to_string()))?
        .unwrap_or_default();
    let statuses = context
        .entity_component(entity_id, "core:status_effects")
        .map(|value| serde_json::from_value::<StatusCollection>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::validation("STATUS_COMPONENT_INVALID", error.to_string()))?
        .unwrap_or_default();
    Ok(EffectState {
        health,
        resources,
        statuses,
    })
}

fn store_effect_state(
    context: &mut CommandContext<'_>,
    entity_id: &EntityId,
    state: EffectState,
) -> Result<(), EngineError> {
    let mut entities = context.entities_mut();
    if let Some(health) = state.health {
        entities.set_component(
            entity_id,
            "core:health",
            serde_json::to_value(health).map_err(|error| {
                EngineError::internal("HEALTH_COMPONENT_SERIALIZE_FAILED", error.to_string())
            })?,
        )?;
    } else {
        entities.remove_component(entity_id, "core:health")?;
    }
    entities.set_component(
        entity_id,
        "core:resources",
        serde_json::to_value(state.resources).map_err(|error| {
            EngineError::internal("RESOURCE_POOL_SERIALIZE_FAILED", error.to_string())
        })?,
    )?;
    entities.set_component(
        entity_id,
        "core:status_effects",
        serde_json::to_value(state.statuses).map_err(|error| {
            EngineError::internal("STATUS_COMPONENT_SERIALIZE_FAILED", error.to_string())
        })?,
    )?;
    context.emit("entity.effects_changed", json!({"entity_id":entity_id}))?;
    Ok(())
}

fn status_definition(
    context: &CommandContext<'_>,
    status_id: &str,
) -> Result<StatusEffectDefinition, EngineError> {
    let entry = context
        .content_entry(status_id)
        .filter(|entry| entry.kind() == "status")
        .ok_or_else(|| {
            EngineError::validation(
                "STATUS_DEFINITION_UNKNOWN",
                format!("status definition {status_id} does not exist"),
            )
        })?;
    let definition: StatusEffectDefinition = serde_json::from_value(entry.data().clone())
        .map_err(|error| EngineError::validation("STATUS_DEFINITION_INVALID", error.to_string()))?;
    definition.validate()?;
    Ok(definition)
}

fn status_definitions(
    context: &CommandContext<'_>,
) -> Result<BTreeMap<String, StatusEffectDefinition>, EngineError> {
    context
        .content_entries()
        .filter(|entry| entry.kind() == "status")
        .map(|entry| {
            let definition: StatusEffectDefinition = serde_json::from_value(entry.data().clone())
                .map_err(|error| {
                EngineError::validation("STATUS_DEFINITION_INVALID", error.to_string())
            })?;
            definition.validate()?;
            Ok((definition.id.clone(), definition))
        })
        .collect()
}

fn emit_effect_events(
    context: &mut CommandContext<'_>,
    events: Vec<EffectEvent>,
) -> Result<(), EngineError> {
    for event in events {
        context.emit(
            "effect.event",
            serde_json::to_value(event).map_err(|error| {
                EngineError::internal("EFFECT_EVENT_SERIALIZE_FAILED", error.to_string())
            })?,
        )?;
    }
    Ok(())
}

fn required_entity_id(value: &Value, key: &str) -> Result<EntityId, EngineError> {
    EntityId::try_new(required_string(value, key)?.to_owned())
}

fn optional_entity_id(value: &Value, key: &str) -> Result<Option<EntityId>, EngineError> {
    value
        .get(key)
        .filter(|value| !value.is_null())
        .map(|value| {
            let id = value
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| {
                    EngineError::validation(
                        "EFFECT_SOURCE_INVALID",
                        format!("{key} must be a non-empty entity ID"),
                    )
                })?;
            EntityId::try_new(id.to_owned())
        })
        .transpose()
}

fn required_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, EngineError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "EFFECT_COMMAND_ARGUMENT_INVALID",
                format!("command requires non-empty {key}"),
            )
        })
}

fn required_number(value: &Value, key: &str) -> Result<f64, EngineError> {
    let number = value.get(key).and_then(Value::as_f64).ok_or_else(|| {
        EngineError::validation(
            "EFFECT_COMMAND_ARGUMENT_INVALID",
            format!("command requires numeric {key}"),
        )
    })?;
    if !number.is_finite() {
        return Err(EngineError::validation(
            "EFFECT_COMMAND_ARGUMENT_INVALID",
            format!("{key} must be finite"),
        ));
    }
    Ok(number)
}
