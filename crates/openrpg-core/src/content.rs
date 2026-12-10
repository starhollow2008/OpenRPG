use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;
use crate::namespaced_id::NamespacedId;

const MAX_CONTENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONTENT_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CONTENT_ENTRIES: usize = 100_000;
const MAX_CONTENT_DEPTH: usize = 64;
const MAX_CONTENT_COLLECTION_ITEMS: usize = 10_000;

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
        check_input_size(input)?;
        let pack: Self = serde_json::from_str(input).map_err(|error| {
            EngineError::validation(
                "CONTENT_JSON_INVALID",
                format!("invalid content JSON: {error}"),
            )
        })?;
        pack.validate_limits()?;
        Ok(pack)
    }

    pub fn from_toml_str(input: &str) -> Result<Self, EngineError> {
        check_input_size(input)?;
        let pack: Self = toml::from_str(input).map_err(|error| {
            EngineError::validation(
                "CONTENT_TOML_INVALID",
                format!("invalid content TOML: {error}"),
            )
        })?;
        pack.validate_limits()?;
        Ok(pack)
    }

    pub fn from_yaml_str(input: &str) -> Result<Self, EngineError> {
        check_input_size(input)?;
        let pack: Self = serde_yaml::from_str(input).map_err(|error| {
            EngineError::validation(
                "CONTENT_YAML_INVALID",
                format!("invalid content YAML: {error}"),
            )
        })?;
        pack.validate_limits()?;
        Ok(pack)
    }

    pub fn from_str(input: &str, format: ContentFormat) -> Result<Self, EngineError> {
        match format {
            ContentFormat::Json => Self::from_json_str(input),
            ContentFormat::Toml => Self::from_toml_str(input),
            ContentFormat::Yaml => Self::from_yaml_str(input),
        }
    }

    /// Loads supported content files in stable path order from a directory tree.
    pub fn from_directory(
        root: impl AsRef<std::path::Path>,
        formats: &[ContentFormat],
    ) -> Result<Self, EngineError> {
        let root = root.as_ref();
        if formats.is_empty() {
            return Err(EngineError::validation(
                "CONTENT_FORMATS_EMPTY",
                "at least one content format must be enabled",
            ));
        }
        let mut paths = Vec::new();
        collect_content_files(root, &mut paths, 0)?;
        paths.sort();

        let mut entries = Vec::new();
        let mut total_bytes = 0_u64;
        for path in paths {
            let Some(format) = format_for_path(&path, formats) else {
                continue;
            };
            let metadata = std::fs::metadata(&path).map_err(|error| {
                EngineError::validation(
                    "CONTENT_FILE_READ_FAILED",
                    format!(
                        "{}: could not inspect content file: {error}",
                        path.display()
                    ),
                )
            })?;
            if metadata.len() > MAX_CONTENT_BYTES as u64 {
                return Err(EngineError::validation(
                    "CONTENT_SIZE_LIMIT_EXCEEDED",
                    format!(
                        "{}: content file exceeds {MAX_CONTENT_BYTES} bytes",
                        path.display()
                    ),
                ));
            }
            total_bytes = total_bytes.saturating_add(metadata.len());
            if total_bytes > MAX_CONTENT_TOTAL_BYTES {
                return Err(EngineError::validation(
                    "CONTENT_TOTAL_SIZE_LIMIT_EXCEEDED",
                    format!("content directory exceeds {MAX_CONTENT_TOTAL_BYTES} total bytes"),
                ));
            }
            let input = std::fs::read_to_string(&path).map_err(|error| {
                EngineError::validation(
                    "CONTENT_FILE_READ_FAILED",
                    format!("{}: could not read content file: {error}", path.display()),
                )
            })?;
            let pack = Self::from_str(&input, format).map_err(|error| {
                EngineError::validation(
                    error.code(),
                    format!("{}: {}", path.display(), error.message()),
                )
            })?;
            entries.extend(pack.entries);
            if entries.len() > MAX_CONTENT_ENTRIES {
                return Err(EngineError::validation(
                    "CONTENT_ENTRY_LIMIT_EXCEEDED",
                    format!("content directory exceeds {MAX_CONTENT_ENTRIES} entries"),
                ));
            }
        }
        let pack = Self::new(entries);
        pack.validate_limits()?;
        Ok(pack)
    }

    pub fn entries(&self) -> &[ContentEntry] {
        &self.entries
    }

    /// Checks pack-wide resource limits and entry shape before the pack is loaded.
    pub fn validate_limits(&self) -> Result<(), EngineError> {
        if self.entries.len() > MAX_CONTENT_ENTRIES {
            return Err(EngineError::validation(
                "CONTENT_ENTRY_LIMIT_EXCEEDED",
                format!(
                    "content pack has {} entries; limit is {MAX_CONTENT_ENTRIES}",
                    self.entries.len()
                ),
            ));
        }
        for entry in &self.entries {
            entry.validate_shape()?;
            validate_value_limits(entry.data(), entry.id(), 0)?;
        }
        Ok(())
    }
}

