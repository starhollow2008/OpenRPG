use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentValueType {
    Null,
    Boolean,
    Number,
    Integer,
    String,
    Array,
    Object,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComponentSchema {
    id: String,
    required: Vec<String>,
    fields: BTreeMap<String, ComponentValueType>,
    additional_properties: bool,
}

impl ComponentSchema {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            required: Vec::new(),
            fields: BTreeMap::new(),
            additional_properties: true,
        }
    }

    pub fn requiring(mut self, field: impl Into<String>) -> Self {
        self.required.push(field.into());
        self
    }

    pub fn field(mut self, field: impl Into<String>, value_type: ComponentValueType) -> Self {
        self.fields.insert(field.into(), value_type);
        self
    }

    pub fn allow_additional_properties(mut self, allowed: bool) -> Self {
        self.additional_properties = allowed;
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn validate(&self, value: &Value) -> Result<(), EngineError> {
        let object = value.as_object().ok_or_else(|| {
            EngineError::validation(
                "COMPONENT_VALUE_INVALID",
                format!("component {} must be a JSON object", self.id),
            )
        })?;
        for field in &self.required {
            if !object.contains_key(field) {
                return Err(EngineError::validation(
                    "COMPONENT_FIELD_REQUIRED",
                    format!("component {} requires field {field}", self.id),
                )
                .with_path(format!("components.{}.{}", self.id, field)));
            }
        }
        for (field, field_value) in object {
            match self.fields.get(field) {
                Some(expected) if !matches_type(field_value, *expected) => {
                    return Err(EngineError::validation(
                        "COMPONENT_FIELD_TYPE_INVALID",
                        format!("component {} field {field} must be {expected:?}", self.id),
                    )
                    .with_path(format!("components.{}.{}", self.id, field)));
                }
                None if !self.additional_properties => {
                    return Err(EngineError::validation(
                        "COMPONENT_FIELD_UNKNOWN",
                        format!("component {} does not define field {field}", self.id),
                    )
                    .with_path(format!("components.{}.{}", self.id, field)));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn matches_type(value: &Value, expected: ComponentValueType) -> bool {
    match expected {
        ComponentValueType::Null => value.is_null(),
        ComponentValueType::Boolean => value.is_boolean(),
        ComponentValueType::Number => value.is_number(),
        ComponentValueType::Integer => value.as_i64().is_some() || value.as_u64().is_some(),
        ComponentValueType::String => value.is_string(),
        ComponentValueType::Array => value.is_array(),
        ComponentValueType::Object => value.is_object(),
    }
}

#[derive(Clone, Default)]
pub(crate) struct ComponentRegistry {
    schemas: BTreeMap<String, ComponentSchema>,
    frozen: bool,
}

impl ComponentRegistry {
    pub(crate) fn with_builtins() -> Self {
        let mut registry = Self::default();
        let schemas = [
            ComponentSchema::new("core:identity")
                .field("name", ComponentValueType::String)
                .field("name_key", ComponentValueType::String)
                .field("description_key", ComponentValueType::String)
                .field("kind", ComponentValueType::String),
            ComponentSchema::new("core:stats").field("stats", ComponentValueType::Object),
            ComponentSchema::new("core:health")
                .field("current", ComponentValueType::Number)
                .field("maximum", ComponentValueType::Number)
                .field("alive", ComponentValueType::Boolean),
            ComponentSchema::new("core:resources").field("resources", ComponentValueType::Object),
            ComponentSchema::new("core:inventory")
                .field("stacks", ComponentValueType::Object)
                .field("instances", ComponentValueType::Object)
                .field("containers", ComponentValueType::Object)
                .field("limits", ComponentValueType::Object)
                .field("owner", ComponentValueType::String)
                .field("used_weight", ComponentValueType::Number)
                .field("used_volume", ComponentValueType::Number),
            ComponentSchema::new("core:equipment")
                .field("slots", ComponentValueType::Array)
                .field("equipped", ComponentValueType::Object)
                .field("slot_groups", ComponentValueType::Object)
                .field("durability", ComponentValueType::Object),
            ComponentSchema::new("core:abilities")
                .field("known", ComponentValueType::Array)
                .field("cooldowns", ComponentValueType::Object)
                .field("charges", ComponentValueType::Object),
            ComponentSchema::new("core:status_effects")
                .field("active", ComponentValueType::Object)
                .field("immunities", ComponentValueType::Array)
                .field("status_resistance", ComponentValueType::Object)
                .field("tag_resistance", ComponentValueType::Object),
            ComponentSchema::new("core:progression")
                .field("level", ComponentValueType::Integer)
                .field("xp", ComponentValueType::Integer)
                .field("skill_points", ComponentValueType::Integer)
                .field("classes", ComponentValueType::Object)
                .field("reputation", ComponentValueType::Object)
                .field("milestones", ComponentValueType::Array)
                .field("story_flags", ComponentValueType::Array)
                .field("skill_uses", ComponentValueType::Object),
            ComponentSchema::new("core:faction")
                .field("definitions", ComponentValueType::Object)
                .field("reputation", ComponentValueType::Object)
                .field("memberships", ComponentValueType::Object)
                .field("relations", ComponentValueType::Object),
            ComponentSchema::new("core:dialogue_state")
                .field("session_id", ComponentValueType::String)
                .field("graph_id", ComponentValueType::String)
                .field("node_id", ComponentValueType::String)
                .field("history", ComponentValueType::Array)
                .field("finished", ComponentValueType::Boolean)
                .field("skill_checks", ComponentValueType::Object),
            ComponentSchema::new("core:quest_log")
                .field("definitions", ComponentValueType::Object)
                .field("states", ComponentValueType::Object),
            ComponentSchema::new("core:position")
                .field("region_id", ComponentValueType::String)
                .field("x", ComponentValueType::Number)
                .field("y", ComponentValueType::Number)
                .field("grid", ComponentValueType::Object),
            ComponentSchema::new("core:ai_behavior")
                .field("behavior_id", ComponentValueType::String)
                .field("state", ComponentValueType::Object)
                .field("target_id", ComponentValueType::String),
            ComponentSchema::new("core:vendor")
                .field("vendor_id", ComponentValueType::String)
                .field("name_key", ComponentValueType::String)
                .field("currency_id", ComponentValueType::String)
                .field("stock", ComponentValueType::Object)
                .field("buy_prices", ComponentValueType::Object)
                .field("sell_prices", ComponentValueType::Object)
                .field("restock", ComponentValueType::Object),
        ];
        for schema in schemas {
            // These are extensible data contracts. Optional packages own behavior
            // and may add fields without changing the mandatory core schema.
            registry
                .schemas
                .insert(schema.id.clone(), schema.allow_additional_properties(true));
        }
        registry
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    pub(crate) fn validate(&self, id: &str, value: &Value) -> Result<(), EngineError> {
        self.schemas
            .get(id)
            .ok_or_else(|| {
                EngineError::validation(
                    "UNKNOWN_COMPONENT",
                    format!("component {id} has not been registered"),
                )
            })?
            .validate(value)
    }
}

pub struct ComponentRegistryMut<'a> {
    pub(crate) registry: &'a mut ComponentRegistry,
}

impl ComponentRegistryMut<'_> {
    pub fn define(&mut self, schema: ComponentSchema) -> Result<(), EngineError> {
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "component schemas cannot be registered after engine boot",
            ));
        }
        if schema.id.trim().is_empty() {
            return Err(EngineError::validation(
                "COMPONENT_SCHEMA_ID_INVALID",
                "component schema IDs cannot be empty",
            ));
        }
        if self.registry.schemas.contains_key(&schema.id) {
            return Err(EngineError::validation(
                "COMPONENT_SCHEMA_DUPLICATE",
                format!("component schema {} is already registered", schema.id),
            ));
        }
        self.registry.schemas.insert(schema.id.clone(), schema);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn component_schema_checks_required_fields_types_and_unknown_fields() {
        let schema = ComponentSchema::new("game:identity")
            .requiring("name")
            .field("name", ComponentValueType::String)
            .field("level", ComponentValueType::Integer)
            .allow_additional_properties(false);
        schema
            .validate(&json!({"name":"Hero", "level": 3}))
            .unwrap();
        assert_eq!(
            schema.validate(&json!({"level": 3})).unwrap_err().code(),
            "COMPONENT_FIELD_REQUIRED"
        );
        assert_eq!(
            schema.validate(&json!({"name": 3})).unwrap_err().code(),
            "COMPONENT_FIELD_TYPE_INVALID"
        );
        assert_eq!(
            schema
                .validate(&json!({"name":"Hero", "extra": true}))
                .unwrap_err()
                .code(),
            "COMPONENT_FIELD_UNKNOWN"
        );
    }

    #[test]
    fn component_registry_rejects_duplicate_and_frozen_registration() {
        let mut registry = ComponentRegistry::with_builtins();
        let mut registration = ComponentRegistryMut {
            registry: &mut registry,
        };
        assert_eq!(
            registration
                .define(ComponentSchema::new("core:identity"))
                .unwrap_err()
                .code(),
            "COMPONENT_SCHEMA_DUPLICATE"
        );
        registry.freeze();
        let mut registration = ComponentRegistryMut {
            registry: &mut registry,
        };
        assert_eq!(
            registration
                .define(ComponentSchema::new("game:crafting"))
                .unwrap_err()
                .code(),
            "REGISTRY_FROZEN"
        );
    }

    #[test]
    fn built_in_component_families_are_registered() {
        let registry = ComponentRegistry::with_builtins();
        for id in [
            "core:identity",
            "core:stats",
            "core:health",
            "core:resources",
            "core:inventory",
            "core:equipment",
            "core:abilities",
            "core:status_effects",
            "core:progression",
            "core:faction",
            "core:dialogue_state",
            "core:quest_log",
            "core:position",
            "core:ai_behavior",
            "core:vendor",
        ] {
            registry.validate(id, &serde_json::json!({})).unwrap();
        }
        assert_eq!(
            registry
                .validate("core:unknown", &serde_json::json!({}))
                .unwrap_err()
                .code(),
            "UNKNOWN_COMPONENT"
        );
        assert_eq!(
            registry
                .validate("core:health", &serde_json::json!({"current":"full"}))
                .unwrap_err()
                .code(),
            "COMPONENT_FIELD_TYPE_INVALID"
        );
    }
}
