//! Data-driven dialogue graphs and serializable conversation sessions.
//!
//! Conditions are evaluated against a caller-provided snapshot and consequences
//! are returned as data for the host game to apply through its own systems.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;
use crate::{factions::FactionState, rng::DeterministicRng};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DialogueGraph {
    pub id: String,
    pub start_node_id: String,
    pub nodes: BTreeMap<String, DialogueNode>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DialogueNode {
    pub id: String,
    pub speaker_id: Option<String>,
    pub text_key: String,
    #[serde(default)]
    pub options: Vec<DialogueOption>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DialogueOption {
    pub id: String,
    pub text_key: String,
    pub target_node_id: Option<String>,
    #[serde(default)]
    pub conditions: Vec<DialogueCondition>,
    #[serde(default)]
    pub consequences: Vec<DialogueConsequence>,
}

/// A deliberately small, serializable condition vocabulary. More complex
/// checks can be resolved by the host and supplied as named boolean facts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DialogueCondition {
    Fact {
        key: String,
        expected: bool,
    },
    Flag {
        key: String,
        expected: bool,
    },
    Variable {
        key: String,
        comparison: Comparison,
        value: Value,
    },
    Reputation {
        faction_id: String,
        comparison: Comparison,
        value: i64,
    },
    QuestState {
        quest_id: String,
        state: String,
    },
    HistoryContains {
        entry_id: String,
    },
    SkillCheck {
        check_id: String,
        expected_success: bool,
    },
}

/// A deterministic skill check result suitable for command traces and saves.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DialogueSkillCheckResult {
    pub skill_id: String,
    pub modifier: i32,
    pub difficulty: i32,
    pub roll: u32,
    pub total: i64,
    pub success: bool,
}