fn collect_content_files(
    directory: &std::path::Path,
    paths: &mut Vec<std::path::PathBuf>,
    depth: usize,
) -> Result<(), EngineError> {
    if depth > MAX_CONTENT_DEPTH {
        return Err(EngineError::validation(
            "CONTENT_DEPTH_LIMIT_EXCEEDED",
            format!("content directory exceeds maximum nesting depth {MAX_CONTENT_DEPTH}"),
        ));
    }
    let entries = std::fs::read_dir(directory).map_err(|error| {
        EngineError::validation(
            "CONTENT_ROOT_READ_FAILED",
            format!(
                "{}: could not read content root: {error}",
                directory.display()
            ),
        )
    })?;
    let mut children = entries
        .map(|entry| {
            entry.map(|entry| entry.path()).map_err(|error| {
                EngineError::validation(
                    "CONTENT_FILE_READ_FAILED",
                    format!("{}: {error}", directory.display()),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    children.sort();
    for path in children {
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            EngineError::validation(
                "CONTENT_FILE_READ_FAILED",
                format!(
                    "{}: could not inspect content path: {error}",
                    path.display()
                ),
            )
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_content_files(&path, paths, depth + 1)?;
        } else if metadata.is_file() {
            paths.push(path);
            if paths.len() > MAX_CONTENT_ENTRIES {
                return Err(EngineError::validation(
                    "CONTENT_FILE_COUNT_LIMIT_EXCEEDED",
                    format!("content directory contains more than {MAX_CONTENT_ENTRIES} files"),
                ));
            }
        }
    }
    Ok(())
}

fn format_for_path(path: &std::path::Path, formats: &[ContentFormat]) -> Option<ContentFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let format = match extension.as_str() {
        "json" => ContentFormat::Json,
        "toml" => ContentFormat::Toml,
        "yaml" | "yml" => ContentFormat::Yaml,
        _ => return None,
    };
    formats.contains(&format).then_some(format)
}

fn check_input_size(input: &str) -> Result<(), EngineError> {
    if input.len() > MAX_CONTENT_BYTES {
        return Err(EngineError::validation(
            "CONTENT_SIZE_LIMIT_EXCEEDED",
            format!(
                "content input is {} bytes; limit is {MAX_CONTENT_BYTES}",
                input.len()
            ),
        ));
    }
    Ok(())
}

fn validate_value_limits(value: &Value, owner: &str, depth: usize) -> Result<(), EngineError> {
    if depth > MAX_CONTENT_DEPTH {
        return Err(EngineError::validation(
            "CONTENT_DEPTH_LIMIT_EXCEEDED",
            format!("content entry {owner} exceeds maximum nesting depth {MAX_CONTENT_DEPTH}"),
        ));
    }
    match value {
        Value::Object(values) if values.len() > MAX_CONTENT_COLLECTION_ITEMS => {
            return Err(EngineError::validation(
                "CONTENT_COLLECTION_LIMIT_EXCEEDED",
                format!(
                    "content entry {owner} contains an object larger than {MAX_CONTENT_COLLECTION_ITEMS} fields"
                ),
            ));
        }
        Value::Array(values) if values.len() > MAX_CONTENT_COLLECTION_ITEMS => {
            return Err(EngineError::validation(
                "CONTENT_COLLECTION_LIMIT_EXCEEDED",
                format!(
                    "content entry {owner} contains an array larger than {MAX_CONTENT_COLLECTION_ITEMS} items"
                ),
            ));
        }
        Value::Object(values) => {
            for child in values.values() {
                validate_value_limits(child, owner, depth + 1)?;
            }
        }
        Value::Array(values) => {
            for child in values {
                validate_value_limits(child, owner, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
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
    #[serde(default)]
    frozen: bool,
}

impl ContentRegistry {
    pub(crate) fn restore(entries: BTreeMap<String, ContentEntry>) -> Self {
        Self {
            entries,
            frozen: false,
        }
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    pub(crate) fn validate_all(
        &self,
        types: &ContentTypeRegistry,
        strict: bool,
    ) -> Result<(), EngineError> {
        for (id, entry) in &self.entries {
            if id != entry.id() {
                return Err(EngineError::validation(
                    "SAVE_CONTENT_ID_MISMATCH",
                    format!(
                        "content registry key {id} does not match entry ID {}",
                        entry.id()
                    ),
                ));
            }
            entry.validate_shape()?;
            NamespacedId::parse(entry.id().to_owned())?;
            types.validate(entry, strict)?;
        }
        Ok(())
    }

    pub(crate) fn entries(&self) -> BTreeMap<String, ContentEntry> {
        self.entries.clone()
    }

    pub(crate) fn get(&self, id: &str) -> Option<&ContentEntry> {
        self.entries.get(id)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &ContentEntry> {
        self.entries.values()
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
        strict: bool,
    ) -> Result<(), EngineError> {
        if self.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "content cannot be changed after engine boot",
            ));
        }
        entry.validate_shape()?;
        types.validate(&entry, strict)?;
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
        strict: bool,
    ) -> Result<(), EngineError> {
        pack.validate_limits()?;
        let mut next = self.clone();
        for entry in pack.entries {
            next.insert(entry, types, strict)?;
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
    pub(crate) strict: bool,
}

impl ContentRegistryMut<'_> {
    pub fn insert(&mut self, entry: ContentEntry) -> Result<(), EngineError> {
        self.registry.insert(entry, self.types, self.strict)
    }

    pub fn load_pack(&mut self, pack: ContentPack) -> Result<(), EngineError> {
        self.registry.load_pack(pack, self.types, self.strict)
    }
}

type ContentValidator = Arc<dyn Fn(&ContentEntry) -> Result<(), EngineError> + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct ContentTypeRegistry {
    validators: BTreeMap<String, ContentValidator>,
    builtin_types: BTreeSet<String>,
    frozen: bool,
}

impl ContentTypeRegistry {
    pub(crate) fn with_builtins() -> Self {
        let mut registry = Self::default();
        for kind in [
            "item",
            "equipment",
            "ability",
            "quest",
            "dialogue",
            "loot_table",
            "encounter",
            "faction",
            "vendor",
            "status_effect",
            "effect",
            "character",
        ] {
            registry.builtin_types.insert(kind.to_owned());
            registry.validators.insert(
                kind.to_owned(),
                Arc::new(|entry| {
                    if entry.data().is_object() {
                        Ok(())
                    } else {
                        Err(EngineError::validation(
                            "CONTENT_DATA_OBJECT_REQUIRED",
                            format!("{} content data must be a JSON object", entry.kind()),
                        ))
                    }
                }),
            );
        }
        registry
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }
}

impl ContentTypeRegistry {
    fn validate(&self, entry: &ContentEntry, strict: bool) -> Result<(), EngineError> {
        let Some(validator) = self.validators.get(entry.kind()) else {
            return if strict {
                Err(EngineError::validation(
                    "CONTENT_TYPE_UNKNOWN",
                    format!("content kind {} has no registered schema", entry.kind()),
                ))
            } else {
                Ok(())
            };
        };
        validator(entry)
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
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "content types cannot be registered after engine boot",
            ));
        }
        if kind.trim().is_empty() {
            return Err(EngineError::validation(
                "CONTENT_TYPE_INVALID",
                "content type name cannot be empty",
            ));
        }
        if self.registry.validators.contains_key(&kind)
            && !self.registry.builtin_types.remove(&kind)
        {
            return Err(EngineError::validation(
                "CONTENT_TYPE_DUPLICATE",
                format!("content type {kind} is already registered"),
            ));
        }
        self.registry.validators.insert(kind, Arc::new(validator));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pack_limits_apply_to_programmatically_created_packs() {
        let pack = ContentPack::new(vec![ContentEntry::new(
            "item",
            "game:deep",
            json!({"nested": {"value": true}}),
        )]);
        pack.validate_limits().unwrap();
    }

    #[test]
    fn rejects_inputs_over_the_byte_limit_before_parsing() {
        let input = " ".repeat(MAX_CONTENT_BYTES + 1);
        assert_eq!(
            ContentPack::from_json_str(&input).unwrap_err().code(),
            "CONTENT_SIZE_LIMIT_EXCEEDED"
        );
    }

    #[test]
    fn rejects_excessive_entry_nesting() {
        let mut value = json!(null);
        for _ in 0..=MAX_CONTENT_DEPTH {
            value = json!({"nested": value});
        }
        let pack = ContentPack::new(vec![ContentEntry::new("item", "game:deep", value)]);
        assert_eq!(
            pack.validate_limits().unwrap_err().code(),
            "CONTENT_DEPTH_LIMIT_EXCEEDED"
        );
    }

    #[test]
    fn directory_loading_is_sorted_and_reports_source_paths() {
        let root =
            std::env::temp_dir().join(format!("openrpg-content-loader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("b.json"),
            r#"{"entries":[{"kind":"item","id":"game:b","data":{}}]}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("a.json"),
            r#"{"entries":[{"kind":"item","id":"game:a","data":{}}]}"#,
        )
        .unwrap();

        let pack = ContentPack::from_directory(&root, &[ContentFormat::Json]).unwrap();
        assert_eq!(pack.entries()[0].id(), "game:a");
        assert_eq!(pack.entries()[1].id(), "game:b");

        std::fs::write(root.join("c.json"), "not json").unwrap();
        let error = ContentPack::from_directory(&root, &[ContentFormat::Json]).unwrap_err();
        assert!(error.message().contains("c.json"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
