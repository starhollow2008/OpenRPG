use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{engine::EngineError, event::OpenRpgEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuestStatus {
    Available,
    Active,
    Completed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventCondition {
    event_type: String,
    payload_equals: BTreeMap<String, Value>,
}

impl EventCondition {
    pub fn new(event_type: impl Into<String>) -> Self {
        Self {
            event_type: event_type.into(),
            payload_equals: BTreeMap::new(),
        }
    }
    pub fn matching(mut self, key: impl Into<String>, value: Value) -> Self {
        self.payload_equals.insert(key.into(), value);
        self
    }
    pub fn event_type(&self) -> &str {
        &self.event_type
    }
    pub fn payload_equals(&self) -> &BTreeMap<String, Value> {
        &self.payload_equals
    }

    fn matches(&self, event: &OpenRpgEvent) -> bool {
        self.event_type == event.event_type()
            && self
                .payload_equals
                .iter()
                .all(|(key, expected)| event.payload().get(key) == Some(expected))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestObjective {
    id: String,
    condition: EventCondition,
    target: u64,
    prerequisites: BTreeSet<String>,
    hidden: bool,
}

impl QuestObjective {
    pub fn new(id: impl Into<String>, condition: EventCondition, target: u64) -> Self {
        Self {
            id: id.into(),
            condition,
            target,
            prerequisites: BTreeSet::new(),
            hidden: false,
        }
    }
    pub fn requiring(mut self, objective_id: impl Into<String>) -> Self {
        self.prerequisites.insert(objective_id.into());
        self
    }
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn condition(&self) -> &EventCondition {
        &self.condition
    }
    pub fn target(&self) -> u64 {
        self.target
    }
    pub fn prerequisites(&self) -> &BTreeSet<String> {
        &self.prerequisites
    }
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestDefinition {
    id: String,
    prerequisites: BTreeSet<String>,
    objectives: BTreeMap<String, QuestObjective>,
    outcomes: BTreeSet<String>,
    repeatable: bool,
}

impl QuestDefinition {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            prerequisites: BTreeSet::new(),
            objectives: BTreeMap::new(),
            outcomes: BTreeSet::new(),
            repeatable: false,
        }
    }
    pub fn requiring_quest(mut self, quest_id: impl Into<String>) -> Self {
        self.prerequisites.insert(quest_id.into());
        self
    }
    pub fn objective(mut self, objective: QuestObjective) -> Self {
        self.objectives.insert(objective.id.clone(), objective);
        self
    }
    pub fn outcome(mut self, outcome_id: impl Into<String>) -> Self {
        self.outcomes.insert(outcome_id.into());
        self
    }
    pub fn repeatable(mut self, repeatable: bool) -> Self {
        self.repeatable = repeatable;
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn prerequisites(&self) -> &BTreeSet<String> {
        &self.prerequisites
    }
    pub fn objectives(&self) -> &BTreeMap<String, QuestObjective> {
        &self.objectives
    }
    pub fn outcomes(&self) -> &BTreeSet<String> {
        &self.outcomes
    }
    pub fn is_repeatable(&self) -> bool {
        self.repeatable
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.id.trim().is_empty() {
            return Err(EngineError::validation(
                "QUEST_ID_INVALID",
                "quest id cannot be empty",
            ));
        }
        for (id, objective) in &self.objectives {
            if id.trim().is_empty() || objective.target == 0 {
                return Err(EngineError::validation(
                    "QUEST_OBJECTIVE_INVALID",
                    format!("objective {id:?} must have an id and a positive target"),
                ));
            }
            for prerequisite in &objective.prerequisites {
                if !self.objectives.contains_key(prerequisite) {
                    return Err(EngineError::validation(
                        "QUEST_OBJECTIVE_PREREQUISITE_UNKNOWN",
                        format!("objective {id} requires unknown objective {prerequisite}"),
                    ));
                }
                if prerequisite == id {
                    return Err(EngineError::validation(
                        "QUEST_OBJECTIVE_CYCLE",
                        format!("objective {id} depends on itself"),
                    ));
                }
            }
        }
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for id in self.objectives.keys() {
            self.visit_objective(id, &mut visiting, &mut visited)?;
        }
        Ok(())
    }

    fn visit_objective(
        &self,
        id: &str,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
    ) -> Result<(), EngineError> {
        if visited.contains(id) {
            return Ok(());
        }
        if !visiting.insert(id.to_string()) {
            return Err(EngineError::validation(
                "QUEST_OBJECTIVE_CYCLE",
                format!("quest objective graph contains a cycle at {id}"),
            ));
        }
        if let Some(objective) = self.objectives.get(id) {
            for prerequisite in &objective.prerequisites {
                self.visit_objective(prerequisite, visiting, visited)?;
            }
        }
        visiting.remove(id);
        visited.insert(id.to_string());
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectiveProgress {
    count: u64,
    completed: bool,
}

impl ObjectiveProgress {
    pub fn count(&self) -> u64 {
        self.count
    }
    pub fn is_completed(&self) -> bool {
        self.completed
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestState {
    status: QuestStatus,
    objectives: BTreeMap<String, ObjectiveProgress>,
    selected_outcome: Option<String>,
}

impl QuestState {
    fn from_definition(definition: &QuestDefinition) -> Self {
        Self {
            status: QuestStatus::Available,
            objectives: definition
                .objectives
                .keys()
                .map(|id| {
                    (
                        id.clone(),
                        ObjectiveProgress {
                            count: 0,
                            completed: false,
                        },
                    )
                })
                .collect(),
            selected_outcome: None,
        }
    }
    pub fn status(&self) -> QuestStatus {
        self.status
    }
    pub fn objectives(&self) -> &BTreeMap<String, ObjectiveProgress> {
        &self.objectives
    }
    pub fn selected_outcome(&self) -> Option<&str> {
        self.selected_outcome.as_deref()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuestLog {
    definitions: BTreeMap<String, QuestDefinition>,
    states: BTreeMap<String, QuestState>,
}

impl QuestLog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&mut self, definition: QuestDefinition) -> Result<(), EngineError> {
        definition.validate()?;
        let id = definition.id.clone();
        if self.definitions.contains_key(&id) {
            return Err(EngineError::validation(
                "QUEST_ALREADY_REGISTERED",
                format!("quest {id} is already registered"),
            ));
        }
        self.states
            .insert(id.clone(), QuestState::from_definition(&definition));
        self.definitions.insert(id, definition);
        Ok(())
    }
    pub fn definition(&self, id: &str) -> Option<&QuestDefinition> {
        self.definitions.get(id)
    }
    pub fn state(&self, id: &str) -> Option<&QuestState> {
        self.states.get(id)
    }

    /// Validate quest prerequisite references and reject prerequisite cycles.
    pub fn validate_graph(&self) -> Result<(), EngineError> {
        for (id, definition) in &self.definitions {
            for prerequisite in &definition.prerequisites {
                if !self.definitions.contains_key(prerequisite) {
                    return Err(EngineError::validation(
                        "QUEST_PREREQUISITE_UNKNOWN",
                        format!("quest {id} requires unknown quest {prerequisite}"),
                    ));
                }
            }
        }
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for id in self.definitions.keys() {
            self.visit_quest(id, &mut visiting, &mut visited)?;
        }
        Ok(())
    }

    fn visit_quest(
        &self,
        id: &str,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
    ) -> Result<(), EngineError> {
        if visited.contains(id) {
            return Ok(());
        }
        if !visiting.insert(id.to_string()) {
            return Err(EngineError::validation(
                "QUEST_PREREQUISITE_CYCLE",
                format!("quest prerequisite graph contains a cycle at {id}"),
            ));
        }
        if let Some(definition) = self.definitions.get(id) {
            for prerequisite in &definition.prerequisites {
                self.visit_quest(prerequisite, visiting, visited)?;
            }
        }
        visiting.remove(id);
        visited.insert(id.to_string());
        Ok(())
    }

    pub fn accept(&mut self, id: &str) -> Result<(), EngineError> {
        let definition = self.definitions.get(id).ok_or_else(|| {
            EngineError::validation("QUEST_UNKNOWN", format!("quest {id} is not registered"))
        })?;
        for prerequisite in &definition.prerequisites {
            if self.states.get(prerequisite).map(|state| state.status)
                != Some(QuestStatus::Completed)
            {
                return Err(EngineError::validation(
                    "QUEST_PREREQUISITE_MISSING",
                    format!("quest {id} requires completed quest {prerequisite}"),
                ));
            }
        }
        let state = self.states.get_mut(id).expect("registered quest has state");
        match state.status {
            QuestStatus::Available => state.status = QuestStatus::Active,
            QuestStatus::Completed | QuestStatus::Failed if definition.repeatable => {
                *state = QuestState::from_definition(definition);
                state.status = QuestStatus::Active;
            }
            _ => {
                return Err(EngineError::validation(
                    "QUEST_NOT_ACCEPTABLE",
                    format!("quest {id} cannot be accepted in its current state"),
                ));
            }
        }
        if state.objectives.is_empty() {
            state.status = QuestStatus::Completed;
        }
        Ok(())
    }

    pub fn process_event(&mut self, event: &OpenRpgEvent) -> Vec<String> {
        let mut changed = Vec::new();
        for (quest_id, definition) in &self.definitions {
            let Some(state) = self.states.get_mut(quest_id) else {
                continue;
            };
            if state.status != QuestStatus::Active {
                continue;
            }
            for (objective_id, objective) in &definition.objectives {
                let ready = objective.prerequisites.iter().all(|required| {
                    state
                        .objectives
                        .get(required)
                        .is_some_and(|progress| progress.completed)
                });
                if !ready || !objective.condition.matches(event) {
                    continue;
                }
                let progress = state
                    .objectives
                    .get_mut(objective_id)
                    .expect("definition and state objectives match");
                if progress.completed {
                    continue;
                }
                progress.count = progress.count.saturating_add(1).min(objective.target);
                progress.completed = progress.count >= objective.target;
                changed.push(format!("{quest_id}:{objective_id}"));
            }
            if state.objectives.values().all(|progress| progress.completed) {
                state.status = QuestStatus::Completed;
            }
        }
        changed
    }

    pub fn fail(&mut self, id: &str) -> Result<(), EngineError> {
        let state = self.states.get_mut(id).ok_or_else(|| {
            EngineError::validation("QUEST_UNKNOWN", format!("quest {id} is not registered"))
        })?;
        if state.status != QuestStatus::Active {
            return Err(EngineError::validation(
                "QUEST_NOT_ACTIVE",
                format!("quest {id} is not active"),
            ));
        }
        state.status = QuestStatus::Failed;
        Ok(())
    }

    pub fn choose_outcome(&mut self, id: &str, outcome: &str) -> Result<(), EngineError> {
        let definition = self.definitions.get(id).ok_or_else(|| {
            EngineError::validation("QUEST_UNKNOWN", format!("quest {id} is not registered"))
        })?;
        if !definition.outcomes.contains(outcome) {
            return Err(EngineError::validation(
                "QUEST_OUTCOME_UNKNOWN",
                format!("outcome {outcome} is not defined for quest {id}"),
            ));
        }
        let state = self.states.get_mut(id).expect("registered quest has state");
        if state.status != QuestStatus::Completed {
            return Err(EngineError::validation(
                "QUEST_NOT_COMPLETED",
                format!("quest {id} must be completed before selecting an outcome"),
            ));
        }
        if state.selected_outcome.is_some() {
            return Err(EngineError::validation(
                "QUEST_OUTCOME_ALREADY_SELECTED",
                format!("quest {id} already has a selected outcome"),
            ));
        }
        state.selected_outcome = Some(outcome.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(kind: &str) -> OpenRpgEvent {
        OpenRpgEvent::new("event:1", kind, 1, json!({"target":"wolf"}))
    }

    #[test]
    fn event_updates_objectives_in_dependency_order_and_completes_quest() {
        let first = QuestObjective::new("collect", EventCondition::new("item.collected"), 1);
        let second = QuestObjective::new(
            "defeat",
            EventCondition::new("enemy.defeated").matching("target", json!("wolf")),
            2,
        )
        .requiring("collect");
        let definition = QuestDefinition::new("story:trial")
            .objective(first)
            .objective(second)
            .outcome("peace");
        let mut log = QuestLog::new();
        log.register(definition).unwrap();
        log.accept("story:trial").unwrap();
        assert_eq!(
            log.process_event(&event("enemy.defeated")),
            Vec::<String>::new()
        );
        log.process_event(&event("item.collected"));
        log.process_event(&event("enemy.defeated"));
        log.process_event(&event("enemy.defeated"));
        assert_eq!(
            log.state("story:trial").unwrap().status(),
            QuestStatus::Completed
        );
        log.choose_outcome("story:trial", "peace").unwrap();
        assert_eq!(
            log.state("story:trial").unwrap().selected_outcome(),
            Some("peace")
        );
    }

    #[test]
    fn enforces_quest_prerequisites_and_repeatability() {
        let mut log = QuestLog::new();
        log.register(QuestDefinition::new("a").objective(QuestObjective::new(
            "done",
            EventCondition::new("done"),
            1,
        )))
        .unwrap();
        log.register(QuestDefinition::new("b").requiring_quest("a"))
            .unwrap();
        assert_eq!(
            log.accept("b").unwrap_err().code(),
            "QUEST_PREREQUISITE_MISSING"
        );
        log.accept("a").unwrap();
        log.process_event(&event("done"));
        log.accept("b").unwrap();
    }

    #[test]
    fn validates_objective_graph_and_outcome_selection() {
        let cyclic = QuestDefinition::new("cycle")
            .objective(QuestObjective::new("a", EventCondition::new("a"), 1).requiring("b"))
            .objective(QuestObjective::new("b", EventCondition::new("b"), 1).requiring("a"));
        assert_eq!(
            cyclic.validate().unwrap_err().code(),
            "QUEST_OBJECTIVE_CYCLE"
        );
        let mut log = QuestLog::new();
        log.register(QuestDefinition::new("empty").outcome("win"))
            .unwrap();
        log.accept("empty").unwrap();
        assert_eq!(log.state("empty").unwrap().status(), QuestStatus::Completed);
        log.choose_outcome("empty", "unknown").unwrap_err();
    }
}
