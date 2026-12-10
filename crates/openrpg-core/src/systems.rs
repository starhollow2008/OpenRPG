use std::collections::BTreeSet;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    command::{CommandContext, CommandOutcome},
    engine::{EngineError, ModuleRegistrar},
    entity::EntityId,
    equipment::{Equipment, EquipmentDefinition, EquipmentSetBonus, EquipmentSlotGroup},
    inventory::{BindingRule, Inventory, InventoryLimits, ItemInstance, ItemTemplate},
    module::ModuleDescriptor,
    rules::{FormulaRegistry, RuleValue},
    stats::{ResourcePool, StatBlock, StatModifier, StatModifierKind, StatModifierStacking},
};

const STATS_COMPONENT: &str = "core:stats";
const RESOURCES_COMPONENT: &str = "core:resources";
const INVENTORY_COMPONENT: &str = "core:inventory";
const EQUIPMENT_COMPONENT: &str = "core:equipment";

pub struct StatsModule;
impl StatsModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-stats", "0.1.0").on_register(register_stats_module)
    }
}

pub fn register_stats_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar
        .commands_mut()
        .register("stats:define", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let stat_id = required_string(command.payload(), "stat_id")?;
            let base = required_number(command.payload(), "base")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.define_stat_checked(stat_id, base)?;
            stats.validate()?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:define_category", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let stat_id = required_string(command.payload(), "stat_id")?;
            let value = required_string(command.payload(), "value")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.define_category(stat_id, value);
            stats.validate()?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:set_base", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let stat_id = required_string(command.payload(), "stat_id")?;
            let base = required_number(command.payload(), "base")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.set_base(stat_id, base)?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:set_formula", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let stat_id = required_string(command.payload(), "stat_id")?;
            let formula = required_string(command.payload(), "formula")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.set_derived_formula(stat_id, formula)?;
            stats.validate()?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:set_bounds", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let stat_id = required_string(command.payload(), "stat_id")?;
            let floor = optional_number(command.payload(), "floor")?;
            let cap = optional_number(command.payload(), "cap")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.set_bounds_checked(stat_id, floor, cap)?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:add_modifier", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let stat_id = required_string(command.payload(), "stat_id")?;
            let source = required_string(command.payload(), "source")?;
            let value = required_number(command.payload(), "value")?;
            let kind = required_string(command.payload(), "kind")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            let modifier_kind = match kind {
                "flat" => StatModifierKind::Flat,
                "percent" => StatModifierKind::Percent,
                _ => {
                    return Err(EngineError::validation(
                        "STAT_MODIFIER_KIND_INVALID",
                        "modifier kind must be flat or percent",
                    ));
                }
            };
            let priority = match command.payload().get("priority") {
                None | Some(Value::Null) => 0,
                Some(value) => value
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or_else(|| {
                        EngineError::validation(
                            "STAT_PRIORITY_INVALID",
                            "priority must be a signed 32-bit integer",
                        )
                    })?,
            };
            let stacking = match command
                .payload()
                .get("stacking")
                .and_then(Value::as_str)
                .unwrap_or("additive")
            {
                "additive" => StatModifierStacking::Additive,
                "highest" => StatModifierStacking::Highest,
                "lowest" => StatModifierStacking::Lowest,
                "replace" => StatModifierStacking::Replace,
                _ => {
                    return Err(EngineError::validation(
                        "STAT_STACKING_INVALID",
                        "stacking must be additive, highest, lowest, or replace",
                    ));
                }
            };
            if command
                .payload()
                .get("stacking")
                .is_some_and(|value| !value.is_null() && !value.is_string())
            {
                return Err(EngineError::validation(
                    "STAT_STACKING_INVALID",
                    "stacking must be a string",
                ));
            }
            let tags = command
                .payload()
                .get("source_tags")
                .filter(|value| !value.is_null())
                .map(|value| {
                    let values = value.as_array().ok_or_else(|| {
                        EngineError::validation(
                            "STAT_MODIFIER_INVALID",
                            "source_tags must be an array of strings",
                        )
                    })?;
                    values
                        .iter()
                        .map(|value| {
                            value.as_str().map(str::to_owned).ok_or_else(|| {
                                EngineError::validation(
                                    "STAT_MODIFIER_INVALID",
                                    "source_tags must contain strings",
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default();
            let scaling_group = command
                .payload()
                .get("scaling_group")
                .filter(|value| !value.is_null())
                .map(|value| {
                    value.as_str().map(str::to_owned).ok_or_else(|| {
                        EngineError::validation(
                            "STAT_SCALING_GROUP_INVALID",
                            "scaling_group must be a string or null",
                        )
                    })
                })
                .transpose()?;
            let expires_at_tick = command
                .payload()
                .get("duration_ticks")
                .map(|_| {
                    required_u64(command.payload(), "duration_ticks").and_then(|duration| {
                        ctx.tick().checked_add(duration.max(1)).ok_or_else(|| {
                            EngineError::validation(
                                "STAT_DURATION_OVERFLOW",
                                "modifier duration exceeds the supported tick range",
                            )
                        })
                    })
                })
                .transpose()?;
            let modifier = match modifier_kind {
                StatModifierKind::Flat => StatModifier::flat(source, value),
                StatModifierKind::Percent => StatModifier::percent(source, value),
            }
            .with_metadata(priority, stacking, tags, scaling_group, expires_at_tick);
            stats.add_modifier_with_metadata(stat_id, modifier)?;
            stats.validate()?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:remove_source", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let source = required_string(command.payload(), "source")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.remove_modifiers_by_source(source);
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("stats:remove_tag", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let tag = required_string(command.payload(), "tag")?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            stats.remove_modifiers_by_tag(tag);
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("resources:define", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let resource_id = required_string(command.payload(), "resource_id")?;
            let maximum = required_number(command.payload(), "max")?;
            let current = optional_number(command.payload(), "current")?.unwrap_or(maximum);
            let mut resources =
                load_component::<ResourcePool>(ctx, &entity_id, RESOURCES_COMPONENT)?;
            resources.define_checked(resource_id, maximum, current)?;
            store_component(ctx, &entity_id, RESOURCES_COMPONENT, resources)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("resources:spend", |ctx, command| {
            mutate_resource(ctx, command.payload(), true)
        })?;
    registrar
        .commands_mut()
        .register("resources:restore", |ctx, command| {
            mutate_resource(ctx, command.payload(), false)
        })?;
    registrar
        .queries_mut()
        .register("stats:state", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            Ok(ctx
                .entity_component(&entity_id, STATS_COMPONENT)
                .cloned()
                .unwrap_or_else(|| json!({"stats":{}})))
        })?;
    registrar
        .queries_mut()
        .register("stats:get", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            let stat_id = required_string(input, "stat_id")?;
            let stats = ctx
                .entity_component(&entity_id, STATS_COMPONENT)
                .map(|value| serde_json::from_value::<StatBlock>(value.clone()))
                .transpose()
                .map_err(|error| EngineError::validation("STAT_BLOCK_INVALID", error.to_string()))?
                .unwrap_or_default();
            Ok(
                match (stats.base_value(stat_id), stats.final_value(stat_id)) {
                    (Some(base), Some(value)) => {
                        json!({"stat_id":stat_id,"base":base,"value":value})
                    }
                    _ => stats
                        .category_value(stat_id)
                        .map(|value| json!({"stat_id":stat_id,"category":value}))
                        .unwrap_or(Value::Null),
                },
            )
        })?;
    registrar
        .queries_mut()
        .register("stats:category", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            let stat_id = required_string(input, "stat_id")?;
            let stats = ctx
                .entity_component(&entity_id, STATS_COMPONENT)
                .map(|value| serde_json::from_value::<StatBlock>(value.clone()))
                .transpose()
                .map_err(|error| EngineError::validation("STAT_BLOCK_INVALID", error.to_string()))?
                .unwrap_or_default();
            Ok(stats
                .category_value(stat_id)
                .map(|value| json!({"stat_id":stat_id,"value":value}))
                .unwrap_or(Value::Null))
        })?;
    registrar
        .queries_mut()
        .register("stats:derived", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            let stat_id = required_string(input, "stat_id")?;
            let context_value = input.get("context").cloned().unwrap_or_else(|| json!({}));
            let context_object = context_value.as_object().ok_or_else(|| {
                EngineError::validation(
                    "STAT_FORMULA_CONTEXT_INVALID",
                    "context must be a JSON object",
                )
            })?;
            if context_object.len() > 32 {
                return Err(EngineError::validation(
                    "STAT_FORMULA_CONTEXT_INVALID",
                    "context may contain at most 32 entries",
                ));
            }
            let mut context = std::collections::BTreeMap::new();
            for (key, value) in context_object {
                if key.is_empty()
                    || key.len() > 128
                    || value.as_str().is_some_and(|value| value.len() > 1024)
                {
                    return Err(EngineError::validation(
                        "STAT_FORMULA_CONTEXT_INVALID",
                        "context keys must be 1-128 bytes and strings at most 1024 bytes",
                    ));
                }
                context.insert(key.clone(), RuleValue::from_json(value)?);
            }
            let stats = ctx
                .entity_component(&entity_id, STATS_COMPONENT)
                .map(|value| serde_json::from_value::<StatBlock>(value.clone()))
                .transpose()
                .map_err(|error| EngineError::validation("STAT_BLOCK_INVALID", error.to_string()))?
                .unwrap_or_default();
            stats.validate()?;
            let value = stats.derived_value(stat_id, &FormulaRegistry::new(), &context)?;
            Ok(value
                .map(|value| json!({"stat_id":stat_id,"value":value}))
                .unwrap_or(Value::Null))
        })?;
    registrar
        .tick_handlers_mut()
        .register("core:stat_modifier_expiry", |ctx| {
            let entities = ctx
                .entities()
                .iter()
                .map(|entity| entity.id().clone())
                .collect::<Vec<_>>();
            for entity_id in entities {
                let Some(value) = ctx.entity_component(&entity_id, STATS_COMPONENT).cloned() else {
                    continue;
                };
                let mut stats: StatBlock = serde_json::from_value(value).map_err(|error| {
                    EngineError::validation("STAT_BLOCK_INVALID", error.to_string())
                })?;
                let removed = stats.expire_modifiers(ctx.tick());
                if removed > 0 {
                    ctx.entities_mut().set_component(
                        &entity_id,
                        STATS_COMPONENT,
                        serde_json::to_value(stats).map_err(|error| {
                            EngineError::internal("STAT_BLOCK_SERIALIZE_FAILED", error.to_string())
                        })?,
                    )?;
                    ctx.emit(
                        "stats.modifiers_expired",
                        json!({"entity_id":entity_id,"count":removed}),
                    )?;
                }
            }
            Ok(())
        })?;
    registrar
        .queries_mut()
        .register("resources:state", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            Ok(ctx
                .entity_component(&entity_id, RESOURCES_COMPONENT)
                .cloned()
                .unwrap_or_else(|| json!({"resources":{}})))
        })?;
    registrar
        .queries_mut()
        .register("resources:get", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            let resource_id = required_string(input, "resource_id")?;
            let resources = ctx
                .entity_component(&entity_id, RESOURCES_COMPONENT)
                .map(|value| serde_json::from_value::<ResourcePool>(value.clone()))
                .transpose()
                .map_err(|error| {
                    EngineError::validation("RESOURCE_POOL_INVALID", error.to_string())
                })?
                .unwrap_or_default();
            Ok(
                match (resources.current(resource_id), resources.max(resource_id)) {
                    (Some(current), Some(max)) => {
                        json!({"resource_id":resource_id,"current":current,"max":max})
                    }
                    _ => Value::Null,
                },
            )
        })?;
    Ok(())
}

pub struct InventoryModule;
impl InventoryModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-inventory", "0.1.0").on_register(register_inventory_module)
    }
}

pub fn register_inventory_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar.content_types_mut().register("item", |entry| {
        let template: ItemTemplate = serde_json::from_value(entry.data().clone())
            .map_err(|error| EngineError::validation("ITEM_TEMPLATE_INVALID", error.to_string()))?;
        if template.id() != entry.id() {
            return Err(EngineError::validation(
                "ITEM_TEMPLATE_ID_MISMATCH",
                format!(
                    "item content ID {} does not match template ID {}",
                    entry.id(),
                    template.id()
                ),
            ));
        }
        template.validate()
    })?;
    registrar.commands_mut().register("inventory:add", |ctx, command| {
        let entity_id = entity_id(command.payload(), "entity_id")?;
        let item_id = required_string(command.payload(), "item_id")?;
        let quantity = required_u32(command.payload(), "quantity")?;
        let template = item_template(ctx, item_id)?;
        let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
        let overflow = inventory.add_from_template(&template, quantity)?;
        inventory.validate()?;
        store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
        ctx.emit("inventory.stack_added", json!({"entity_id":entity_id,"item_id":item_id,"requested":quantity,"overflow":overflow}))?;
        Ok(CommandOutcome)
    })?;
    registrar
        .commands_mut()
        .register("inventory:remove", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let item_id = required_string(command.payload(), "item_id")?;
            let quantity = required_u32(command.payload(), "quantity")?;
            let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
            inventory.remove(item_id, quantity)?;
            inventory.validate()?;
            store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
            ctx.emit(
                "inventory.stack_removed",
                json!({"entity_id":entity_id,"item_id":item_id,"quantity":quantity}),
            )?;
            Ok(CommandOutcome)
        })?;
    registrar.commands_mut().register("inventory:transfer", |ctx, command| {
        let source_id = entity_id(command.payload(), "source_id")?;
        let target_id = entity_id(command.payload(), "target_id")?;
        let item_id = required_string(command.payload(), "item_id")?;
        let quantity = required_u32(command.payload(), "quantity")?;
        let template = item_template(ctx, item_id)?;
        let mut source = load_component::<Inventory>(ctx, &source_id, INVENTORY_COMPONENT)?;
        let mut target = load_component::<Inventory>(ctx, &target_id, INVENTORY_COMPONENT)?;
        let overflow = source.transfer_stack_with_template(&template, quantity, &mut target)?;
        source.validate()?;
        target.validate()?;
        store_component(ctx, &source_id, INVENTORY_COMPONENT, source)?;
        store_component(ctx, &target_id, INVENTORY_COMPONENT, target)?;
        ctx.emit("inventory.stack_transferred", json!({"source_id":source_id,"target_id":target_id,"item_id":item_id,"requested":quantity,"overflow":overflow}))?;
        Ok(CommandOutcome)
    })?;
    registrar
        .commands_mut()
        .register("inventory:create_container", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let container_id = required_string(command.payload(), "container_id")?;
            let limits: InventoryLimits = serde_json::from_value(
                command
                    .payload()
                    .get("limits")
                    .cloned()
                    .unwrap_or(Value::Null),
            )
            .map_err(|error| {
                EngineError::validation("INVENTORY_LIMIT_INVALID", error.to_string())
            })?;
            let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
            inventory.create_container(container_id, limits)?;
            inventory.validate()?;
            store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
            Ok(CommandOutcome)
        })?;
    registrar.commands_mut().register("inventory:add_to_container", |ctx, command| {
        let entity_id = entity_id(command.payload(), "entity_id")?;
        let container_id = required_string(command.payload(), "container_id")?;
        let item_id = required_string(command.payload(), "item_id")?;
        let quantity = required_u32(command.payload(), "quantity")?;
        let template = item_template(ctx, item_id)?;
        let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
        let container = inventory.container_mut(container_id).ok_or_else(|| EngineError::validation("INVENTORY_CONTAINER_UNKNOWN", format!("container {container_id} does not exist")))?;
        let overflow = container.inventory_mut().add_from_template(&template, quantity)?;
        inventory.validate()?;
        store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
        ctx.emit("inventory.container_stack_added", json!({"entity_id":entity_id,"container_id":container_id,"item_id":item_id,"overflow":overflow}))?;
        Ok(CommandOutcome)
    })?;
    registrar
        .commands_mut()
        .register("inventory:create_instance", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let item_id = required_string(command.payload(), "item_id")?;
            let instance_id = required_string(command.payload(), "instance_id")?;
            let template = item_template(ctx, item_id)?;
            let instance = ItemInstance::new(instance_id, &template, Some(entity_id.to_string()))?;
            let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
            inventory.add_instance(instance, &template)?;
            inventory.validate()?;
            store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("inventory:destroy_instance", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let instance_id = required_string(command.payload(), "instance_id")?;
            let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
            let template_id = inventory
                .instance(instance_id)
                .map(|instance| instance.template_id().to_owned())
                .ok_or_else(|| {
                    EngineError::validation(
                        "INVENTORY_INSTANCE_UNKNOWN",
                        format!("item instance {instance_id} does not exist"),
                    )
                })?;
            let template = item_template(ctx, &template_id)?;
            inventory.destroy_instance_with_template(instance_id, &template)?;
            inventory.validate()?;
            store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("inventory:transfer_instance", |ctx, command| {
            let source_id = entity_id(command.payload(), "source_id")?;
            let target_id = entity_id(command.payload(), "target_id")?;
            let instance_id = required_string(command.payload(), "instance_id")?;
            let mut source = load_component::<Inventory>(ctx, &source_id, INVENTORY_COMPONENT)?;
            let template_id = source
                .instance(instance_id)
                .map(|instance| instance.template_id().to_owned())
                .ok_or_else(|| {
                    EngineError::validation(
                        "INVENTORY_INSTANCE_UNKNOWN",
                        format!("item instance {instance_id} does not exist"),
                    )
                })?;
            let template = item_template(ctx, &template_id)?;
            let mut target = load_component::<Inventory>(ctx, &target_id, INVENTORY_COMPONENT)?;
            source.transfer_instance_to_with_template(instance_id, &template, &mut target)?;
            source.validate()?;
            target.validate()?;
            store_component(ctx, &source_id, INVENTORY_COMPONENT, source)?;
            store_component(ctx, &target_id, INVENTORY_COMPONENT, target)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("inventory:bind_instance", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let instance_id = required_string(command.payload(), "instance_id")?;
            let rule = match required_string(command.payload(), "rule")? {
                "on_pickup" => BindingRule::OnPickup,
                "on_equip" => BindingRule::OnEquip,
                "character" => BindingRule::Character,
                _ => {
                    return Err(EngineError::validation(
                        "ITEM_BINDING_RULE_INVALID",
                        "binding rule must be on_pickup, on_equip, or character",
                    ));
                }
            };
            let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
            inventory
                .instance_mut(instance_id)
                .ok_or_else(|| {
                    EngineError::validation(
                        "INVENTORY_INSTANCE_UNKNOWN",
                        format!("item instance {instance_id} does not exist"),
                    )
                })?
                .bind(rule, entity_id.to_string())?;
            store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
            Ok(CommandOutcome)
        })?;
    registrar.queries_mut().register("inventory:state", |ctx, input| {
        let entity_id = entity_id(input, "entity_id")?;
        Ok(ctx.entity_component(&entity_id, INVENTORY_COMPONENT).cloned().unwrap_or_else(|| json!({"stacks":{},"instances":{},"containers":{},"limits":{},"owner":null,"used_weight":0.0,"used_volume":0.0})))
    })?;
    registrar
        .queries_mut()
        .register("inventory:quantity", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            let item_id = required_string(input, "item_id")?;
            let inventory = ctx
                .entity_component(&entity_id, INVENTORY_COMPONENT)
                .map(|value| serde_json::from_value::<Inventory>(value.clone()))
                .transpose()
                .map_err(|error| {
                    EngineError::validation("INVENTORY_STATE_INVALID", error.to_string())
                })?
                .unwrap_or_default();
            Ok(json!({"item_id":item_id,"quantity":inventory.quantity(item_id)}))
        })?;
    Ok(())
}

pub struct EquipmentModule;
impl EquipmentModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-equipment", "0.1.0").on_register(register_equipment_module)
    }
}