/// Resolves a d20 skill check using the engine's seeded random stream.
pub fn resolve_skill_check(
    skill_id: impl Into<String>,
    modifier: i32,
    difficulty: i32,
    rng: &mut DeterministicRng,
) -> Result<DialogueSkillCheckResult, EngineError> {
    let skill_id = skill_id.into();
    if skill_id.trim().is_empty() {
        return Err(dialogue_error(
            "DIALOGUE_SKILL_ID_EMPTY",
            "skill id cannot be empty",
        ));
    }
    let roll = rng.range_u32(1..=20);
    let total = i64::from(roll) + i64::from(modifier);
    Ok(DialogueSkillCheckResult {
        skill_id,
        modifier,
        difficulty,
        roll,
        total,
        success: total >= i64::from(difficulty),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DialogueConsequence {
    SetFlag { key: String, value: bool },
    SetVariable { key: String, value: Value },
    AdjustReputation { faction_id: String, amount: i64 },
    SetQuestState { quest_id: String, state: String },
    EmitEvent { event_type: String, payload: Value },
    Custom { kind: String, data: Value },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DialogueContext {
    #[serde(default)]
    pub facts: BTreeMap<String, bool>,
    #[serde(default)]
    pub flags: BTreeMap<String, bool>,
    #[serde(default)]
    pub variables: BTreeMap<String, Value>,
    #[serde(default)]
    pub reputations: BTreeMap<String, i64>,
    #[serde(default)]
    pub quest_states: BTreeMap<String, String>,
    #[serde(default)]
    pub history: BTreeSet<String>,
    #[serde(default)]
    pub skill_checks: BTreeMap<String, DialogueSkillCheckResult>,
}

impl DialogueContext {
    /// Copies the selected entity's registered faction reputations into this
    /// evaluation snapshot so dialogue and faction rules share one source.
    pub fn with_faction_state(mut self, factions: &FactionState, entity_id: &str) -> Self {
        for faction in factions.factions() {
            if let Some(reputation) = factions.reputation(entity_id, &faction.id) {
                self.reputations.insert(faction.id.clone(), reputation);
            }
        }
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DialogueHistoryEntry {
    pub node_id: String,
    pub option_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DialogueSession {
    pub id: String,
    pub graph_id: String,
    pub current_node_id: String,
    pub history: Vec<DialogueHistoryEntry>,
    pub finished: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DialogueChoiceResult {
    pub node: DialogueNode,
    pub consequences: Vec<DialogueConsequence>,
    pub finished: bool,
}

impl DialogueGraph {
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.id.trim().is_empty() {
            return Err(dialogue_error(
                "DIALOGUE_ID_EMPTY",
                "dialogue graph id cannot be empty",
            ));
        }
        if !self.nodes.contains_key(&self.start_node_id) {
            return Err(dialogue_error(
                "DIALOGUE_START_NODE_MISSING",
                format!("start node {} does not exist", self.start_node_id),
            ));
        }
        for (key, node) in &self.nodes {
            if key != &node.id || node.id.trim().is_empty() || node.text_key.trim().is_empty() {
                return Err(dialogue_error(
                    "DIALOGUE_NODE_INVALID",
                    format!("node key {key:?} must match a node with a non-empty id and text key"),
                ));
            }
            let mut option_ids = BTreeSet::new();
            for option in &node.options {
                if option.id.trim().is_empty()
                    || option.text_key.trim().is_empty()
                    || !option_ids.insert(&option.id)
                {
                    return Err(dialogue_error(
                        "DIALOGUE_OPTION_INVALID",
                        format!("node {key} has an empty or duplicate option id/text key"),
                    ));
                }
                if let Some(target) = &option.target_node_id
                    && !self.nodes.contains_key(target)
                {
                    return Err(dialogue_error(
                        "DIALOGUE_TARGET_MISSING",
                        format!(
                            "option {} in node {key} targets missing node {target}",
                            option.id
                        ),
                    ));
                }
            }
        }
        let mut reachable = BTreeSet::new();
        let mut pending = vec![self.start_node_id.as_str()];
        while let Some(node_id) = pending.pop() {
            if !reachable.insert(node_id) {
                continue;
            }
            if let Some(node) = self.nodes.get(node_id) {
                pending.extend(
                    node.options
                        .iter()
                        .filter_map(|option| option.target_node_id.as_deref()),
                );
            }
        }
        let unreachable = self
            .nodes
            .keys()
            .filter(|node_id| !reachable.contains(node_id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        if !unreachable.is_empty() {
            return Err(dialogue_error(
                "DIALOGUE_NODE_UNREACHABLE",
                format!(
                    "dialogue graph contains unreachable nodes: {}",
                    unreachable.join(", ")
                ),
            ));
        }
        Ok(())
    }

    pub fn start_session(
        &self,
        session_id: impl Into<String>,
    ) -> Result<DialogueSession, EngineError> {
        self.validate()?;
        let session_id = session_id.into();
        if session_id.trim().is_empty() {
            return Err(dialogue_error(
                "DIALOGUE_SESSION_ID_EMPTY",
                "dialogue session id cannot be empty",
            ));
        }
        Ok(DialogueSession {
            id: session_id,
            graph_id: self.id.clone(),
            current_node_id: self.start_node_id.clone(),
            history: vec![DialogueHistoryEntry {
                node_id: self.start_node_id.clone(),
                option_id: None,
            }],
            finished: false,
        })
    }

    pub fn available_options<'a>(
        &'a self,
        session: &DialogueSession,
        context: &DialogueContext,
    ) -> Result<Vec<&'a DialogueOption>, EngineError> {
        let node = self.session_node(session)?;
        Ok(node
            .options
            .iter()
            .filter(|option| {
                option
                    .conditions
                    .iter()
                    .all(|condition| condition.evaluate(context))
            })
            .collect())
    }

    pub fn choose(
        &self,
        session: &mut DialogueSession,
        option_id: &str,
        context: &DialogueContext,
    ) -> Result<DialogueChoiceResult, EngineError> {
        let node = self.session_node(session)?.clone();
        let option = node
            .options
            .iter()
            .find(|option| option.id == option_id)
            .ok_or_else(|| {
                dialogue_error(
                    "DIALOGUE_OPTION_UNKNOWN",
                    format!("option {option_id} does not exist in node {}", node.id),
                )
            })?;
        if !option
            .conditions
            .iter()
            .all(|condition| condition.evaluate(context))
        {
            return Err(dialogue_error(
                "DIALOGUE_OPTION_UNAVAILABLE",
                format!("option {option_id} is unavailable"),
            ));
        }
        let consequences = option.consequences.clone();
        if let Some(target) = &option.target_node_id {
            session.current_node_id = target.clone();
            session.history.push(DialogueHistoryEntry {
                node_id: target.clone(),
                option_id: Some(option.id.clone()),
            });
            session.finished = false;
        } else {
            session.history.push(DialogueHistoryEntry {
                node_id: node.id.clone(),
                option_id: Some(option.id.clone()),
            });
            session.finished = true;
        }
        let current = if session.finished {
            node
        } else {
            self.nodes
                .get(&session.current_node_id)
                .cloned()
                .ok_or_else(|| {
                    dialogue_error(
                        "DIALOGUE_TARGET_MISSING",
                        "current dialogue node no longer exists",
                    )
                })?
        };
        Ok(DialogueChoiceResult {
            node: current,
            consequences,
            finished: session.finished,
        })
    }

    fn session_node(&self, session: &DialogueSession) -> Result<&DialogueNode, EngineError> {
        if session.graph_id != self.id {
            return Err(dialogue_error(
                "DIALOGUE_SESSION_GRAPH_MISMATCH",
                "session belongs to a different dialogue graph",
            ));
        }
        if session.finished {
            return Err(dialogue_error(
                "DIALOGUE_SESSION_FINISHED",
                "dialogue session has finished",
            ));
        }
        let Some(first) = session.history.first() else {
            return Err(dialogue_error(
                "DIALOGUE_SESSION_HISTORY_INVALID",
                "dialogue session history cannot be empty",
            ));
        };
        if first.node_id != self.start_node_id || first.option_id.is_some() {
            return Err(dialogue_error(
                "DIALOGUE_SESSION_HISTORY_INVALID",
                "dialogue session history must begin at the graph start node",
            ));
        }
        if session.history.last().map(|entry| entry.node_id.as_str())
            != Some(session.current_node_id.as_str())
        {
            return Err(dialogue_error(
                "DIALOGUE_SESSION_HISTORY_INVALID",
                "dialogue session current node does not match its history",
            ));
        }
        for pair in session.history.windows(2) {
            let source = self.nodes.get(&pair[0].node_id).ok_or_else(|| {
                dialogue_error(
                    "DIALOGUE_SESSION_HISTORY_INVALID",
                    format!("history references missing node {}", pair[0].node_id),
                )
            })?;
            let option_id = pair[1].option_id.as_deref().ok_or_else(|| {
                dialogue_error(
                    "DIALOGUE_SESSION_HISTORY_INVALID",
                    "every dialogue transition must record the selected option",
                )
            })?;
            let option = source
                .options
                .iter()
                .find(|option| option.id == option_id)
                .ok_or_else(|| {
                    dialogue_error(
                        "DIALOGUE_SESSION_HISTORY_INVALID",
                        format!("history references missing option {option_id}"),
                    )
                })?;
            if option.target_node_id.as_deref() != Some(pair[1].node_id.as_str()) {
                return Err(dialogue_error(
                    "DIALOGUE_SESSION_HISTORY_INVALID",
                    format!(
                        "option {option_id} does not lead to history node {}",
                        pair[1].node_id
                    ),
                ));
            }
        }
        self.nodes.get(&session.current_node_id).ok_or_else(|| {
            dialogue_error(
                "DIALOGUE_NODE_MISSING",
                format!("current node {} does not exist", session.current_node_id),
            )
        })
    }
}

impl DialogueCondition {
    pub fn evaluate(&self, context: &DialogueContext) -> bool {
        match self {
            Self::Fact { key, expected } => context.facts.get(key) == Some(expected),
            Self::Flag { key, expected } => context.flags.get(key) == Some(expected),
            Self::Variable {
                key,
                comparison,
                value,
            } => context
                .variables
                .get(key)
                .is_some_and(|actual| compare_json(actual, value, *comparison)),
            Self::Reputation {
                faction_id,
                comparison,
                value,
            } => context
                .reputations
                .get(faction_id)
                .is_some_and(|actual| compare_ordering(actual.cmp(value), *comparison)),
            Self::QuestState { quest_id, state } => {
                context.quest_states.get(quest_id) == Some(state)
            }
            Self::HistoryContains { entry_id } => context.history.contains(entry_id),
            Self::SkillCheck {
                check_id,
                expected_success,
            } => context
                .skill_checks
                .get(check_id)
                .is_some_and(|result| result.success == *expected_success),
        }
    }
}

fn compare_json(left: &Value, right: &Value, comparison: Comparison) -> bool {
    let ordering = match (left, right) {
        (Value::Number(a), Value::Number(b)) => compare_numbers(a, b),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
        _ => None,
    };
    ordering.is_some_and(|value| compare_ordering(value, comparison))
}

fn compare_numbers(
    left: &serde_json::Number,
    right: &serde_json::Number,
) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;

    if let (Some(left), Some(right)) = (left.as_i64(), right.as_i64()) {
        return Some(left.cmp(&right));
    }
    if let (Some(left), Some(right)) = (left.as_u64(), right.as_u64()) {
        return Some(left.cmp(&right));
    }
    if let Some(left) = left.as_i64() {
        let right = right.as_u64()?;
        return Some(if left < 0 {
            Ordering::Less
        } else {
            (left as u64).cmp(&right)
        });
    }
    if let Some(right) = right.as_i64() {
        let left = left.as_u64()?;
        return Some(if right < 0 {
            Ordering::Greater
        } else {
            left.cmp(&(right as u64))
        });
    }
    left.as_f64()?.partial_cmp(&right.as_f64()?)
}

fn compare_ordering(ordering: std::cmp::Ordering, comparison: Comparison) -> bool {
    use std::cmp::Ordering::*;
    match comparison {
        Comparison::Equal => ordering == Equal,
        Comparison::NotEqual => ordering != Equal,
        Comparison::Greater => ordering == Greater,
        Comparison::GreaterOrEqual => ordering != Less,
        Comparison::Less => ordering == Less,
        Comparison::LessOrEqual => ordering != Greater,
    }
}

fn dialogue_error(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> DialogueGraph {
        DialogueGraph {
            id: "town:guard".into(),
            start_node_id: "greeting".into(),
            nodes: BTreeMap::from([
                (
                    "greeting".into(),
                    DialogueNode {
                        id: "greeting".into(),
                        speaker_id: Some("guard".into()),
                        text_key: "guard.hello".into(),
                        options: vec![DialogueOption {
                            id: "pay".into(),
                            text_key: "guard.pay".into(),
                            target_node_id: Some("thanks".into()),
                            conditions: vec![DialogueCondition::Fact {
                                key: "has_coin".into(),
                                expected: true,
                            }],
                            consequences: vec![DialogueConsequence::SetFlag {
                                key: "paid".into(),
                                value: true,
                            }],
                        }],
                    },
                ),
                (
                    "thanks".into(),
                    DialogueNode {
                        id: "thanks".into(),
                        speaker_id: None,
                        text_key: "guard.thanks".into(),
                        options: vec![],
                    },
                ),
            ]),
        }
    }

    #[test]
    fn session_filters_options_and_returns_consequences() {
        let graph = graph();
        let mut session = graph.start_session("session-1").unwrap();
        assert!(
            graph
                .available_options(&session, &DialogueContext::default())
                .unwrap()
                .is_empty()
        );
        let context = DialogueContext {
            facts: BTreeMap::from([("has_coin".into(), true)]),
            ..Default::default()
        };
        assert_eq!(
            graph.available_options(&session, &context).unwrap().len(),
            1
        );
        let result = graph.choose(&mut session, "pay", &context).unwrap();
        assert_eq!(result.node.id, "thanks");
        assert_eq!(result.consequences.len(), 1);
        assert_eq!(session.history.len(), 2);
    }

    #[test]
    fn validates_targets_and_rejects_unavailable_choice() {
        let mut graph = graph();
        let mut session = graph.start_session("s").unwrap();
        assert_eq!(
            graph
                .choose(&mut session, "pay", &DialogueContext::default())
                .unwrap_err()
                .code(),
            "DIALOGUE_OPTION_UNAVAILABLE"
        );
        graph.nodes.get_mut("greeting").unwrap().options[0].target_node_id = Some("missing".into());
        assert_eq!(
            graph.validate().unwrap_err().code(),
            "DIALOGUE_TARGET_MISSING"
        );
    }

    #[test]
    fn evaluates_numeric_conditions() {
        let condition = DialogueCondition::Variable {
            key: "level".into(),
            comparison: Comparison::GreaterOrEqual,
            value: 5.into(),
        };
        let context = DialogueContext {
            variables: BTreeMap::from([("level".into(), 6.into())]),
            ..Default::default()
        };
        assert!(condition.evaluate(&context));
    }

    #[test]
    fn numeric_conditions_preserve_large_integer_precision() {
        let condition = DialogueCondition::Variable {
            key: "coins".into(),
            comparison: Comparison::Greater,
            value: serde_json::json!(9_007_199_254_740_992_u64),
        };
        let context = DialogueContext {
            variables: BTreeMap::from([(
                "coins".into(),
                serde_json::json!(9_007_199_254_740_993_u64),
            )]),
            ..Default::default()
        };
        assert!(condition.evaluate(&context));
    }

    #[test]
    fn skill_checks_are_seeded_and_available_as_dialogue_conditions() {
        let mut first_rng = DeterministicRng::seeded(77);
        let mut second_rng = DeterministicRng::seeded(77);
        let first = resolve_skill_check("game:persuasion", 3, 12, &mut first_rng).unwrap();
        let second = resolve_skill_check("game:persuasion", 3, 12, &mut second_rng).unwrap();
        assert_eq!(first, second);
        assert!((1..=20).contains(&first.roll));
        assert_eq!(first.total, i64::from(first.roll) + 3);

        let condition = DialogueCondition::SkillCheck {
            check_id: "persuade_guard".into(),
            expected_success: first.success,
        };
        let context = DialogueContext {
            skill_checks: BTreeMap::from([("persuade_guard".into(), first)]),
            ..Default::default()
        };
        assert!(condition.evaluate(&context));
    }

    #[test]
    fn dialogue_context_can_snapshot_entity_faction_reputation() {
        let mut factions = FactionState::default();
        factions
            .register(crate::factions::FactionDefinition {
                id: "guild".into(),
                name_key: "guild.name".into(),
                reputation_min: -100,
                reputation_max: 100,
                thresholds: Vec::new(),
            })
            .unwrap();
        factions.set_reputation("hero", "guild", 45).unwrap();
        let context = DialogueContext::default().with_faction_state(&factions, "hero");
        assert_eq!(context.reputations.get("guild"), Some(&45));
    }

    #[test]
    fn rejects_unreachable_nodes_and_tampered_session_history() {
        let mut graph = graph();
        graph.nodes.insert(
            "orphan".into(),
            DialogueNode {
                id: "orphan".into(),
                speaker_id: None,
                text_key: "guard.orphan".into(),
                options: Vec::new(),
            },
        );
        assert_eq!(
            graph.validate().unwrap_err().code(),
            "DIALOGUE_NODE_UNREACHABLE"
        );
        graph.nodes.remove("orphan");

        let mut session = graph.start_session("session-1").unwrap();
        session.history.push(DialogueHistoryEntry {
            node_id: "missing".into(),
            option_id: Some("pay".into()),
        });
        assert_eq!(
            graph
                .available_options(&session, &DialogueContext::default())
                .unwrap_err()
                .code(),
            "DIALOGUE_SESSION_HISTORY_INVALID"
        );
    }
}
