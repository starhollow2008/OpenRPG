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

#[derive(Default)]
pub(crate) struct ComponentRegistry {
    schemas: BTreeMap<String, ComponentSchema>,
}

impl ComponentRegistry {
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
    pub fn define(&mut self, schema: ComponentSchema) {
        self.registry.schemas.insert(schema.id.clone(), schema);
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
}