pub fn register_equipment_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar
        .content_types_mut()
        .register("equipment", |entry| {
            let definition: EquipmentDefinition = serde_json::from_value(entry.data().clone())
                .map_err(|error| {
                    EngineError::validation("EQUIPMENT_DEFINITION_INVALID", error.to_string())
                })?;
            definition.validate()
        })?;
    registrar
        .content_types_mut()
        .register("equipment_set", |entry| {
            let bonus: EquipmentSetBonus =
                serde_json::from_value(entry.data().clone()).map_err(|error| {
                    EngineError::validation("EQUIPMENT_SET_INVALID", error.to_string())
                })?;
            bonus.validate()
        })?;
    registrar
        .commands_mut()
        .register("equipment:define_slot", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let slot_id = required_string(command.payload(), "slot_id")?;
            let mut equipment = load_component::<Equipment>(ctx, &entity_id, EQUIPMENT_COMPONENT)?;
            equipment.define_slot(slot_id);
            store_component(ctx, &entity_id, EQUIPMENT_COMPONENT, equipment)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("equipment:define_slot_group", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let group: EquipmentSlotGroup = serde_json::from_value(
                command.payload().get("group").cloned().ok_or_else(|| {
                    EngineError::validation(
                        "EQUIPMENT_SLOT_GROUP_INVALID",
                        "define_slot_group requires a group",
                    )
                })?,
            )
            .map_err(|error| {
                EngineError::validation("EQUIPMENT_SLOT_GROUP_INVALID", error.to_string())
            })?;
            if group.id().trim().is_empty()
                || group.slots().is_empty()
                || group.slots().iter().any(|slot| slot.trim().is_empty())
            {
                return Err(EngineError::validation(
                    "EQUIPMENT_SLOT_GROUP_INVALID",
                    "slot groups require a non-empty ID and at least one non-empty slot",
                ));
            }
            let mut equipment = load_component::<Equipment>(ctx, &entity_id, EQUIPMENT_COMPONENT)?;
            equipment.define_slot_group(group);
            equipment.validate()?;
            store_component(ctx, &entity_id, EQUIPMENT_COMPONENT, equipment)?;
            Ok(CommandOutcome)
        })?;
    registrar.commands_mut().register("equipment:equip", |ctx, command| {
        let entity_id = entity_id(command.payload(), "entity_id")?;
        let item_id = required_string(command.payload(), "item_id")?;
        let slot_id = required_string(command.payload(), "slot_id")?;
        let definition = equipment_definition(ctx, item_id)?;
        let mut equipment = load_component::<Equipment>(ctx, &entity_id, EQUIPMENT_COMPONENT)?;
        let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
        let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
        if inventory.quantity(item_id) == 0 {
            return Err(EngineError::validation(
                "EQUIPMENT_ITEM_NOT_OWNED",
                format!("entity {entity_id} does not have {item_id} in its inventory"),
            ));
        }
        let tags = ctx.entities().get(&entity_id).map(|entity| entity.tags().iter().cloned().collect::<BTreeSet<_>>()).unwrap_or_default();
        let previous = equipment.equip_with_stats(&definition, slot_id, &stats, &tags)?;
        inventory.remove(item_id, 1)?;
        if let Some(previous_id) = previous.as_deref() {
            let previous_template = item_template(ctx, previous_id)?;
            if inventory.add_from_template(&previous_template, 1)? != 0 {
                return Err(EngineError::validation("INVENTORY_CAPACITY_EXCEEDED", format!("cannot return replaced equipment {previous_id} to inventory")));
            }
        }
        let definitions = equipment_definitions(ctx)?;
        equipment.apply_stat_modifiers(&mut stats, definitions.iter());
        let bonuses = equipment_set_bonuses(ctx)?;
        equipment.apply_set_bonuses(&mut stats, definitions.iter(), &bonuses);
        equipment.validate()?;
        stats.validate()?;
        store_component(ctx, &entity_id, EQUIPMENT_COMPONENT, equipment)?;
        store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
        store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
        ctx.emit("equipment.equipped", json!({"entity_id":entity_id,"item_id":item_id,"slot_id":slot_id,"replaced":previous}))?;
        Ok(CommandOutcome)
    })?;
    registrar
        .commands_mut()
        .register("equipment:unequip", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let slot_id = required_string(command.payload(), "slot_id")?;
            let mut equipment = load_component::<Equipment>(ctx, &entity_id, EQUIPMENT_COMPONENT)?;
            let item_id = equipment.unequip(slot_id)?;
            let mut inventory = load_component::<Inventory>(ctx, &entity_id, INVENTORY_COMPONENT)?;
            if let Some(item_id) = item_id.as_deref() {
                let template = item_template(ctx, item_id)?;
                if inventory.add_from_template(&template, 1)? != 0 {
                    return Err(EngineError::validation(
                        "INVENTORY_CAPACITY_EXCEEDED",
                        format!("cannot return unequipped item {item_id} to inventory"),
                    ));
                }
            }
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            let definitions = equipment_definitions(ctx)?;
            equipment.apply_stat_modifiers(&mut stats, definitions.iter());
            let bonuses = equipment_set_bonuses(ctx)?;
            equipment.apply_set_bonuses(&mut stats, definitions.iter(), &bonuses);
            store_component(ctx, &entity_id, EQUIPMENT_COMPONENT, equipment)?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            store_component(ctx, &entity_id, INVENTORY_COMPONENT, inventory)?;
            ctx.emit(
                "equipment.unequipped",
                json!({"entity_id":entity_id,"slot_id":slot_id,"item_id":item_id}),
            )?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("equipment:damage", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let item_id = required_string(command.payload(), "item_id")?;
            let amount = required_number(command.payload(), "amount")?;
            let mut equipment = load_component::<Equipment>(ctx, &entity_id, EQUIPMENT_COMPONENT)?;
            let broken = equipment.damage_item(item_id, amount)?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            let definitions = equipment_definitions(ctx)?;
            equipment.apply_stat_modifiers(&mut stats, definitions.iter());
            let bonuses = equipment_set_bonuses(ctx)?;
            equipment.apply_set_bonuses(&mut stats, definitions.iter(), &bonuses);
            store_component(ctx, &entity_id, EQUIPMENT_COMPONENT, equipment)?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            ctx.emit(
                "equipment.damaged",
                json!({"entity_id":entity_id,"item_id":item_id,"broken":broken}),
            )?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("equipment:repair", |ctx, command| {
            let entity_id = entity_id(command.payload(), "entity_id")?;
            let item_id = required_string(command.payload(), "item_id")?;
            let amount = required_number(command.payload(), "amount")?;
            let definition = equipment_definition(ctx, item_id)?;
            let mut equipment = load_component::<Equipment>(ctx, &entity_id, EQUIPMENT_COMPONENT)?;
            equipment.repair_item(&definition, amount)?;
            let mut stats = load_component::<StatBlock>(ctx, &entity_id, STATS_COMPONENT)?;
            let definitions = equipment_definitions(ctx)?;
            equipment.apply_stat_modifiers(&mut stats, definitions.iter());
            let bonuses = equipment_set_bonuses(ctx)?;
            equipment.apply_set_bonuses(&mut stats, definitions.iter(), &bonuses);
            store_component(ctx, &entity_id, EQUIPMENT_COMPONENT, equipment)?;
            store_component(ctx, &entity_id, STATS_COMPONENT, stats)?;
            ctx.emit(
                "equipment.repaired",
                json!({"entity_id":entity_id,"item_id":item_id}),
            )?;
            Ok(CommandOutcome)
        })?;
    registrar
        .queries_mut()
        .register("equipment:state", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            Ok(ctx
                .entity_component(&entity_id, EQUIPMENT_COMPONENT)
                .cloned()
                .unwrap_or_else(
                    || json!({"slots":[],"equipped":{},"slot_groups":{},"durability":{}}),
                ))
        })?;
    registrar
        .queries_mut()
        .register("equipment:passives", |ctx, input| {
            let entity_id = entity_id(input, "entity_id")?;
            let equipment = ctx
                .entity_component(&entity_id, EQUIPMENT_COMPONENT)
                .map(|value| serde_json::from_value::<Equipment>(value.clone()))
                .transpose()
                .map_err(|error| {
                    EngineError::validation("EQUIPMENT_STATE_INVALID", error.to_string())
                })?
                .unwrap_or_default();
            let definitions = ctx
                .content_entries()
                .filter(|entry| entry.kind() == "equipment")
                .map(|entry| {
                    serde_json::from_value::<EquipmentDefinition>(entry.data().clone()).map_err(
                        |error| {
                            EngineError::validation(
                                "EQUIPMENT_DEFINITION_INVALID",
                                error.to_string(),
                            )
                        },
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let bonuses = ctx
                .content_entries()
                .filter(|entry| entry.kind() == "equipment_set")
                .map(|entry| {
                    let bonus: EquipmentSetBonus = serde_json::from_value(entry.data().clone())
                        .map_err(|error| {
                            EngineError::validation("EQUIPMENT_SET_INVALID", error.to_string())
                        })?;
                    bonus.validate()?;
                    Ok(bonus)
                })
                .collect::<Result<Vec<_>, EngineError>>()?;
            Ok(json!(
                equipment.active_passive_abilities(definitions.iter(), &bonuses)
            ))
        })?;
    Ok(())
}

fn mutate_resource(
    ctx: &mut CommandContext<'_>,
    payload: &Value,
    spend: bool,
) -> Result<CommandOutcome, EngineError> {
    let entity_id = entity_id(payload, "entity_id")?;
    let resource_id = required_string(payload, "resource_id")?;
    let amount = required_number(payload, "amount")?;
    let mut resources = load_component::<ResourcePool>(ctx, &entity_id, RESOURCES_COMPONENT)?;
    if spend {
        resources.spend(resource_id, amount)?;
    } else {
        resources.restore(resource_id, amount)?;
    }
    resources.validate()?;
    store_component(ctx, &entity_id, RESOURCES_COMPONENT, resources)?;
    ctx.emit(
        if spend {
            "resource.spent"
        } else {
            "resource.restored"
        },
        json!({"entity_id":entity_id,"resource_id":resource_id,"amount":amount}),
    )?;
    Ok(CommandOutcome)
}

fn load_component<T: DeserializeOwned + Default>(
    ctx: &CommandContext<'_>,
    entity_id: &EntityId,
    component_id: &str,
) -> Result<T, EngineError> {
    ctx.entity_component(entity_id, component_id)
        .map(|value| {
            serde_json::from_value(value.clone()).map_err(|error| {
                EngineError::validation(
                    "ENTITY_COMPONENT_INVALID",
                    format!("component {component_id} on {entity_id} is invalid: {error}"),
                )
            })
        })
        .transpose()
        .map(|value| value.unwrap_or_default())
}

fn store_component<T: Serialize>(
    ctx: &mut CommandContext<'_>,
    entity_id: &EntityId,
    component_id: &str,
    component: T,
) -> Result<(), EngineError> {
    let value = serde_json::to_value(component).map_err(|error| {
        EngineError::internal("ENTITY_COMPONENT_SERIALIZE_FAILED", error.to_string())
    })?;
    ctx.entities_mut()
        .set_component(entity_id, component_id, value)?;
    ctx.emit(
        "entity.component_changed",
        json!({"entity_id":entity_id,"component_id":component_id}),
    )?;
    Ok(())
}

fn item_template(ctx: &CommandContext<'_>, id: &str) -> Result<ItemTemplate, EngineError> {
    let entry = ctx
        .content_entry(id)
        .filter(|entry| entry.kind() == "item")
        .ok_or_else(|| {
            EngineError::validation(
                "ITEM_TEMPLATE_UNKNOWN",
                format!("item template {id} does not exist"),
            )
        })?;
    let template: ItemTemplate = serde_json::from_value(entry.data().clone())
        .map_err(|error| EngineError::validation("ITEM_TEMPLATE_INVALID", error.to_string()))?;
    template.validate()?;
    Ok(template)
}

fn equipment_definition(
    ctx: &CommandContext<'_>,
    id: &str,
) -> Result<EquipmentDefinition, EngineError> {
    ctx.content_entries()
        .filter(|entry| entry.kind() == "equipment")
        .find_map(|entry| {
            let definition =
                serde_json::from_value::<EquipmentDefinition>(entry.data().clone()).ok()?;
            (definition.item_id() == id).then_some(definition)
        })
        .ok_or_else(|| {
            EngineError::validation(
                "EQUIPMENT_DEFINITION_UNKNOWN",
                format!("equipment definition for item {id} does not exist"),
            )
        })
}

fn equipment_definitions(
    ctx: &CommandContext<'_>,
) -> Result<Vec<EquipmentDefinition>, EngineError> {
    ctx.content_entries()
        .filter(|entry| entry.kind() == "equipment")
        .map(|entry| {
            let definition: EquipmentDefinition = serde_json::from_value(entry.data().clone())
                .map_err(|error| {
                    EngineError::validation("EQUIPMENT_DEFINITION_INVALID", error.to_string())
                })?;
            definition.validate()?;
            Ok(definition)
        })
        .collect()
}

fn equipment_set_bonuses(ctx: &CommandContext<'_>) -> Result<Vec<EquipmentSetBonus>, EngineError> {
    ctx.content_entries()
        .filter(|entry| entry.kind() == "equipment_set")
        .map(|entry| {
            let bonus: EquipmentSetBonus =
                serde_json::from_value(entry.data().clone()).map_err(|error| {
                    EngineError::validation("EQUIPMENT_SET_INVALID", error.to_string())
                })?;
            bonus.validate()?;
            Ok(bonus)
        })
        .collect()
}

fn entity_id(value: &Value, key: &str) -> Result<EntityId, EngineError> {
    let id = required_string(value, key)?;
    EntityId::try_new(id.to_owned())
}

fn required_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, EngineError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "DOMAIN_COMMAND_ARGUMENT_INVALID",
                format!("command requires a non-empty {key}"),
            )
        })
}

