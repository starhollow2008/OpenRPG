use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::content::{ContentEntry, ContentRegistry};
use crate::engine::EngineError;
use crate::entity::{Entity, EntityId, EntityRegistry};
use crate::factions::FactionState;
use crate::inventory::Inventory;
use crate::progression::Progression;
use crate::quest::QuestLog;
use crate::world::WorldState;

/// Immutable view supplied to registered query handlers.
pub struct QueryContext<'a> {
    pub(crate) tick: u64,
    pub(crate) world: &'a BTreeMap<String, Value>,
    pub(crate) entities: &'a EntityRegistry,
    pub(crate) world_state: &'a WorldState,
    pub(crate) progression: &'a Progression,
    pub(crate) quest_log: &'a QuestLog,
    pub(crate) factions: &'a FactionState,
    pub(crate) quest_inventory: &'a Inventory,
    pub(crate) system_state: &'a BTreeMap<String, Value>,
    pub(crate) content: &'a ContentRegistry,
}

impl QueryContext<'_> {
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn world_value(&self, key: &str) -> Option<&Value> {
        self.world.get(key)
    }
    pub fn world_values(&self) -> &BTreeMap<String, Value> {
        self.world
    }
    pub fn entity(&self, id: &EntityId) -> Option<&Entity> {
        self.entities.get(id)
    }
    pub fn entity_component(&self, entity_id: &EntityId, component_id: &str) -> Option<&Value> {
        self.entities
            .get(entity_id)
            .and_then(|entity| entity.component(component_id))
    }
    pub fn entities(&self) -> impl Iterator<Item = &Entity> {
        self.entities.iter()
    }
    pub fn world_state(&self) -> &WorldState {
        self.world_state
    }
    pub fn progression(&self) -> &Progression {
        self.progression
    }
    pub fn quest_log(&self) -> &QuestLog {
        self.quest_log
    }
    pub fn factions(&self) -> &FactionState {
        self.factions
    }
    pub fn quest_inventory(&self) -> &Inventory {
        self.quest_inventory
    }
    pub fn system_value(&self, id: &str) -> Option<&Value> {
        self.system_state.get(id)
    }
    pub fn content_entry(&self, id: &str) -> Option<&ContentEntry> {
        self.content.get(id)
    }
    pub fn content_entries(&self) -> impl Iterator<Item = &ContentEntry> {
        self.content.iter()
    }
}

type QueryHandler =
    Arc<dyn for<'a> Fn(&QueryContext<'a>, &Value) -> Result<Value, EngineError> + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct QueryRegistry {
    handlers: BTreeMap<String, QueryHandler>,
    pub(crate) frozen: bool,
}

impl QueryRegistry {
    pub(crate) fn execute(
        &self,
        context: QueryContext<'_>,
        query: &str,
        input: &Value,
    ) -> Result<Value, EngineError> {
        let handler = self.handlers.get(query).ok_or_else(|| {
            EngineError::validation(
                "QUERY_UNKNOWN",
                format!("query {query} has not been registered"),
            )
        })?;
        handler(&context, input)
    }
}

pub struct QueryRegistryMut<'a> {
    pub(crate) registry: &'a mut QueryRegistry,
}

impl QueryRegistryMut<'_> {
    pub fn register(
        &mut self,
        query: impl Into<String>,
        handler: impl for<'a> Fn(&QueryContext<'a>, &Value) -> Result<Value, EngineError>
        + Send
        + Sync
        + 'static,
    ) -> Result<(), EngineError> {
        let query = query.into();
        if self.registry.frozen {
            return Err(EngineError::forbidden(
                "REGISTRY_FROZEN",
                "queries cannot be registered after engine boot",
            ));
        }
        if query.trim().is_empty() {
            return Err(EngineError::validation(
                "QUERY_ID_INVALID",
                "query IDs cannot be empty",
            ));
        }
        if self.registry.handlers.contains_key(&query) {
            return Err(EngineError::validation(
                "QUERY_DUPLICATE",
                format!("query {query} is already registered"),
            ));
        }
        self.registry.handlers.insert(query, Arc::new(handler));
        Ok(())
    }
}
