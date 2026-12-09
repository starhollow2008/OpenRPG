use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{content::ContentPack, engine::EngineError};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalizationCatalog {
    pub locale: String,
    pub messages: BTreeMap<String, String>,
}

impl LocalizationCatalog {
    pub fn new(locale: impl Into<String>, messages: BTreeMap<String, String>) -> Self {
        Self {
            locale: locale.into(),
            messages,
        }
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.messages.get(key).map(String::as_str)
    }
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.locale.trim().is_empty() {
            return Err(EngineError::validation(
                "LOCALE_INVALID",
                "locale identifier cannot be empty",
            ));
        }
        for key in self.messages.keys() {
            validate_key(key)?;
        }
        Ok(())
    }
}

pub fn validate_key(key: &str) -> Result<(), EngineError> {
    let valid = !key.is_empty()
        && key.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        });
    if !valid {
        return Err(EngineError::validation(
            "LOCALIZATION_KEY_INVALID",
            format!(
                "localization key {key:?} must be dot-separated alphanumeric, '_' or '-' segments"
            ),
        ));
    }
    Ok(())
}

pub fn validate_content_keys(
    pack: &ContentPack,
    catalog: &LocalizationCatalog,
) -> Result<usize, EngineError> {
    catalog.validate()?;
    let mut keys = BTreeSet::new();
    for entry in pack.entries() {
        collect_keys(entry.data(), entry.id(), &mut keys)?;
    }
    for key in &keys {
        if !catalog.messages.contains_key(key) {
            return Err(EngineError::validation(
                "LOCALIZATION_KEY_MISSING",
                format!("content references missing localization key {key}"),
            ));
        }
    }
    Ok(keys.len())
}

fn collect_keys(
    value: &Value,
    owner: &str,
    keys: &mut BTreeSet<String>,
) -> Result<(), EngineError> {
    match value {
        Value::Object(map) => {
            for (field, child) in map {
                if field.ends_with("_key")
                    && let Some(key) = child.as_str()
                {
                    validate_key(key).map_err(|e| {
                        EngineError::validation(
                            "LOCALIZATION_KEY_INVALID",
                            format!("{owner}.{field}: {}", e.message()),
                        )
                    })?;
                    keys.insert(key.to_owned());
                }
                collect_keys(child, owner, keys)?;
            }
        }
        Value::Array(values) => {
            for child in values {
                collect_keys(child, owner, keys)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::ContentEntry;
    use serde_json::json;
    #[test]
    fn validates_referenced_keys() {
        let pack = ContentPack::new(vec![ContentEntry::new(
            "item",
            "game:sword",
            json!({"name_key":"item.sword.name"}),
        )]);
        let catalog = LocalizationCatalog::new(
            "en",
            BTreeMap::from([("item.sword.name".into(), "Sword".into())]),
        );
        assert_eq!(validate_content_keys(&pack, &catalog).unwrap(), 1);
    }
    #[test]
    fn reports_missing_keys() {
        let pack = ContentPack::new(vec![ContentEntry::new(
            "item",
            "game:sword",
            json!({"name_key":"item.sword.name"}),
        )]);
        assert_eq!(
            validate_content_keys(&pack, &LocalizationCatalog::new("en", BTreeMap::new()))
                .unwrap_err()
                .code(),
            "LOCALIZATION_KEY_MISSING"
        );
    }
    #[test]
    fn rejects_malformed_keys() {
        assert_eq!(
            validate_key("item..name").unwrap_err().code(),
            "LOCALIZATION_KEY_INVALID"
        );
    }
}
