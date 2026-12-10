use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::component::ComponentRegistry;
use crate::engine::EngineError;
use crate::patch::{StatePatch, escape_pointer_segment};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct EntityId(String);

impl EntityId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn try_new(id: impl Into<String>) -> Result<Self, EngineError> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(EngineError::validation(
                "ENTITY_ID_INVALID",
                "entity ID cannot be empty",
            ));
        }
        Ok(Self(id))
    }
}

impl std::fmt::Display for EntityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    id: EntityId,
    tags: Vec<String>,
    components: BTreeMap<String, Value>,
    metadata: Value,
}

impl Entity {
    pub fn new(id: EntityId) -> Self {
        Self {
            id,
            tags: Vec::new(),
            components: BTreeMap::new(),
            metadata: json!({}),
        }
    }

    pub fn id(&self) -> &EntityId {
        &self.id
    }

    pub fn component(&self, id: &str) -> Option<&Value> {
        self.components.get(id)
    }

    pub(crate) fn components(&self) -> &BTreeMap<String, Value> {
        &self.components
    }

    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|existing| existing == tag)
    }

    pub fn metadata(&self) -> &Value {
        &self.metadata
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.add_tag(tag);
        self
    }

    pub fn add_tag(&mut self, tag: impl Into<String>) {
        let tag = tag.into();
        if !self.tags.contains(&tag) {
            self.tags.push(tag);
            self.tags.sort();
        }
    }

    pub fn remove_tag(&mut self, tag: &str) -> bool {
        let Some(index) = self.tags.iter().position(|existing| existing == tag) else {
            return false;
        };
        self.tags.remove(index);
        true
    }

    pub fn set_metadata(&mut self, metadata: Value) {
        self.metadata = metadata;
    }

    fn set_component(&mut self, id: impl Into<String>, value: Value) {
        self.components.insert(id.into(), value);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct EntityRegistry {
    entities: BTreeMap<EntityId, Entity>,
}

impl EntityRegistry {
    pub(crate) fn get(&self, id: &EntityId) -> Option<&Entity> {
        self.entities.get(id)
    }

    pub(crate) fn restore(entities: BTreeMap<EntityId, Entity>) -> Self {
        Self { entities }
    }

    pub(crate) fn entries(&self) -> BTreeMap<EntityId, Entity> {
        self.entities.clone()
    }

    pub(crate) fn contains(&self, id: &EntityId) -> bool {
        self.entities.contains_key(id)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Entity> {
        self.entities.values()
    }

    pub(crate) fn validate_components(
        &self,
        schemas: &ComponentRegistry,
    ) -> Result<(), EngineError> {
        for entity in self.entities.values() {
            if entity.id.as_str().trim().is_empty() {
                return Err(EngineError::validation(
                    "SAVE_ENTITY_ID_INVALID",
                    "snapshot contains an empty entity ID",
                ));
            }
            for (component_id, value) in entity.components() {
                schemas.validate(component_id, value)?;
            }
        }
        Ok(())
    }
}

pub struct EntityRegistryRef<'a> {
    pub(crate) registry: &'a EntityRegistry,
}

impl EntityRegistryRef<'_> {
    pub fn get(&self, id: &EntityId) -> Option<&Entity> {
        self.registry.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entity> {
        self.registry.entities.values()
    }

    pub fn with_tag(&self, tag: &str) -> impl Iterator<Item = &Entity> {
        self.iter().filter(move |entity| entity.has_tag(tag))
    }

    pub fn with_component(&self, component_id: &str) -> impl Iterator<Item = &Entity> {
        self.iter()
            .filter(move |entity| entity.component(component_id).is_some())
    }
}

pub struct EntityRegistryMut<'a> {
    pub(crate) registry: &'a mut EntityRegistry,
    pub(crate) components: &'a ComponentRegistry,
    pub(crate) patches: &'a mut Vec<StatePatch>,
}

