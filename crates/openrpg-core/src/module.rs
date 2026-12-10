use std::fmt;
use std::sync::Arc;

use crate::engine::{EngineError, ModuleRegistrar};

type RegistrationCallback = dyn Fn(&mut ModuleRegistrar) -> Result<(), EngineError> + 'static;

#[derive(Clone)]
pub struct ModuleDescriptor {
    id: String,
    version: String,
    requires: Vec<String>,
    optional: Vec<String>,
    dependency_versions: std::collections::BTreeMap<String, String>,
    engine_version_requirement: Option<String>,
    on_register: Option<Arc<RegistrationCallback>>,
}

impl fmt::Debug for ModuleDescriptor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModuleDescriptor")
            .field("id", &self.id)
            .field("version", &self.version)
            .field("requires", &self.requires)
            .field("optional", &self.optional)
            .field("dependency_versions", &self.dependency_versions)
            .field(
                "engine_version_requirement",
                &self.engine_version_requirement,
            )
            .field("has_registration_callback", &self.on_register.is_some())
            .finish()
    }
}

// Callback identity is intentionally excluded: closures cannot be compared in
// general. Descriptors compare by their metadata and callback presence.
impl PartialEq for ModuleDescriptor {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.version == other.version
            && self.requires == other.requires
            && self.optional == other.optional
            && self.dependency_versions == other.dependency_versions
            && self.engine_version_requirement == other.engine_version_requirement
            && self.on_register.is_some() == other.on_register.is_some()
    }
}

impl Eq for ModuleDescriptor {}

impl ModuleDescriptor {
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            requires: Vec::new(),
            optional: Vec::new(),
            dependency_versions: std::collections::BTreeMap::new(),
            engine_version_requirement: None,
            on_register: None,
        }
    }

    pub fn requires(mut self, id: impl Into<String>) -> Self {
        self.requires.push(id.into());
        self
    }

    pub fn optional(mut self, id: impl Into<String>) -> Self {
        self.optional.push(id.into());
        self
    }

    pub fn requires_version(
        mut self,
        id: impl Into<String>,
        requirement: impl Into<String>,
    ) -> Self {
        let id = id.into();
        if !self.requires.contains(&id) {
            self.requires.push(id.clone());
        }
        self.dependency_versions.insert(id, requirement.into());
        self
    }

    pub fn optional_version(
        mut self,
        id: impl Into<String>,
        requirement: impl Into<String>,
    ) -> Self {
        let id = id.into();
        if !self.optional.contains(&id) {
            self.optional.push(id.clone());
        }
        self.dependency_versions.insert(id, requirement.into());
        self
    }

    pub fn requires_engine_version(mut self, requirement: impl Into<String>) -> Self {
        self.engine_version_requirement = Some(requirement.into());
        self
    }

    pub fn engine_version_requirement(&self) -> Option<&str> {
        self.engine_version_requirement.as_deref()
    }

    pub fn dependency_version_requirement(&self, id: &str) -> Option<&str> {
        self.dependency_versions.get(id).map(String::as_str)
    }

    /// Attach a callback that registers this module's engine contributions.
    pub fn on_register<F>(mut self, callback: F) -> Self
    where
        F: Fn(&mut ModuleRegistrar) -> Result<(), EngineError> + 'static,
    {
        self.on_register = Some(Arc::new(callback));
        self
    }

    pub fn has_registration_callback(&self) -> bool {
        self.on_register.is_some()
    }

    pub(crate) fn run_registration(
        &self,
        registrar: &mut ModuleRegistrar,
    ) -> Result<(), EngineError> {
        if let Some(callback) = &self.on_register {
            callback(registrar)?;
        }
        Ok(())
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn required_modules(&self) -> &[String] {
        &self.requires
    }

    pub fn optional_modules(&self) -> &[String] {
        &self.optional
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_callback_is_optional_cloneable_and_visible_in_debug() {
        let plain = ModuleDescriptor::new("test:plain", "1.0");
        assert!(!plain.has_registration_callback());
        assert_eq!(plain, plain.clone());

        let registered = ModuleDescriptor::new("test:registered", "1.0").on_register(|_| Ok(()));
        let cloned = registered.clone();
        assert!(cloned.has_registration_callback());
        assert_eq!(registered, cloned);
        assert!(format!("{registered:?}").contains("has_registration_callback: true"));
        assert_ne!(plain, registered);
    }
}
