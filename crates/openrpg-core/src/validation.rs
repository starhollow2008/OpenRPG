use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{
    content::{ContentEntry, ContentPack},
    engine::EngineError,
    namespaced_id::NamespacedId,
};

#[derive(Clone, Debug, Default)]
pub struct ValidationOptions {
    pub strict: bool,
    pub known_tags: BTreeSet<String>,
    pub known_stats: BTreeSet<String>,
    pub known_resources: BTreeSet<String>,
    pub known_damage_types: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ValidationReport {
    pub checked_entries: usize,
    pub warnings: Vec<String>,
}

pub fn validate_pack(
    pack: &ContentPack,
    existing: &[ContentEntry],
    options: &ValidationOptions,
) -> Result<ValidationReport, EngineError> {
    let mut ids = BTreeMap::<String, &ContentEntry>::new();
    for entry in existing.iter().chain(pack.entries()) {
        entry.validate_shape()?;
        if ids.insert(entry.id().to_owned(), entry).is_some() {
            return Err(EngineError::validation(
                "CONTENT_ID_DUPLICATE",
                format!("content id {} is defined more than once", entry.id()),
            ));
        }
    }
    for entry in pack.entries() {
        validate_references(entry, &ids)?;
        if options.strict {
            validate_known_values(entry.data(), options, entry.id())?;
        }
    }
    Ok(ValidationReport {
        checked_entries: pack.entries().len(),
        warnings: Vec::new(),
    })
}

fn validate_references(
    entry: &ContentEntry,
    all: &BTreeMap<String, &ContentEntry>,
) -> Result<(), EngineError> {
    fn walk(
        value: &Value,
        path: &str,
        all: &BTreeMap<String, &ContentEntry>,
        owner: &str,
    ) -> Result<(), EngineError> {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    let child_path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    if key.ends_with("_ref") || key == "content_ref" {
                        if let Some(id) = child.as_str() {
                            check_ref(id, &child_path, all, owner)?;
                        }
                    } else if key.ends_with("_refs")
                        && let Some(values) = child.as_array()
                    {
                        for (index, id) in values.iter().enumerate() {
                            if let Some(id) = id.as_str() {
                                check_ref(id, &format!("{child_path}[{index}]"), all, owner)?;
                            }
                        }
                    }
                    walk(child, &child_path, all, owner)?;
                }
            }
            Value::Array(values) => {
                for (index, child) in values.iter().enumerate() {
                    walk(child, &format!("{path}[{index}]"), all, owner)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(entry.data(), "data", all, entry.id())
}

fn check_ref(
    id: &str,
    path: &str,
    all: &BTreeMap<String, &ContentEntry>,
    owner: &str,
) -> Result<(), EngineError> {
    NamespacedId::parse(id.to_owned()).map_err(|e| {
        EngineError::validation("CONTENT_REFERENCE_INVALID", format!("{owner}.{path}: {e}"))
    })?;
    if !all.contains_key(id) {
        return Err(EngineError::validation(
            "CONTENT_REFERENCE_MISSING",
            format!("{owner}.{path} references missing content {id}"),
        ));
    }
    Ok(())
}

fn validate_known_values(
    data: &Value,
    options: &ValidationOptions,
    owner: &str,
) -> Result<(), EngineError> {
    fn scan(
        value: &Value,
        options: &ValidationOptions,
        owner: &str,
        path: &str,
    ) -> Result<(), EngineError> {
        if let Value::Object(map) = value {
            for (key, child) in map {
                let known = if key == "tags" {
                    Some(&options.known_tags)
                } else if key == "stats" {
                    Some(&options.known_stats)
                } else if key == "resources" {
                    Some(&options.known_resources)
                } else {
                    None
                };
                if let Some(set) = known
                    && let Some(values) = child.as_array()
                {
                    for item in values {
                        if let Some(name) = item.as_str()
                            && !set.contains(name)
                        {
                            return Err(EngineError::validation(
                                "CONTENT_VALUE_UNKNOWN",
                                format!("{owner}.{path}.{key} contains unknown value {name}"),
                            ));
                        }
                    }
                }
                if key == "damage_type"
                    && let Some(name) = child.as_str()
                    && !options.known_damage_types.is_empty()
                    && !options.known_damage_types.contains(name)
                {
                    return Err(EngineError::validation(
                        "CONTENT_DAMAGE_TYPE_UNKNOWN",
                        format!("{owner}.{path}.{key} uses unknown damage type {name}"),
                    ));
                }
                scan(child, options, owner, &format!("{path}.{key}"))?;
            }
        } else if let Value::Array(values) = value {
            for item in values {
                scan(item, options, owner, path)?;
            }
        }
        Ok(())
    }
    scan(data, options, owner, "data")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn validates_references_and_reports_missing_path() {
        let pack = ContentPack::new(vec![ContentEntry::new(
            "item",
            "game:sword",
            json!({"recipe_ref":"game:ore"}),
        )]);
        let error = validate_pack(&pack, &[], &ValidationOptions::default()).unwrap_err();
        assert_eq!(error.code(), "CONTENT_REFERENCE_MISSING");
        assert!(error.message().contains("data.recipe_ref"));
    }
    #[test]
    fn validates_references_against_same_pack() {
        let pack = ContentPack::new(vec![
            ContentEntry::new("item", "game:sword", json!({"recipe_ref":"game:ore"})),
            ContentEntry::new("item", "game:ore", json!({})),
        ]);
        assert_eq!(
            validate_pack(&pack, &[], &ValidationOptions::default())
                .unwrap()
                .checked_entries,
            2
        );
    }
    #[test]
    fn catches_duplicate_ids_before_loading() {
        let pack = ContentPack::new(vec![
            ContentEntry::new("item", "game:x", json!({})),
            ContentEntry::new("item", "game:x", json!({})),
        ]);
        assert_eq!(
            validate_pack(&pack, &[], &ValidationOptions::default())
                .unwrap_err()
                .code(),
            "CONTENT_ID_DUPLICATE"
        );
    }
}
