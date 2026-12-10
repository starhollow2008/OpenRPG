use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::entity::EntityId;

/// Priority hints for frontend announcements.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementPriority {
    Low,
    #[default]
    Normal,
    High,
}

/// Presentation-neutral accessibility hints for frontend consumers.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AccessibilityMetadata {
    pub announcement_key: Option<String>,
    pub detail_key: Option<String>,
    pub priority: AnnouncementPriority,
    pub interrupt: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenRpgEvent {
    id: String,
    event_type: String,
    tick: u64,
    #[serde(default)]
    source: Option<EntityId>,
    #[serde(default)]
    target: Option<EntityId>,
    #[serde(default)]
    accessibility: Option<AccessibilityMetadata>,
    payload: Value,
}

impl OpenRpgEvent {
    pub fn new(
        id: impl Into<String>,
        event_type: impl Into<String>,
        tick: u64,
        payload: Value,
    ) -> Self {
        Self {
            id: id.into(),
            event_type: event_type.into(),
            tick,
            source: None,
            target: None,
            accessibility: None,
            payload,
        }
    }

    pub fn with_source(mut self, source: EntityId) -> Self {
        self.source = Some(source);
        self
    }

    pub fn with_target(mut self, target: EntityId) -> Self {
        self.target = Some(target);
        self
    }

    pub fn with_accessibility(mut self, metadata: AccessibilityMetadata) -> Self {
        self.accessibility = Some(metadata);
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn event_type(&self) -> &str {
        &self.event_type
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn source(&self) -> Option<&EntityId> {
        self.source.as_ref()
    }
    pub fn target(&self) -> Option<&EntityId> {
        self.target.as_ref()
    }

    pub fn payload(&self) -> &Value {
        &self.payload
    }
    pub fn accessibility(&self) -> Option<&AccessibilityMetadata> {
        self.accessibility.as_ref()
    }
}

pub type Event = OpenRpgEvent;

/// A structured request for input from the consuming frontend.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputRequest {
    id: String,
    kind: String,
    actor_id: Option<EntityId>,
    #[serde(default)]
    accessibility: Option<AccessibilityMetadata>,
    payload: Value,
}

type EventListener = Arc<dyn Fn(&OpenRpgEvent) + Send + Sync>;

/// In-process event subscriptions. Listener invocation follows registration order.
#[derive(Default)]
pub struct EventBus {
    next_id: u64,
    listeners: BTreeMap<String, Vec<(u64, EventListener)>>,
    listener_failures: AtomicU64,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct EventSubscriptionId(u64);

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(
        &mut self,
        event_type: impl Into<String>,
        listener: impl Fn(&OpenRpgEvent) + Send + Sync + 'static,
    ) -> Result<EventSubscriptionId, crate::engine::EngineError> {
        let id = EventSubscriptionId(self.next_id);
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| {
            crate::engine::EngineError::validation(
                "EVENT_LISTENER_COUNTER_EXHAUSTED",
                "event listener subscription counter is exhausted",
            )
        })?;
        self.listeners
            .entry(event_type.into())
            .or_default()
            .push((id.0, Arc::new(listener)));
        Ok(id)
    }

    pub fn unsubscribe(&mut self, subscription: EventSubscriptionId) -> bool {
        for listeners in self.listeners.values_mut() {
            if let Some(index) = listeners.iter().position(|(id, _)| *id == subscription.0) {
                listeners.remove(index);
                return true;
            }
        }
        false
    }

    pub fn dispatch(&self, event: &OpenRpgEvent) -> usize {
        let Some(listeners) = self.listeners.get(event.event_type()) else {
            return 0;
        };
        let mut delivered = 0;
        for (_, listener) in listeners {
            if catch_unwind(AssertUnwindSafe(|| listener(event))).is_ok() {
                delivered += 1;
            } else {
                self.listener_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
        delivered
    }

    pub fn listener_failure_count(&self) -> u64 {
        self.listener_failures.load(Ordering::Relaxed)
    }

    pub fn listener_count(&self, event_type: &str) -> usize {
        self.listeners.get(event_type).map_or(0, Vec::len)
    }
}

impl InputRequest {
    pub fn new(
        id: impl Into<String>,
        kind: impl Into<String>,
        actor_id: Option<EntityId>,
        payload: Value,
    ) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            actor_id,
            accessibility: None,
            payload,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn kind(&self) -> &str {
        &self.kind
    }
    pub fn actor_id(&self) -> Option<&EntityId> {
        self.actor_id.as_ref()
    }
    pub fn payload(&self) -> &Value {
        &self.payload
    }
    pub fn with_accessibility(mut self, metadata: AccessibilityMetadata) -> Self {
        self.accessibility = Some(metadata);
        self
    }
    pub fn accessibility(&self) -> Option<&AccessibilityMetadata> {
        self.accessibility.as_ref()
    }
}
