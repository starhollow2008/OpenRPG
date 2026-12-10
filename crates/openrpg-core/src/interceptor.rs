use std::collections::BTreeMap;
use std::sync::Arc;

use crate::command::Command;
use crate::engine::EngineError;

#[derive(Clone, Debug, PartialEq)]
pub enum InterceptorDecision {
    Continue,
    Deny(EngineError),
}

impl InterceptorDecision {
    pub fn deny(error: EngineError) -> Self {
        Self::Deny(error)
    }
}

pub(crate) type InterceptorHandler = Arc<dyn Fn(&Command) -> InterceptorDecision + Send + Sync>;

#[derive(Clone)]
pub(crate) struct InterceptorEntry {
    pub(crate) id: String,
    pub(crate) handler: InterceptorHandler,
}

#[derive(Clone, Default)]
pub(crate) struct InterceptorRegistry {
    before_command: BTreeMap<String, Vec<InterceptorEntry>>,
    pub(crate) frozen: bool,
}

impl InterceptorRegistry {
    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }
}

impl InterceptorRegistry {
    pub(crate) fn handlers_for(&self, command_type: &str) -> Vec<InterceptorEntry> {
        self.before_command
            .get(command_type)
            .cloned()
            .unwrap_or_default()
    }
}

pub struct InterceptorRegistryMut<'a> {
    pub(crate) registry: &'a mut InterceptorRegistry,
}

impl InterceptorRegistryMut<'_> {
    pub fn before_command(
        &mut self,
        command_type: impl Into<String>,
        handler: impl Fn(&Command) -> InterceptorDecision + Send + Sync + 'static,
    ) -> Result<(), EngineError> {
        let command_type = command_type.into();
        let index = self
            .registry
            .before_command
            .get(&command_type)
            .map_or(0, Vec::len);
        self.before_command_named(
            command_type.clone(),
            format!("{command_type}#{index}"),
            handler,
        )
    }

    pub fn before_command_named(
        &mut self,
        command_type: impl Into<String>,
        id: impl Into<String>,
        handler: impl Fn(&Command) -> InterceptorDecision + Send + Sync + 'static,
    ) -> Result<(), EngineError> {
        let command_type = command_type.into();
        let id = id.into();
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "interceptors cannot be registered after engine boot",
            ));
        }
        if command_type.trim().is_empty() || id.trim().is_empty() {
            return Err(EngineError::validation(
                "INTERCEPTOR_ID_INVALID",
                "interceptor command type and ID cannot be empty",
            ));
        }
        let entries = self
            .registry
            .before_command
            .entry(command_type.clone())
            .or_default();
        if entries.iter().any(|entry| entry.id == id) {
            return Err(EngineError::validation(
                "INTERCEPTOR_DUPLICATE",
                format!("interceptor {id} is already registered for {command_type}"),
            ));
        }
        entries.push(InterceptorEntry {
            id,
            handler: Arc::new(handler),
        });
        Ok(())
    }
}
