//! Deterministic registries for trusted hooks, replacement resolvers, and command middleware.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;

use crate::command::Command;
use crate::engine::EngineError;

type HookFn = Arc<dyn Fn(&Value) -> Result<(), EngineError> + Send + Sync>;
type ResolverFn = Arc<dyn Fn(&Value) -> Result<Value, EngineError> + Send + Sync>;
type Next<'a> = dyn FnMut(&Command) -> Result<Value, EngineError> + 'a;
type MiddlewareFn =
    Arc<dyn for<'a> Fn(&Command, &mut Next<'a>) -> Result<Value, EngineError> + Send + Sync>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookTrace {
    id: String,
    event: String,
    priority: i32,
}

impl HookTrace {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn event(&self) -> &str {
        &self.event
    }
    pub fn priority(&self) -> i32 {
        self.priority
    }
}

#[derive(Clone)]
struct HookEntry {
    id: String,
    priority: i32,
    order: u64,
    callback: HookFn,
}

#[derive(Clone, Default)]
pub struct HookRegistry {
    hooks: BTreeMap<String, Vec<HookEntry>>,
    next_order: u64,
    frozen: bool,
}

impl HookRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    pub fn register<F>(
        &mut self,
        event: impl Into<String>,
        id: impl Into<String>,
        priority: i32,
        callback: F,
    ) -> Result<(), EngineError>
    where
        F: Fn(&Value) -> Result<(), EngineError> + Send + Sync + 'static,
    {
        let event = event.into();
        let id = id.into();
        if self.frozen {
            return Err(extension_error(
                "REGISTRY_FROZEN",
                "hooks cannot be registered after engine boot",
            ));
        }
        validate_registration(&event, &id)?;
        let entries = self.hooks.entry(event).or_default();
        if entries.iter().any(|entry| entry.id == id) {
            return Err(extension_error(
                "EXTENSION_ID_DUPLICATE",
                format!("hook {id} is already registered for this event"),
            ));
        }
        entries.push(HookEntry {
            id,
            priority,
            order: self.next_order,
            callback: Arc::new(callback),
        });
        self.next_order += 1;
        entries.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.order.cmp(&b.order))
        });
        Ok(())
    }

    /// Runs observers in descending priority, preserving registration order for ties.
    pub fn emit(&self, event: &str, context: &Value) -> Result<Vec<HookTrace>, EngineError> {
        let mut trace = Vec::new();
        if let Some(entries) = self.hooks.get(event) {
            for entry in entries {
                (entry.callback)(context)?;
                trace.push(HookTrace {
                    id: entry.id.clone(),
                    event: event.to_owned(),
                    priority: entry.priority,
                });
            }
        }
        Ok(trace)
    }

    pub fn contains_event(&self, event: &str) -> bool {
        self.hooks.contains_key(event)
    }
}

pub struct ResolverResult {
    resolver_id: String,
    value: Value,
}

impl ResolverResult {
    pub fn resolver_id(&self) -> &str {
        &self.resolver_id
    }
    pub fn value(&self) -> &Value {
        &self.value
    }
    pub fn into_value(self) -> Value {
        self.value
    }
}

#[derive(Clone)]
struct ResolverEntry {
    id: String,
    priority: i32,
    order: u64,
    callback: ResolverFn,
}

#[derive(Clone, Default)]
pub struct ResolverRegistry {
    resolvers: BTreeMap<String, Vec<ResolverEntry>>,
    next_order: u64,
    frozen: bool,
}

impl ResolverRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    pub fn register<F>(
        &mut self,
        resolver: impl Into<String>,
        id: impl Into<String>,
        priority: i32,
        callback: F,
    ) -> Result<(), EngineError>
    where
        F: Fn(&Value) -> Result<Value, EngineError> + Send + Sync + 'static,
    {
        let resolver = resolver.into();
        let id = id.into();
        if self.frozen {
            return Err(extension_error(
                "REGISTRY_FROZEN",
                "resolvers cannot be registered after engine boot",
            ));
        }
        validate_registration(&resolver, &id)?;
        let entries = self.resolvers.entry(resolver.clone()).or_default();
        if entries.iter().any(|entry| entry.id == id) {
            return Err(extension_error(
                "EXTENSION_ID_DUPLICATE",
                format!("resolver {id} is already registered for {resolver}"),
            ));
        }
        entries.push(ResolverEntry {
            id,
            priority,
            order: self.next_order,
            callback: Arc::new(callback),
        });
        self.next_order += 1;
        entries.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.order.cmp(&b.order))
        });
        Ok(())
    }

    /// Executes the highest-priority registered resolver for the named calculation.
    pub fn resolve(&self, resolver: &str, input: &Value) -> Result<ResolverResult, EngineError> {
        let entry = self
            .resolvers
            .get(resolver)
            .and_then(|entries| entries.first())
            .ok_or_else(|| {
                extension_error(
                    "RESOLVER_UNKNOWN",
                    format!("no resolver is registered for {resolver}"),
                )
            })?;
        Ok(ResolverResult {
            resolver_id: entry.id.clone(),
            value: (entry.callback)(input)?,
        })
    }

    pub fn registered(&self, resolver: &str) -> Vec<&str> {
        self.resolvers
            .get(resolver)
            .map(|entries| entries.iter().map(|entry| entry.id.as_str()).collect())
            .unwrap_or_default()
    }
}