impl EntityRegistryMut<'_> {
    pub fn create_with_component(
        &mut self,
        id: EntityId,
        component_id: &str,
        component: Value,
    ) -> Result<EntityId, EngineError> {
        if id.as_str().trim().is_empty() {
            return Err(EngineError::validation(
                "ENTITY_ID_INVALID",
                "entity ID cannot be empty",
            ));
        }
        if self.registry.contains(&id) {
            return Err(EngineError::validation(
                "ENTITY_ID_DUPLICATE",
                format!("entity {id} already exists"),
            ));
        }
        self.components.validate(component_id, &component)?;

        let mut entity = Entity::new(id.clone());
        entity.set_component(component_id, component);
        let value = serde_json::to_value(&entity)
            .map_err(|error| EngineError::internal("ENTITY_SERIALIZE_FAILED", error.to_string()))?;

        self.registry.entities.insert(id.clone(), entity);
        self.patches.push(StatePatch::add(
            format!("/entities/{}", escape_pointer_segment(id.as_str())),
            value,
        ));

        Ok(id)
    }

    pub fn create(&mut self, id: EntityId) -> Result<EntityId, EngineError> {
        if id.as_str().trim().is_empty() {
            return Err(EngineError::validation(
                "ENTITY_ID_INVALID",
                "entity ID cannot be empty",
            ));
        }
        if self.registry.contains(&id) {
            return Err(EngineError::validation(
                "ENTITY_ID_DUPLICATE",
                format!("entity {id} already exists"),
            ));
        }
        let entity = Entity::new(id.clone());
        let value = serde_json::to_value(&entity)
            .map_err(|error| EngineError::internal("ENTITY_SERIALIZE_FAILED", error.to_string()))?;
        self.registry.entities.insert(id.clone(), entity);
        self.patches.push(StatePatch::add(
            format!("/entities/{}", escape_pointer_segment(id.as_str())),
            value,
        ));
        Ok(id)
    }

    pub fn remove(&mut self, id: &EntityId) -> Result<Entity, EngineError> {
        let entity = self.registry.entities.remove(id).ok_or_else(|| {
            EngineError::validation("ENTITY_UNKNOWN", format!("entity {id} does not exist"))
        })?;
        let value = serde_json::to_value(&entity)
            .map_err(|error| EngineError::internal("ENTITY_SERIALIZE_FAILED", error.to_string()))?;
        self.patches.push(StatePatch::remove(
            format!("/entities/{}", escape_pointer_segment(id.as_str())),
            value,
        ));
        Ok(entity)
    }

    pub fn add_tag(
        &mut self,
        entity_id: &EntityId,
        tag: impl Into<String>,
    ) -> Result<(), EngineError> {
        let tag = tag.into();
        if tag.trim().is_empty() {
            return Err(EngineError::validation(
                "ENTITY_TAG_INVALID",
                "entity tags cannot be empty",
            ));
        }
        let entity = self.registry.entities.get_mut(entity_id).ok_or_else(|| {
            EngineError::validation(
                "ENTITY_UNKNOWN",
                format!("entity {entity_id} does not exist"),
            )
        })?;
        let previous = entity.tags.clone();
        entity.add_tag(tag);
        if entity.tags != previous {
            self.patches.push(StatePatch::replace(
                format!(
                    "/entities/{}/tags",
                    escape_pointer_segment(entity_id.as_str())
                ),
                serde_json::to_value(&entity.tags).expect("string tags serialize"),
                Some(serde_json::to_value(previous).expect("string tags serialize")),
            ));
        }
        Ok(())
    }

    pub fn remove_tag(&mut self, entity_id: &EntityId, tag: &str) -> Result<bool, EngineError> {
        let entity = self.registry.entities.get_mut(entity_id).ok_or_else(|| {
            EngineError::validation(
                "ENTITY_UNKNOWN",
                format!("entity {entity_id} does not exist"),
            )
        })?;
        let previous = entity.tags.clone();
        let removed = entity.remove_tag(tag);
        if removed {
            self.patches.push(StatePatch::replace(
                format!(
                    "/entities/{}/tags",
                    escape_pointer_segment(entity_id.as_str())
                ),
                serde_json::to_value(&entity.tags).expect("string tags serialize"),
                Some(serde_json::to_value(previous).expect("string tags serialize")),
            ));
        }
        Ok(removed)
    }

    pub fn set_metadata(
        &mut self,
        entity_id: &EntityId,
        metadata: Value,
    ) -> Result<(), EngineError> {
        let entity = self.registry.entities.get_mut(entity_id).ok_or_else(|| {
            EngineError::validation(
                "ENTITY_UNKNOWN",
                format!("entity {entity_id} does not exist"),
            )
        })?;
        let previous = entity.metadata.clone();
        entity.set_metadata(metadata.clone());
        self.patches.push(StatePatch::replace(
            format!(
                "/entities/{}/metadata",
                escape_pointer_segment(entity_id.as_str())
            ),
            metadata,
            Some(previous),
        ));
        Ok(())
    }

    pub fn remove_component(
        &mut self,
        entity_id: &EntityId,
        component_id: &str,
    ) -> Result<bool, EngineError> {
        let entity = self.registry.entities.get_mut(entity_id).ok_or_else(|| {
            EngineError::validation(
                "ENTITY_UNKNOWN",
                format!("entity {entity_id} does not exist"),
            )
        })?;
        let Some(previous) = entity.components.remove(component_id) else {
            return Ok(false);
        };
        self.patches.push(StatePatch::remove(
            format!(
                "/entities/{}/components/{}",
                escape_pointer_segment(entity_id.as_str()),
                escape_pointer_segment(component_id)
            ),
            previous,
        ));
        Ok(true)
    }

    pub fn set_component(
        &mut self,
        entity_id: &EntityId,
        component_id: &str,
        component: Value,
    ) -> Result<(), EngineError> {
        self.components.validate(component_id, &component)?;

        let entity = self.registry.entities.get_mut(entity_id).ok_or_else(|| {
            EngineError::validation(
                "ENTITY_UNKNOWN",
                format!("entity {entity_id} does not exist"),
            )
        })?;
        let previous = entity.component(component_id).cloned();
        entity.set_component(component_id, component.clone());
        let path = format!(
            "/entities/{}/components/{}",
            escape_pointer_segment(entity_id.as_str()),
            escape_pointer_segment(component_id)
        );
        match previous {
            Some(previous) => {
                self.patches
                    .push(StatePatch::replace(path, component, Some(previous)))
            }
            None => self.patches.push(StatePatch::add(path, component)),
        }
        Ok(())
    }
}