fn required_number(value: &Value, key: &str) -> Result<f64, EngineError> {
    let number = value.get(key).and_then(Value::as_f64).ok_or_else(|| {
        EngineError::validation(
            "DOMAIN_COMMAND_ARGUMENT_INVALID",
            format!("command requires numeric {key}"),
        )
    })?;
    if !number.is_finite() {
        return Err(EngineError::validation(
            "DOMAIN_COMMAND_ARGUMENT_INVALID",
            format!("{key} must be finite"),
        ));
    }
    Ok(number)
}

fn optional_number(value: &Value, key: &str) -> Result<Option<f64>, EngineError> {
    value
        .get(key)
        .filter(|value| !value.is_null())
        .map(|value| {
            let number = value.as_f64().ok_or_else(|| {
                EngineError::validation(
                    "DOMAIN_COMMAND_ARGUMENT_INVALID",
                    format!("{key} must be numeric"),
                )
            })?;
            if !number.is_finite() {
                return Err(EngineError::validation(
                    "DOMAIN_COMMAND_ARGUMENT_INVALID",
                    format!("{key} must be finite"),
                ));
            }
            Ok(number)
        })
        .transpose()
}

fn required_u32(value: &Value, key: &str) -> Result<u32, EngineError> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| {
            EngineError::validation(
                "DOMAIN_COMMAND_ARGUMENT_INVALID",
                format!("{key} must be a positive 32-bit integer"),
            )
        })
}

fn required_u64(value: &Value, key: &str) -> Result<u64, EngineError> {
    value.get(key).and_then(Value::as_u64).ok_or_else(|| {
        EngineError::validation(
            "DOMAIN_COMMAND_ARGUMENT_INVALID",
            format!("{key} must be a non-negative 64-bit integer"),
        )
    })
}
