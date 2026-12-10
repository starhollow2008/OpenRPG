use serde::{Deserialize, Serialize};

use crate::{
    combat::{AtbSettings, CombatFormat, CombatMode, CombatModeConfig},
    content::ContentFormat,
    engine::EngineError,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BootstrapConfig {
    pub engine: EngineSettings,
    pub modules: std::collections::BTreeMap<String, bool>,
    pub combat: CombatSettings,
    pub content: ContentSettings,
    pub localization: LocalizationSettings,
}

impl BootstrapConfig {
    pub fn from_json(input: &str) -> Result<Self, EngineError> {
        serde_json::from_str(input).map_err(|e| config_error("JSON", e))
    }
    pub fn from_toml(input: &str) -> Result<Self, EngineError> {
        toml::from_str(input).map_err(|e| config_error("TOML", e))
    }
    pub fn from_yaml(input: &str) -> Result<Self, EngineError> {
        serde_yaml::from_str(input).map_err(|e| config_error("YAML", e))
    }
    pub fn from_str(input: &str, format: ConfigFormat) -> Result<Self, EngineError> {
        match format {
            ConfigFormat::Json => Self::from_json(input),
            ConfigFormat::Toml => Self::from_toml(input),
            ConfigFormat::Yaml => Self::from_yaml(input),
        }
    }
    pub fn validate(&self) -> Result<(), EngineError> {
        self.combat.mode_config().validate()?;
        if self.engine.tick_rate_ms == 0 {
            return Err(EngineError::validation(
                "CONFIG_TICK_RATE_INVALID",
                "engine.tick_rate_ms must be greater than zero",
            ));
        }
        if self.content.formats.is_empty() {
            return Err(EngineError::validation(
                "CONFIG_CONTENT_FORMATS_EMPTY",
                "content.formats must contain at least one format",
            ));
        }
        if self.content.root.trim().is_empty() {
            return Err(EngineError::validation(
                "CONFIG_CONTENT_ROOT_EMPTY",
                "content.root cannot be empty",
            ));
        }
        if self.localization.default_locale.trim().is_empty()
            || self
                .localization
                .default_locale
                .chars()
                .any(char::is_whitespace)
        {
            return Err(EngineError::validation(
                "CONFIG_LOCALE_INVALID",
                "localization.default_locale must be a non-empty locale identifier without whitespace",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigFormat {
    Json,
    Toml,
    Yaml,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    pub tick_rate_ms: u64,
    pub rng_seed: String,
    pub strict_validation: bool,
    pub dev_hot_reload: bool,
}
impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            tick_rate_ms: 16,
            rng_seed: "auto".into(),
            strict_validation: true,
            dev_hot_reload: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CombatSettings {
    pub mode: CombatMode,
    pub format: CombatFormat,
    pub atb: AtbSettings,
}
impl Default for CombatSettings {
    fn default() -> Self {
        Self {
            mode: CombatMode::TurnBased,
            format: CombatFormat::Party,
            atb: AtbSettings::default(),
        }
    }
}

impl CombatSettings {
    pub fn mode_config(&self) -> CombatModeConfig {
        CombatModeConfig {
            mode: self.mode,
            format: self.format,
            atb: self.atb,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContentSettings {
    pub root: String,
    pub formats: Vec<ContentFormatName>,
}
impl Default for ContentSettings {
    fn default() -> Self {
        Self {
            root: "data/".into(),
            formats: vec![
                ContentFormatName::Toml,
                ContentFormatName::Yaml,
                ContentFormatName::Json,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentFormatName {
    Toml,
    Yaml,
    Json,
}
impl From<ContentFormatName> for ContentFormat {
    fn from(value: ContentFormatName) -> Self {
        match value {
            ContentFormatName::Toml => Self::Toml,
            ContentFormatName::Yaml => Self::Yaml,
            ContentFormatName::Json => Self::Json,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalizationSettings {
    pub validate_keys: bool,
    pub default_locale: String,
}
impl Default for LocalizationSettings {
    fn default() -> Self {
        Self {
            validate_keys: true,
            default_locale: "en".into(),
        }
    }
}

fn config_error(format: &str, error: impl std::fmt::Display) -> EngineError {
    EngineError::validation(
        "CONFIG_PARSE_FAILED",
        format!("invalid {format} bootstrap config: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_spec_toml_and_applies_defaults() {
        let config = BootstrapConfig::from_toml(
            "[engine]\ntick_rate_ms=20\n[content]\nformats=[\"json\"]\n",
        )
        .unwrap();
        assert_eq!(config.engine.tick_rate_ms, 20);
        assert_eq!(config.combat.mode, CombatMode::TurnBased);
        assert_eq!(config.content.formats, vec![ContentFormatName::Json]);
        config.validate().unwrap();
    }
    #[test]
    fn rejects_zero_tick_rate() {
        let mut c = BootstrapConfig::default();
        c.engine.tick_rate_ms = 0;
        assert_eq!(c.validate().unwrap_err().code(), "CONFIG_TICK_RATE_INVALID");
    }

    #[test]
    fn rejects_empty_content_root_and_invalid_default_locale() {
        let mut config = BootstrapConfig::default();
        config.content.root = "  ".into();
        assert_eq!(
            config.validate().unwrap_err().code(),
            "CONFIG_CONTENT_ROOT_EMPTY"
        );

        config.content.root = "data/".into();
        config.localization.default_locale = "en US".into();
        assert_eq!(
            config.validate().unwrap_err().code(),
            "CONFIG_LOCALE_INVALID"
        );
    }

    #[test]
    fn rejects_unknown_combat_modes_and_invalid_atb_settings() {
        assert!(BootstrapConfig::from_toml("[combat]\nmode='future_mode'\n").is_err());
        let mut config = BootstrapConfig::default();
        config.combat.mode = CombatMode::ActiveTimeBattle;
        config.combat.atb.ready_threshold = 0;
        assert_eq!(
            config.validate().unwrap_err().code(),
            "COMBAT_ATB_CONFIG_INVALID"
        );
    }
}
