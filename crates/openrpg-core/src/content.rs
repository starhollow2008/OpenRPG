use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;
use crate::namespaced_id::NamespacedId;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContentEntry {
    kind: String,
    id: String,
    data: Value,
}

impl ContentEntry {
    pub fn new(kind: impl Into<String>, id: impl Into<String>, data: Value) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            data,
        }
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn data(&self) -> &Value {
        &self.data
    }

    pub fn validate_shape(&self) -> Result<(), EngineError> {
        if self.kind.trim().is_empty() {
            return Err(EngineError::validation(
                "CONTENT_KIND_EMPTY",
                "content kind cannot be empty",
            ));
        }
        NamespacedId::parse(self.id.clone())?;
        if !self.data.is_object() {
            return Err(EngineError::validation(
                "CONTENT_DATA_NOT_OBJECT",
                format!("content {} data must be a JSON object", self.id),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContentPack {
    entries: Vec<ContentEntry>,
}

impl ContentPack {
    pub fn new(entries: Vec<ContentEntry>) -> Self {
        Self { entries }
    }

    pub fn from_json_str(input: &str) -> Result<Self, EngineError> {
        serde_json::from_str(input).map_err(|error| {
            EngineError::validation(
                "CONTENT_JSON_INVALID",
                format!("invalid content JSON: {error}"),
            )
        })
    }

    pub fn from_toml_str(input: &str) -> Result<Self, EngineError> {
        toml::from_str(input).map_err(|error| {
            EngineError::validation(
                "CONTENT_TOML_INVALID",
                format!("invalid content TOML: {error}"),
            )
        })
    }

    pub fn from_yaml_str(input: &str) -> Result<Self, EngineError> {
        serde_yaml::from_str(input).map_err(|error| {
            EngineError::validation(
                "CONTENT_YAML_INVALID",
                format!("invalid content YAML: {error}"),
            )
        })
    }

    pub fn from_str(input: &str, format: ContentFormat) -> Result<Self, EngineError> {
        match format {
            ContentFormat::Json => Self::from_json_str(input),
            ContentFormat::Toml => Self::from_toml_str(input),
            ContentFormat::Yaml => Self::from_yaml_str(input),
        }
    }

    pub fn entries(&self) -> &[ContentEntry] {
        &self.entries
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentFormat {
    Json,
    Toml,
    Yaml,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ContentRegistry {
    entries: BTreeMap<String, ContentEntry>,
}

impl ContentRegistry {
    pub(crate) fn restore(entries: BTreeMap<String, ContentEntry>) -> Self {
        Self { entries }
    }

    pub(crate) fn entries(&self) -> BTreeMap<String, ContentEntry> {
        self.entries.clone()
    }

    pub(crate) fn get(&self, id: &str) -> Option<&ContentEntry> {
        self.entries.get(id)
    }

    pub(crate) fn ids_for_kind(&self, kind: &str) -> Vec<&str> {
        self.entries
            .values()
            .filter(|entry| entry.kind() == kind)
            .map(ContentEntry::id)
            .collect()
    }

    pub(crate) fn insert(
        &mut self,
        entry: ContentEntry,
        types: &ContentTypeRegistry,
    ) -> Result<(), EngineError> {
        entry.validate_shape()?;
        types.validate(&entry)?;
        let id = NamespacedId::parse(entry.id())?;
        let key = id.as_str().to_string();

        if self.entries.contains_key(&key) {
            return Err(EngineError::validation(
                "CONTENT_ID_DUPLICATE",
                format!("content id {key} is already registered"),
            ));
        }

        self.entries.insert(key, entry);
        Ok(())
    }

    pub(crate) fn load_pack(
        &mut self,
        pack: ContentPack,
        types: &ContentTypeRegistry,
    ) -> Result<(), EngineError> {
        let mut next = self.clone();
        for entry in pack.entries {
            next.insert(entry, types)?;
        }
        *self = next;
        Ok(())
    }
}

pub struct ContentRegistryRef<'a> {
    pub(crate) registry: &'a ContentRegistry,
}

impl ContentRegistryRef<'_> {
    pub fn get(&self, id: &str) -> Option<&ContentEntry> {
        self.registry.get(id)
    }

    pub fn ids_for_kind(&self, kind: &str) -> Vec<&str> {
        self.registry.ids_for_kind(kind)
    }
}

pub struct ContentRegistryMut<'a> {
    pub(crate) registry: &'a mut ContentRegistry,
    pub(crate) types: &'a ContentTypeRegistry,
}

impl ContentRegistryMut<'_> {
    pub fn insert(&mut self, entry: ContentEntry) -> Result<(), EngineError> {
        self.registry.insert(entry, self.types)
    }

    pub fn load_pack(&mut self, pack: ContentPack) -> Result<(), EngineError> {
        self.registry.load_pack(pack, self.types)
    }
}

type ContentValidator = Arc<dyn Fn(&ContentEntry) -> Result<(), EngineError> + Send + Sync>;

#[derive(Default)]
pub(crate) struct ContentTypeRegistry {
    validators: BTreeMap<String, ContentValidator>,
}

impl ContentTypeRegistry {
    fn validate(&self, entry: &ContentEntry) -> Result<(), EngineError> {
        if let Some(validator) = self.validators.get(entry.kind()) {
            validator(entry)?;
        }
        Ok(())
    }
}

pub struct ContentTypeRegistryMut<'a> {
    pub(crate) registry: &'a mut ContentTypeRegistry,
}

impl ContentTypeRegistryMut<'_> {
    pub fn register(
        &mut self,
        kind: impl Into<String>,
        validator: impl Fn(&ContentEntry) -> Result<(), EngineError> + Send + Sync + 'static,
    ) -> Result<(), EngineError> {
        let kind = kind.into();
        if kind.trim().is_empty() {
            return Err(EngineError::validation(
                "CONTENT_TYPE_INVALID",
                "content type name cannot be empty",
            ));
        }
        if self.registry.validators.contains_key(&kind) {
            return Err(EngineError::validation(
                "CONTENT_TYPE_DUPLICATE",
                format!("content type {kind} is already registered"),
            ));
        }
        self.registry.validators.insert(kind, Arc::new(validator));
        Ok(())
    }
}
