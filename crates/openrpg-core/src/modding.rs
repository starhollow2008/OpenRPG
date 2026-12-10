use std::collections::{BTreeMap, BTreeSet};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::{content::ContentPack, engine::EngineError, namespaced_id::NamespacedId};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModManifest {
    #[serde(rename = "mod")]
    pub metadata: ModMetadata,
    #[serde(default)]
    pub content: ModContent,
    #[serde(default)]
    pub overrides: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModMetadata {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub requires_engine: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModContent {
    pub root: String,
}
impl Default for ModContent {
    fn default() -> Self {
        Self {
            root: "content/".into(),
        }
    }
}

impl ModManifest {
    pub fn from_toml(input: &str) -> Result<Self, EngineError> {
        toml::from_str(input).map_err(|e| {
            EngineError::validation("MOD_MANIFEST_INVALID", format!("invalid mod manifest: {e}"))
        })
    }
    pub fn validate(&self, engine_version: &str) -> Result<(), EngineError> {
        if !valid_mod_id(&self.metadata.id) {
            return Err(EngineError::validation(
                "MOD_ID_INVALID",
                format!(
                    "mod id {:?} must be a non-empty namespace",
                    self.metadata.id
                ),
            ));
        }
        if self.metadata.name.trim().is_empty() {
            return Err(EngineError::validation(
                "MOD_NAME_EMPTY",
                "mod name cannot be empty",
            ));
        }
        if self.content.root.trim().is_empty() {
            return Err(EngineError::validation(
                "MOD_CONTENT_ROOT_EMPTY",
                "mod content root cannot be empty",
            ));
        }
        parse_version(&self.metadata.version)?;
        if !self.metadata.requires_engine.is_empty()
            && !version_matches(engine_version, &self.metadata.requires_engine)?
        {
            return Err(EngineError::validation(
                "MOD_ENGINE_VERSION_INCOMPATIBLE",
                format!(
                    "mod {} requires engine {}, current version is {engine_version}",
                    self.metadata.id, self.metadata.requires_engine
                ),
            ));
        }
        for id in &self.overrides {
            NamespacedId::parse(id.clone())?;
        }
        for id in self.metadata.depends_on.iter().chain(&self.conflicts) {
            if !valid_mod_id(id) {
                return Err(EngineError::validation(
                    "MOD_REFERENCE_INVALID",
                    format!("mod reference {id:?} is invalid"),
                ));
            }
        }
        Ok(())
    }
}

pub fn resolve_mod_order(manifests: &[ModManifest]) -> Result<Vec<String>, EngineError> {
    let mut by_id = BTreeMap::new();
    for manifest in manifests {
        if !valid_mod_id(&manifest.metadata.id) {
            return Err(EngineError::validation(
                "MOD_ID_INVALID",
                "mod ID cannot be empty",
            ));
        }
        parse_version(&manifest.metadata.version)?;
        if by_id
            .insert(manifest.metadata.id.as_str(), manifest)
            .is_some()
        {
            return Err(EngineError::validation(
                "MOD_ID_DUPLICATE",
                format!("mod {} is listed more than once", manifest.metadata.id),
            ));
        }
    }
    let ids = by_id.keys().copied().collect::<BTreeSet<_>>();
    for manifest in manifests {
        for dependency in &manifest.metadata.depends_on {
            if !ids.contains(dependency.as_str()) {
                return Err(EngineError::validation(
                    "MOD_DEPENDENCY_MISSING",
                    format!(
                        "mod {} depends on missing mod {dependency}",
                        manifest.metadata.id
                    ),
                ));
            }
        }
        for conflict in &manifest.conflicts {
            if ids.contains(conflict.as_str()) {
                return Err(EngineError::validation(
                    "MOD_CONFLICT",
                    format!(
                        "mod {} conflicts with installed mod {conflict}",
                        manifest.metadata.id
                    ),
                ));
            }
        }
    }
    let mut order = Vec::new();
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    fn visit<'a>(
        id: &'a str,
        by_id: &BTreeMap<&'a str, &'a ModManifest>,
        visiting: &mut BTreeSet<&'a str>,
        visited: &mut BTreeSet<&'a str>,
        order: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        if visited.contains(id) {
            return Ok(());
        }
        if !visiting.insert(id) {
            return Err(EngineError::validation(
                "MOD_DEPENDENCY_CYCLE",
                format!("mod dependency cycle includes {id}"),
            ));
        }
        for dependency in &by_id[id].metadata.depends_on {
            visit(dependency, by_id, visiting, visited, order)?;
        }
        visiting.remove(id);
        visited.insert(id);
        order.push(id.to_owned());
        Ok(())
    }
    for id in ids {
        visit(id, &by_id, &mut visiting, &mut visited, &mut order)?;
    }
    Ok(order)
}

pub fn validate_mod_pack(manifest: &ModManifest, pack: &ContentPack) -> Result<(), EngineError> {
    for entry in pack.entries() {
        entry.validate_shape()?;
        let namespace = entry
            .id()
            .split_once(':')
            .map(|(n, _)| n)
            .unwrap_or_default();
        if namespace != manifest.metadata.id
            && !manifest.overrides.iter().any(|id| id == entry.id())
        {
            return Err(EngineError::validation(
                "MOD_CONTENT_NAMESPACE",
                format!(
                    "mod {} cannot add content {} outside its namespace; declare an explicit override to replace it",
                    manifest.metadata.id,
                    entry.id()
                ),
            ));
        }
    }
    Ok(())
}

/// Applies mod packs in dependency order, replacing only explicitly declared targets.
/// Independent mods are ordered by ID so the result is stable across input ordering.
pub fn resolve_mod_packs(
    base: &ContentPack,
    manifests: &[ModManifest],
    packs: &BTreeMap<String, ContentPack>,
    engine_version: &str,
) -> Result<ContentPack, EngineError> {
    base.validate_limits()?;
    for manifest in manifests {
        manifest.validate(engine_version)?;
    }
    let order = resolve_mod_order(manifests)?;
    let manifests_by_id = manifests
        .iter()
        .map(|manifest| (manifest.metadata.id.as_str(), manifest))
        .collect::<BTreeMap<_, _>>();
    for id in packs.keys() {
        if !manifests_by_id.contains_key(id.as_str()) {
            return Err(EngineError::validation(
                "MOD_MANIFEST_MISSING",
                format!("content pack supplied for unlisted mod {id}"),
            ));
        }
    }

    let mut resolved = BTreeMap::new();
    for entry in base.entries() {
        entry.validate_shape()?;
        if resolved
            .insert(entry.id().to_owned(), entry.clone())
            .is_some()
        {
            return Err(EngineError::validation(
                "CONTENT_ID_DUPLICATE",
                format!("base content defines {} more than once", entry.id()),
            ));
        }
    }

    for id in order {
        let manifest = manifests_by_id[id.as_str()];
        let pack = packs.get(&id).ok_or_else(|| {
            EngineError::validation(
                "MOD_CONTENT_PACK_MISSING",
                format!("no content pack supplied for mod {id}"),
            )
        })?;
        pack.validate_limits()?;
        validate_mod_pack(manifest, pack)?;
        let mut mod_entry_ids = BTreeSet::new();
        for entry in pack.entries() {
            if !mod_entry_ids.insert(entry.id()) {
                return Err(EngineError::validation(
                    "CONTENT_ID_DUPLICATE",
                    format!("mod {id} defines {} more than once", entry.id()),
                ));
            }
        }

        for override_id in &manifest.overrides {
            if !resolved.contains_key(override_id) {
                return Err(EngineError::validation(
                    "MOD_OVERRIDE_TARGET_MISSING",
                    format!("mod {id} overrides missing content {override_id}"),
                ));
            }
            if !pack.entries().iter().any(|entry| entry.id() == override_id) {
                return Err(EngineError::validation(
                    "MOD_OVERRIDE_CONTENT_MISSING",
                    format!("mod {id} declares override {override_id} but does not define it"),
                ));
            }
        }

        for entry in pack.entries() {
            if resolved.contains_key(entry.id())
                && !manifest.overrides.iter().any(|target| target == entry.id())
            {
                return Err(EngineError::validation(
                    "MOD_OVERRIDE_NOT_DECLARED",
                    format!(
                        "mod {id} replaces {} without declaring it in overrides",
                        entry.id()
                    ),
                ));
            }
            resolved.insert(entry.id().to_owned(), entry.clone());
        }
    }

    let pack = ContentPack::new(resolved.into_values().collect());
    pack.validate_limits()?;
    Ok(pack)
}

fn valid_mod_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn parse_version(input: &str) -> Result<Version, EngineError> {
    Version::parse(input).map_err(|error| {
        EngineError::validation(
            "MOD_VERSION_INVALID",
            format!("invalid semantic version {input:?}: {error}"),
        )
    })
}

fn version_matches(current: &str, requirement: &str) -> Result<bool, EngineError> {
    let current = parse_version(current)?;
    let requirement = VersionReq::parse(requirement).map_err(|error| {
        EngineError::validation(
            "MOD_VERSION_REQUIREMENT_INVALID",
            format!("invalid engine version requirement {requirement:?}: {error}"),
        )
    })?;
    Ok(requirement.matches(&current))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn manifest(id: &str, deps: Vec<&str>) -> ModManifest {
        ModManifest {
            metadata: ModMetadata {
                id: id.into(),
                name: id.into(),
                version: "1.0.0".into(),
                requires_engine: ">=0.3.0".into(),
                depends_on: deps.into_iter().map(str::to_owned).collect(),
            },
            content: ModContent::default(),
            overrides: vec![],
            conflicts: vec![],
        }
    }
    #[test]
    fn parses_manifest_and_checks_engine_version() {
        let m = ModManifest::from_toml("[mod]\nid='community_magic'\nname='Magic'\nversion='1.0.0'\nrequires_engine='>=0.3.0'\n[content]\nroot='content/'\n").unwrap();
        m.validate("0.3.1").unwrap();
        assert_eq!(m.metadata.id, "community_magic");
    }

    #[test]
    fn supports_full_semver_prerelease_and_compound_requirements() {
        let mut manifest = manifest("community_magic", vec![]);
        manifest.metadata.version = "1.2.3-beta.1+build.5".into();
        manifest.metadata.requires_engine = ">=1.2.3-beta.1, <2.0.0".into();
        manifest.validate("1.2.3-beta.2").unwrap();
        assert_eq!(
            manifest.validate("1.2.2").unwrap_err().code(),
            "MOD_ENGINE_VERSION_INCOMPATIBLE"
        );
        manifest.metadata.requires_engine = "^0.0.3".into();
        assert!(version_matches("0.0.3", "^0.0.3").unwrap());
        assert!(!version_matches("0.0.4", "^0.0.3").unwrap());
    }
    #[test]
    fn resolves_dependencies_before_dependents() {
        let order = resolve_mod_order(&[manifest("addon", vec!["base"]), manifest("base", vec![])])
            .unwrap();
        assert_eq!(order, vec!["base", "addon"]);
    }
    #[test]
    fn detects_dependency_cycles() {
        assert_eq!(
            resolve_mod_order(&[manifest("a", vec!["b"]), manifest("b", vec!["a"])])
                .unwrap_err()
                .code(),
            "MOD_DEPENDENCY_CYCLE"
        );
    }
    #[test]
    fn enforces_mod_namespace() {
        let m = manifest("magic", vec![]);
        let pack = ContentPack::new(vec![crate::content::ContentEntry::new(
            "item",
            "other:sword",
            serde_json::json!({}),
        )]);
        assert_eq!(
            validate_mod_pack(&m, &pack).unwrap_err().code(),
            "MOD_CONTENT_NAMESPACE"
        );
    }

    #[test]
    fn resolves_explicit_overrides_after_base_content() {
        let mut m = manifest("modder", vec![]);
        m.overrides = vec!["base:sword".into()];
        let base = ContentPack::new(vec![crate::content::ContentEntry::new(
            "item",
            "base:sword",
            serde_json::json!({"damage": 2}),
        )]);
        let mod_pack = ContentPack::new(vec![crate::content::ContentEntry::new(
            "item",
            "base:sword",
            serde_json::json!({"damage": 5}),
        )]);
        let packs = BTreeMap::from([("modder".into(), mod_pack)]);
        let resolved = resolve_mod_packs(&base, &[m], &packs, "1.0.0").unwrap();
        assert_eq!(resolved.entries()[0].data()["damage"], 5);
    }

    #[test]
    fn rejects_replacements_without_explicit_override_declarations() {
        let m = manifest("modder", vec![]);
        let base = ContentPack::new(vec![crate::content::ContentEntry::new(
            "item",
            "modder:sword",
            serde_json::json!({"damage": 2}),
        )]);
        let mod_pack = ContentPack::new(vec![crate::content::ContentEntry::new(
            "item",
            "modder:sword",
            serde_json::json!({"damage": 5}),
        )]);
        let packs = BTreeMap::from([("modder".into(), mod_pack)]);
        assert_eq!(
            resolve_mod_packs(&base, &[m], &packs, "1.0.0")
                .unwrap_err()
                .code(),
            "MOD_OVERRIDE_NOT_DECLARED"
        );
    }
}
