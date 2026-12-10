use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    command::CommandOutcome,
    engine::{EngineError, ModuleRegistrar},
    event::OpenRpgEvent,
    module::ModuleDescriptor,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuestStatus {
    Available,
    Active,
    Completed,
    Failed,
}

/// The nine objective families defined by the quest specification.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestObjectiveType {
    KillEntityType,
    CollectItem,
    ReachLocation,
    TalkToNpc,
    SetWorldFlag,
    SurviveEncounter,
    CraftItem,
    DialogueChoice,
    SkillCheck,
}

impl QuestObjectiveType {
    pub fn event_type(self) -> &'static str {
        match self {
            Self::KillEntityType => "combat.entity_killed",
            Self::CollectItem => "inventory.item_collected",
            Self::ReachLocation => "world.location_reached",
            Self::TalkToNpc => "dialogue.npc_talked",
            Self::SetWorldFlag => "world.flag_set",
            Self::SurviveEncounter => "encounter.survived",
            Self::CraftItem => "crafting.item_crafted",
            Self::DialogueChoice => "dialogue.choice_made",
            Self::SkillCheck => "skill.check_completed",
        }
    }
}

/// Typed reward instructions returned to the engine for atomic application.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QuestReward {
    Experience { amount: u64 },
    Item { item_id: String, quantity: u32 },
    WorldFlag { key: String, value: bool },
    Reputation { faction_id: String, amount: i64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestOutcomeResult {
    pub quest_id: String,
    pub outcome_id: String,
    pub rewards: Vec<QuestReward>,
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

    fn increment(&self, event: &OpenRpgEvent) -> u64 {
        ["quantity", "amount", "count"]
            .iter()
            .find_map(|key| event.payload().get(*key).and_then(Value::as_u64))
            .unwrap_or(1)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestObjective {
    id: String,
    condition: EventCondition,
    target: u64,
    prerequisites: BTreeSet<String>,
    hidden: bool,
    #[serde(default)]
    objective_type: Option<QuestObjectiveType>,
}

impl QuestObjective {
    pub fn new(id: impl Into<String>, condition: EventCondition, target: u64) -> Self {
        Self {
            id: id.into(),
            condition,
            target,
            prerequisites: BTreeSet::new(),
            hidden: false,
            objective_type: None,
        }
    }
    pub fn typed(id: impl Into<String>, objective_type: QuestObjectiveType, target: u64) -> Self {
        Self {
            objective_type: Some(objective_type),
            ..Self::new(id, EventCondition::new(objective_type.event_type()), target)
        }
    }
    pub fn objective_type(&self) -> Option<QuestObjectiveType> {
        self.objective_type
    }
    pub fn matching(mut self, key: impl Into<String>, value: Value) -> Self {
        self.condition = self.condition.matching(key, value);
        self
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
    #[serde(default)]
    time_limit_ticks: Option<u64>,
    #[serde(default)]
    failure_conditions: Vec<EventCondition>,
    #[serde(default)]
    outcome_rewards: BTreeMap<String, Vec<QuestReward>>,
}

impl QuestDefinition {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            prerequisites: BTreeSet::new(),
            objectives: BTreeMap::new(),
            outcomes: BTreeSet::new(),
            repeatable: false,
            time_limit_ticks: None,
            failure_conditions: Vec::new(),
            outcome_rewards: BTreeMap::new(),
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
    pub fn time_limit(mut self, ticks: u64) -> Self {
        self.time_limit_ticks = Some(ticks);
        self
    }
    pub fn fail_when(mut self, condition: EventCondition) -> Self {
        self.failure_conditions.push(condition);
        self
    }
    pub fn outcome_with_rewards(
        mut self,
        outcome_id: impl Into<String>,
        rewards: Vec<QuestReward>,
    ) -> Self {
        let id = outcome_id.into();
        self.outcomes.insert(id.clone());
        self.outcome_rewards.insert(id, rewards);
        self
    }
    pub fn time_limit_ticks(&self) -> Option<u64> {
        self.time_limit_ticks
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
        for (outcome, rewards) in &self.outcome_rewards {
            if !self.outcomes.contains(outcome) {
                return Err(EngineError::validation(
                    "QUEST_REWARD_OUTCOME_UNKNOWN",
                    format!("rewards refer to undefined outcome {outcome}"),
                ));
            }
            for reward in rewards {
                let invalid = match reward {
                    QuestReward::Item { item_id, quantity } => {
                        item_id.trim().is_empty() || *quantity == 0
                    }
                    QuestReward::WorldFlag { key, .. } => key.trim().is_empty(),
                    QuestReward::Reputation { faction_id, .. } => faction_id.trim().is_empty(),
                    QuestReward::Experience { .. } => false,
                };
                if invalid {
                    return Err(EngineError::validation(
                        "QUEST_REWARD_INVALID",
                        format!("outcome {outcome} contains an invalid reward"),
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
    #[serde(default)]
    accepted_at_tick: Option<u64>,
    #[serde(default)]
    expires_at_tick: Option<u64>,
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
            accepted_at_tick: None,
            expires_at_tick: None,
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
    pub fn expires_at_tick(&self) -> Option<u64> {
        self.expires_at_tick
    }
    pub fn accepted_at_tick(&self) -> Option<u64> {
        self.accepted_at_tick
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

    pub fn states(&self) -> impl Iterator<Item = (&str, &QuestState)> {
        self.states.iter().map(|(id, state)| (id.as_str(), state))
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
        self.accept_at(id, 0)
    }

    pub fn accept_at(&mut self, id: &str, current_tick: u64) -> Result<(), EngineError> {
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
        state.accepted_at_tick = Some(current_tick);
        state.expires_at_tick = definition
            .time_limit_ticks
            .map(|limit| current_tick.saturating_add(limit));
        Ok(())
    }

    /// Expires active quests whose deadline is at or before `current_tick`.
    /// BTreeMap iteration makes simultaneous expiry order deterministic.
    pub fn expire_due(&mut self, current_tick: u64) -> Vec<String> {
        let mut expired = Vec::new();
        for (id, state) in &mut self.states {
            if state.status == QuestStatus::Active
                && state
                    .expires_at_tick
                    .is_some_and(|deadline| current_tick >= deadline)
            {
                state.status = QuestStatus::Failed;
                expired.push(id.clone());
            }
        }
        expired
    }

    pub fn process_event(&mut self, event: &OpenRpgEvent) -> Vec<String> {
        let mut changed: Vec<String> = self
            .expire_due(event.tick())
            .into_iter()
            .map(|id| format!("{id}:expired"))
            .collect();
        for (quest_id, definition) in &self.definitions {
            let Some(state) = self.states.get_mut(quest_id) else {
                continue;
            };
            if state.status != QuestStatus::Active {
                continue;
            }
            if definition
                .failure_conditions
                .iter()
                .any(|condition| condition.matches(event))
            {
                state.status = QuestStatus::Failed;
                changed.push(format!("{quest_id}:failed"));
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
                progress.count = progress
                    .count
                    .saturating_add(objective.condition.increment(event))
                    .min(objective.target);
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
        self.choose_outcome_result(id, outcome).map(|_| ())
    }

    pub fn choose_outcome_result(
        &mut self,
        id: &str,
        outcome: &str,
    ) -> Result<QuestOutcomeResult, EngineError> {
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
        Ok(QuestOutcomeResult {
            quest_id: id.to_string(),
            outcome_id: outcome.to_string(),
            rewards: definition
                .outcome_rewards
                .get(outcome)
                .cloned()
                .unwrap_or_default(),
        })
    }
}

/// Optional quest package command/query registrations.
pub struct QuestModule;

impl QuestModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-quest", "0.1.0").on_register(register_quest_module)
    }
}

pub fn register_quest_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar
        .commands_mut()
        .register("quest:accept", |context, command| {
            let quest_id = required_payload_string(command.payload(), "quest_id")?;
            context.accept_quest(quest_id)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("quest:fail", |context, command| {
            let quest_id = required_payload_string(command.payload(), "quest_id")?;
            context.fail_quest(quest_id)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .commands_mut()
        .register("quest:choose_outcome", |context, command| {
            let quest_id = required_payload_string(command.payload(), "quest_id")?;
            let outcome_id = required_payload_string(command.payload(), "outcome_id")?;
            context.choose_quest_outcome(quest_id, outcome_id)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .queries_mut()
        .register("quest:status", |context, input| {
            let quest_id = required_payload_string(input, "quest_id")?;
            context
                .quest_log()
                .state(quest_id)
                .map(serde_json::to_value)
                .transpose()
                .map(|state| state.unwrap_or(Value::Null))
                .map_err(|error| {
                    EngineError::internal("QUEST_STATE_SERIALIZE_FAILED", error.to_string())
                })
        })?;
    registrar
        .queries_mut()
        .register("quest:list", |context, _| {
            serde_json::to_value(context.quest_log().states().collect::<BTreeMap<_, _>>()).map_err(
                |error| EngineError::internal("QUEST_STATE_SERIALIZE_FAILED", error.to_string()),
            )
        })?;
    Ok(())
}

fn required_payload_string<'a>(payload: &'a Value, key: &str) -> Result<&'a str, EngineError> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "QUEST_COMMAND_ARGUMENT_INVALID",
                format!("quest command requires a non-empty {key}"),
            )
        })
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

    #[test]
    fn all_nine_typed_objective_families_have_stable_event_contracts() {
        let types = [
            QuestObjectiveType::KillEntityType,
            QuestObjectiveType::CollectItem,
            QuestObjectiveType::ReachLocation,
            QuestObjectiveType::TalkToNpc,
            QuestObjectiveType::SetWorldFlag,
            QuestObjectiveType::SurviveEncounter,
            QuestObjectiveType::CraftItem,
            QuestObjectiveType::DialogueChoice,
            QuestObjectiveType::SkillCheck,
        ];
        let definition = types.into_iter().enumerate().fold(
            QuestDefinition::new("quest:all_types"),
            |definition, (index, kind)| {
                definition.objective(QuestObjective::typed(format!("objective_{index}"), kind, 1))
            },
        );
        definition.validate().unwrap();
        for kind in types {
            assert!(!kind.event_type().is_empty());
        }
        assert_eq!(
            definition
                .objectives()
                .values()
                .filter(|objective| objective.objective_type().is_some())
                .count(),
            9
        );
        let mut log = QuestLog::new();
        log.register(definition).unwrap();
        log.accept("quest:all_types").unwrap();
        for (index, kind) in types.into_iter().enumerate() {
            let event = OpenRpgEvent::new(
                format!("event:{index}"),
                kind.event_type(),
                index as u64,
                json!({}),
            );
            log.process_event(&event);
        }
        assert_eq!(
            log.state("quest:all_types").unwrap().status(),
            QuestStatus::Completed
        );
    }

    #[test]
    fn timed_quests_expire_at_deadline_and_failure_conditions_fail_early() {
        let timed = QuestDefinition::new("quest:timed")
            .time_limit(5)
            .objective(QuestObjective::new("wait", EventCondition::new("never"), 1));
        let doomed = QuestDefinition::new("quest:doomed")
            .fail_when(EventCondition::new("escort.killed"))
            .objective(QuestObjective::new(
                "escort",
                EventCondition::new("escort.safe"),
                1,
            ));
        let mut log = QuestLog::new();
        log.register(timed).unwrap();
        log.register(doomed).unwrap();
        log.accept_at("quest:timed", 10).unwrap();
        log.accept_at("quest:doomed", 10).unwrap();
        assert!(log.expire_due(14).is_empty());
        assert_eq!(log.expire_due(15), vec!["quest:timed"]);
        assert_eq!(
            log.state("quest:timed").unwrap().status(),
            QuestStatus::Failed
        );
        log.process_event(&OpenRpgEvent::new("e", "escort.killed", 11, json!({})));
        assert_eq!(
            log.state("quest:doomed").unwrap().status(),
            QuestStatus::Failed
        );
    }

    #[test]
    fn outcome_selection_returns_typed_rewards_for_atomic_engine_application() {
        let definition = QuestDefinition::new("quest:reward").outcome_with_rewards(
            "saved_village",
            vec![
                QuestReward::Experience { amount: 125 },
                QuestReward::Item {
                    item_id: "item:medal".into(),
                    quantity: 1,
                },
                QuestReward::WorldFlag {
                    key: "village.saved".into(),
                    value: true,
                },
                QuestReward::Reputation {
                    faction_id: "faction:town".into(),
                    amount: 10,
                },
            ],
        );
        let mut log = QuestLog::new();
        log.register(definition).unwrap();
        log.accept("quest:reward").unwrap();
        let result = log
            .choose_outcome_result("quest:reward", "saved_village")
            .unwrap();
        assert_eq!(result.quest_id, "quest:reward");
        assert_eq!(result.rewards.len(), 4);
        assert_eq!(
            log.state("quest:reward").unwrap().selected_outcome(),
            Some("saved_village")
        );
    }

    #[test]
    fn objective_event_quantity_advances_counter_by_reported_amount() {
        let definition = QuestDefinition::new("quest:bulk_collect").objective(
            QuestObjective::typed("ore", QuestObjectiveType::CollectItem, 5),
        );
        let mut log = QuestLog::new();
        log.register(definition).unwrap();
        log.accept("quest:bulk_collect").unwrap();
        let event = OpenRpgEvent::new("e", "inventory.item_collected", 1, json!({"quantity": 3}));
        log.process_event(&event);
        assert_eq!(
            log.state("quest:bulk_collect").unwrap().objectives()["ore"].count(),
            3
        );
    }
}
