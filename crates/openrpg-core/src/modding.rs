use std::collections::{BTreeMap, BTreeSet};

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

fn valid_mod_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn parse_version(input: &str) -> Result<(u64, u64, u64), EngineError> {
    let core = input.split(['-', '+']).next().unwrap_or(input);
    let mut parts = core.split('.');
    let parse = |part: Option<&str>| part.and_then(|s| s.parse::<u64>().ok());
    let version = (
        parse(parts.next()),
        parse(parts.next()),
        parse(parts.next()),
    );
    match version {
        (Some(a), Some(b), Some(c)) if parts.next().is_none() => Ok((a, b, c)),
        _ => Err(EngineError::validation(
            "MOD_VERSION_INVALID",
            format!("invalid semantic version {input:?}"),
        )),
    }
}

fn version_matches(current: &str, requirement: &str) -> Result<bool, EngineError> {
    let current = parse_version(current)?;
    let req = requirement.trim();
    if let Some(v) = req.strip_prefix(">=") {
        return Ok(current >= parse_version(v.trim())?);
    }
    if let Some(v) = req.strip_prefix('=') {
        return Ok(current == parse_version(v.trim())?);
    }
    if let Some(v) = req.strip_prefix('^') {
        let base = parse_version(v.trim())?;
        let upper_matches = if base.0 > 0 {
            current.0 == base.0
        } else if base.1 > 0 {
            current.0 == 0 && current.1 == base.1
        } else {
            current.0 == 0 && current.1 == 0 && current.2 == base.2
        };
        return Ok(current >= base && upper_matches);
    }
    if let Some(v) = req.strip_prefix('~') {
        let base = parse_version(v.trim())?;
        return Ok(current >= base && current.0 == base.0 && current.1 == base.1);
    }
    Err(EngineError::validation(
        "MOD_VERSION_REQUIREMENT_INVALID",
        format!("unsupported engine version requirement {requirement:?}"),
    ))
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
}