#[derive(Clone)]
struct MiddlewareEntry {
    id: String,
    order: u64,
    callback: MiddlewareFn,
}

#[derive(Clone, Default)]
pub struct MiddlewareRegistry {
    entries: Vec<MiddlewareEntry>,
    ids: BTreeSet<String>,
    next_order: u64,
    frozen: bool,
}

impl MiddlewareRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    /// Adds a wrapper. Middleware runs in registration order and calls `next` to continue.
    pub fn register<F>(&mut self, id: impl Into<String>, callback: F) -> Result<(), EngineError>
    where
        F: for<'a> Fn(&Command, &mut Next<'a>) -> Result<Value, EngineError>
            + Send
            + Sync
            + 'static,
    {
        let id = id.into();
        if self.frozen {
            return Err(extension_error(
                "REGISTRY_FROZEN",
                "middleware cannot be registered after engine boot",
            ));
        }
        validate_registration("middleware", &id)?;
        if !self.ids.insert(id.clone()) {
            return Err(extension_error(
                "EXTENSION_ID_DUPLICATE",
                format!("middleware {id} is already registered"),
            ));
        }
        self.entries.push(MiddlewareEntry {
            id,
            order: self.next_order,
            callback: Arc::new(callback),
        });
        self.next_order += 1;
        self.entries.sort_by_key(|entry| entry.order);
        Ok(())
    }

    pub fn execute<F>(&self, command: &Command, terminal: F) -> Result<Value, EngineError>
    where
        F: FnMut(&Command) -> Result<Value, EngineError>,
    {
        self.execute_with_trace(command, terminal)
            .map(|(value, _)| value)
    }

    pub fn execute_with_trace<F>(
        &self,
        command: &Command,
        terminal: F,
    ) -> Result<(Value, Vec<String>), EngineError>
    where
        F: FnMut(&Command) -> Result<Value, EngineError>,
    {
        let mut trace = Vec::new();
        let value = self.execute_traced(command, terminal, &mut trace)?;
        Ok((value, trace))
    }

    pub fn execute_traced<F>(
        &self,
        command: &Command,
        mut terminal: F,
        trace: &mut Vec<String>,
    ) -> Result<Value, EngineError>
    where
        F: FnMut(&Command) -> Result<Value, EngineError>,
    {
        self.dispatch(0, command, &mut terminal, trace)
    }

    pub fn registered(&self) -> Vec<&str> {
        self.entries.iter().map(|entry| entry.id.as_str()).collect()
    }

    fn dispatch(
        &self,
        index: usize,
        command: &Command,
        terminal: &mut Next<'_>,
        trace: &mut Vec<String>,
    ) -> Result<Value, EngineError> {
        let Some(entry) = self.entries.get(index) else {
            return terminal(command);
        };
        trace.push(entry.id.clone());
        (entry.callback)(command, &mut |next_command| {
            self.dispatch(index + 1, next_command, terminal, trace)
        })
    }
}

fn validate_registration(namespace: &str, id: &str) -> Result<(), EngineError> {
    if namespace.trim().is_empty() || id.trim().is_empty() {
        return Err(extension_error(
            "EXTENSION_ID_INVALID",
            "extension namespace and id cannot be empty",
        ));
    }
    Ok(())
}

fn extension_error(code: impl Into<String>, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn hooks_run_by_priority_and_keep_stable_ties() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut hooks = HookRegistry::new();
        for (id, priority) in [("first", 5), ("high", 10), ("second", 5)] {
            let seen = Arc::clone(&seen);
            hooks
                .register("combat.before_damage", id, priority, move |_| {
                    seen.lock().unwrap().push(id);
                    Ok(())
                })
                .unwrap();
        }
        let trace = hooks
            .emit("combat.before_damage", &json!({"amount": 4}))
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["high", "first", "second"]);
        assert_eq!(trace[0].id(), "high");
    }

    #[test]
    fn resolver_selects_highest_priority_and_identifies_it() {
        let mut resolvers = ResolverRegistry::new();
        resolvers
            .register("damage", "default", 0, |_| Ok(json!(10)))
            .unwrap();
        resolvers
            .register("damage", "fire_bonus", 20, |_| Ok(json!(15)))
            .unwrap();
        let result = resolvers.resolve("damage", &json!({})).unwrap();
        assert_eq!(result.resolver_id(), "fire_bonus");
        assert_eq!(result.value(), &json!(15));
    }

    #[test]
    fn middleware_wraps_terminal_in_registration_order() {
        let mut middleware = MiddlewareRegistry::new();
        middleware
            .register("prefix", |command, next| {
                let mut value = next(command)?;
                value["prefix"] = json!(true);
                Ok(value)
            })
            .unwrap();
        middleware
            .register("suffix", |command, next| {
                let mut value = next(command)?;
                value["suffix"] = json!(true);
                Ok(value)
            })
            .unwrap();
        let command = Command::new("quest.accept", json!({}));
        let result = middleware
            .execute(&command, |_| Ok(json!({"handled": true})))
            .unwrap();
        assert_eq!(
            result,
            json!({"handled": true, "prefix": true, "suffix": true})
        );
    }
}
