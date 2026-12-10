use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    command::{CommandContext, CommandOutcome},
    dialogue::{
        DialogueConsequence, DialogueContext, DialogueGraph, DialogueSession,
        DialogueSkillCheckResult,
    },
    engine::{EngineError, ModuleRegistrar},
    entity::EntityId,
    module::ModuleDescriptor,
    query::QueryContext,
    quest::QuestStatus,
    world::{WorldScope, WorldValue},
};

const DIALOGUE_COMPONENT: &str = "core:dialogue_state";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct DialogueEntityState {
    session: Option<DialogueSession>,
    #[serde(default)]
    skill_checks: BTreeMap<String, DialogueSkillCheckResult>,
}

pub struct DialogueModule;

impl DialogueModule {
    pub fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-dialogue", "0.1.0").on_register(register_dialogue_module)
    }
}

pub fn register_dialogue_module(registrar: &mut ModuleRegistrar<'_>) -> Result<(), EngineError> {
    registrar
        .content_types_mut()
        .register("dialogue", |entry| {
            let graph: DialogueGraph =
                serde_json::from_value(entry.data().clone()).map_err(|error| {
                    EngineError::validation("DIALOGUE_GRAPH_INVALID", error.to_string())
                })?;
            if graph.id != entry.id() {
                return Err(EngineError::validation(
                    "DIALOGUE_GRAPH_ID_MISMATCH",
                    format!(
                        "dialogue content ID {} does not match graph ID {}",
                        entry.id(),
                        graph.id
                    ),
                ));
            }
            graph.validate()
        })?;

    registrar
        .commands_mut()
        .register("dialogue:start", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let graph_id = required_string(command.payload(), "graph_id")?;
            let session_id = required_string(command.payload(), "session_id")?;
            let graph = dialogue_graph(context, graph_id)?;
            let session = graph.start_session(session_id)?;
            let state = DialogueEntityState {
                session: Some(session),
                skill_checks: BTreeMap::new(),
            };
            store_dialogue_state(context, &entity_id, state)?;
            context.emit(
                "dialogue.started",
                json!({"entity_id":entity_id,"graph_id":graph_id,"session_id":session_id}),
            )?;
            Ok(CommandOutcome)
        })?;

    registrar
        .commands_mut()
        .register("dialogue:skill_check", |context, command| {
            let entity_id = required_entity_id(command.payload(), "entity_id")?;
            let check_id = required_string(command.payload(), "check_id")?;
            let skill_id = required_string(command.payload(), "skill_id")?;
            let modifier = required_i32(command.payload(), "modifier")?;
            let difficulty = required_i32(command.payload(), "difficulty")?;
            let mut state = load_dialogue_state(context, &entity_id)?;
            if state
                .session
                .as_ref()
                .is_none_or(|session| session.finished)
            {
                return Err(EngineError::validation(
                    "DIALOGUE_SESSION_MISSING",
                    "a dialogue session must be active before making a dialogue skill check",
                ));
            }
            let roll = context.next_random_range_u32(1..=20)?;
            let total = i64::from(roll) + i64::from(modifier);
            let result = DialogueSkillCheckResult {
                skill_id: skill_id.to_owned(),
                modifier,
                difficulty,
                roll,
                total,
                success: total >= i64::from(difficulty),
            };
            state
                .skill_checks
                .insert(check_id.to_owned(), result.clone());
            store_dialogue_state(context, &entity_id, state)?;
            context.trace.push(format!(
                "dialogue:skill_check:{check_id}:roll={roll}:total={total}:success={}",
                result.success
            ));
            context.emit(
                "dialogue.skill_check",
                json!({"entity_id":entity_id,"check_id":check_id,"result":result}),
            )?;
            Ok(CommandOutcome)
        })?;

    registrar.commands_mut().register("dialogue:choose", |context, command| {
        let entity_id = required_entity_id(command.payload(), "entity_id")?;
        let option_id = required_string(command.payload(), "option_id")?;
        let mut state = load_dialogue_state(context, &entity_id)?;
        let session = state.session.as_mut().ok_or_else(|| EngineError::validation("DIALOGUE_SESSION_MISSING", "no dialogue session is active for this entity"))?;
        let graph = dialogue_graph(context, &session.graph_id)?;
        let mut dialogue_context = parse_dialogue_context(command.payload().get("context"))?;
        augment_dialogue_context(&mut dialogue_context, context, &entity_id, session, &state.skill_checks);
        let result = graph.choose(session, option_id, &dialogue_context)?;
        for consequence in &result.consequences {
            apply_consequence(context, &entity_id, consequence)?;
        }
        let current_node_id = state.session.as_ref().map(|session| session.current_node_id.clone()).unwrap_or_default();
        store_dialogue_state(context, &entity_id, state)?;
        context.emit("dialogue.choice_selected", json!({"entity_id":entity_id,"option_id":option_id,"node_id":current_node_id,"finished":result.finished,"consequences":result.consequences}))?;
        if result.finished {
            context.emit("dialogue.finished", json!({"entity_id":entity_id}))?;
        } else {
            context.emit("dialogue.node_changed", json!({"entity_id":entity_id,"node_id":current_node_id,"text_key":result.node.text_key}))?;
        }
        Ok(CommandOutcome)
    })?;

    registrar
        .queries_mut()
        .register("dialogue:state", |context, input| {
            let entity_id = required_entity_id(input, "entity_id")?;
            let state = load_dialogue_state_query(context, &entity_id)?;
            serde_json::to_value(state).map_err(|error| {
                EngineError::internal("DIALOGUE_STATE_SERIALIZE_FAILED", error.to_string())
            })
        })?;
    registrar
        .queries_mut()
        .register("dialogue:options", |context, input| {
            let entity_id = required_entity_id(input, "entity_id")?;
            let state = load_dialogue_state_query(context, &entity_id)?;
            let session = state.session.as_ref().ok_or_else(|| {
                EngineError::validation(
                    "DIALOGUE_SESSION_MISSING",
                    "no dialogue session is active for this entity",
                )
            })?;
            let graph = dialogue_graph_query(context, &session.graph_id)?;
            let mut dialogue_context = parse_dialogue_context(input.get("context"))?;
            augment_dialogue_context_query(
                &mut dialogue_context,
                context,
                &entity_id,
                session,
                &state.skill_checks,
            );
            let options = graph.available_options(session, &dialogue_context)?;
            serde_json::to_value(options).map_err(|error| {
                EngineError::internal("DIALOGUE_OPTIONS_SERIALIZE_FAILED", error.to_string())
            })
        })?;
    Ok(())
}

fn apply_consequence(
    context: &mut CommandContext<'_>,
    entity_id: &EntityId,
    consequence: &DialogueConsequence,
) -> Result<(), EngineError> {
    match consequence {
        DialogueConsequence::SetFlag { key, value } => {
            context.set_scoped_world_value(
                WorldScope::Global,
                format!("dialogue.flag.{key}"),
                WorldValue::Flag(*value),
            )?;
        }
        DialogueConsequence::SetVariable { key, value } => {
            context.set_scoped_world_value(
                WorldScope::Global,
                format!("dialogue.variable.{key}"),
                WorldValue::Json(value.clone()),
            )?;
        }
        DialogueConsequence::AdjustReputation { faction_id, amount } => {
            context.adjust_faction_reputation(entity_id.as_str(), faction_id, *amount)?;
        }
        DialogueConsequence::SetQuestState { quest_id, state } => {
            let current = context
                .quest_log()
                .state(quest_id)
                .map(|state| state.status())
                .ok_or_else(|| {
                    EngineError::validation(
                        "QUEST_UNKNOWN",
                        format!("quest {quest_id} is not registered"),
                    )
                })?;
            match state.as_str() {
                "active" if current == QuestStatus::Available => context.accept_quest(quest_id)?,
                "failed" if current == QuestStatus::Active => context.fail_quest(quest_id)?,
                "available" if current == QuestStatus::Available => {}
                "completed" if current == QuestStatus::Completed => {}
                "active" | "failed" | "available" | "completed" => {
                    return Err(EngineError::validation(
                        "DIALOGUE_QUEST_TRANSITION_INVALID",
                        format!("quest {quest_id} cannot transition from {current:?} to {state}"),
                    ));
                }
                _ => {
                    return Err(EngineError::validation(
                        "DIALOGUE_QUEST_STATE_INVALID",
                        format!("unsupported dialogue quest state {state}"),
                    ));
                }
            }
        }
        DialogueConsequence::EmitEvent {
            event_type,
            payload,
        } => context.emit(event_type, payload.clone())?,
        DialogueConsequence::Custom { kind, data } => context.emit(
            "dialogue.custom_consequence",
            json!({"entity_id":entity_id,"kind":kind,"data":data}),
        )?,
    }
    Ok(())
}

fn augment_dialogue_context(
    dialogue_context: &mut DialogueContext,
    context: &CommandContext<'_>,
    entity_id: &EntityId,
    session: &DialogueSession,
    skill_checks: &BTreeMap<String, DialogueSkillCheckResult>,
) {
    *dialogue_context = dialogue_context
        .clone()
        .with_faction_state(context.factions(), entity_id.as_str());
    for (quest_id, state) in context.quest_log().states() {
        dialogue_context.quest_states.insert(
            quest_id.to_owned(),
            format!("{:?}", state.status()).to_lowercase(),
        );
    }
    add_history_and_checks(dialogue_context, session, skill_checks);
}

fn augment_dialogue_context_query(
    dialogue_context: &mut DialogueContext,
    context: &QueryContext<'_>,
    entity_id: &EntityId,
    session: &DialogueSession,
    skill_checks: &BTreeMap<String, DialogueSkillCheckResult>,
) {
    *dialogue_context = dialogue_context
        .clone()
        .with_faction_state(context.factions(), entity_id.as_str());
    for (quest_id, state) in context.quest_log().states() {
        dialogue_context.quest_states.insert(
            quest_id.to_owned(),
            format!("{:?}", state.status()).to_lowercase(),
        );
    }
    add_history_and_checks(dialogue_context, session, skill_checks);
}

fn add_history_and_checks(
    context: &mut DialogueContext,
    session: &DialogueSession,
    skill_checks: &BTreeMap<String, DialogueSkillCheckResult>,
) {
    context
        .history
        .extend(session.history.iter().map(|entry| entry.node_id.clone()));
    context.history.extend(
        session
            .history
            .iter()
            .filter_map(|entry| entry.option_id.clone()),
    );
    context.skill_checks.extend(skill_checks.clone());
}

fn parse_dialogue_context(value: Option<&Value>) -> Result<DialogueContext, EngineError> {
    value
        .cloned()
        .filter(|value| !value.is_null())
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| EngineError::validation("DIALOGUE_CONTEXT_INVALID", error.to_string()))
        .map(|context| context.unwrap_or_default())
}

fn load_dialogue_state(
    context: &CommandContext<'_>,
    entity_id: &EntityId,
) -> Result<DialogueEntityState, EngineError> {
    context
        .entity_component(entity_id, DIALOGUE_COMPONENT)
        .map(parse_dialogue_state)
        .transpose()
        .map(|state| state.unwrap_or_default())
}

fn load_dialogue_state_query(
    context: &QueryContext<'_>,
    entity_id: &EntityId,
) -> Result<DialogueEntityState, EngineError> {
    context
        .entity_component(entity_id, DIALOGUE_COMPONENT)
        .map(parse_dialogue_state)
        .transpose()
        .map(|state| state.unwrap_or_default())
}

fn parse_dialogue_state(value: &Value) -> Result<DialogueEntityState, EngineError> {
    let session_id = value
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let session = if session_id.is_empty() {
        None
    } else {
        let graph_id = value
            .get("graph_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                EngineError::validation(
                    "DIALOGUE_STATE_INVALID",
                    "dialogue state is missing graph_id",
                )
            })?;
        let current_node_id = value
            .get("node_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                EngineError::validation(
                    "DIALOGUE_STATE_INVALID",
                    "dialogue state is missing node_id",
                )
            })?;
        let history =
            serde_json::from_value(value.get("history").cloned().unwrap_or_else(|| json!([])))
                .map_err(|error| {
                    EngineError::validation("DIALOGUE_STATE_INVALID", error.to_string())
                })?;
        let finished = value
            .get("finished")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Some(DialogueSession {
            id: session_id.to_owned(),
            graph_id: graph_id.to_owned(),
            current_node_id: current_node_id.to_owned(),
            history,
            finished,
        })
    };
    let skill_checks = serde_json::from_value(
        value
            .get("skill_checks")
            .cloned()
            .unwrap_or_else(|| json!({})),
    )
    .map_err(|error| EngineError::validation("DIALOGUE_STATE_INVALID", error.to_string()))?;
    Ok(DialogueEntityState {
        session,
        skill_checks,
    })
}

fn store_dialogue_state(
    context: &mut CommandContext<'_>,
    entity_id: &EntityId,
    state: DialogueEntityState,
) -> Result<(), EngineError> {
    let value = if let Some(session) = state.session {
        json!({"session_id":session.id,"graph_id":session.graph_id,"node_id":session.current_node_id,"history":session.history,"finished":session.finished,"skill_checks":state.skill_checks})
    } else {
        json!({"session_id":"","graph_id":"","node_id":"","history":[],"finished":true,"skill_checks":state.skill_checks})
    };
    context
        .entities_mut()
        .set_component(entity_id, DIALOGUE_COMPONENT, value)?;
    context.emit(
        "entity.component_changed",
        json!({"entity_id":entity_id,"component_id":DIALOGUE_COMPONENT}),
    )?;
    Ok(())
}

fn dialogue_graph(context: &CommandContext<'_>, id: &str) -> Result<DialogueGraph, EngineError> {
    let entry = context
        .content_entry(id)
        .filter(|entry| entry.kind() == "dialogue")
        .ok_or_else(|| {
            EngineError::validation(
                "DIALOGUE_GRAPH_UNKNOWN",
                format!("dialogue graph {id} does not exist"),
            )
        })?;
    serde_json::from_value(entry.data().clone())
        .map_err(|error| EngineError::validation("DIALOGUE_GRAPH_INVALID", error.to_string()))
}

fn dialogue_graph_query(
    context: &QueryContext<'_>,
    id: &str,
) -> Result<DialogueGraph, EngineError> {
    let entry = context
        .content_entry(id)
        .filter(|entry| entry.kind() == "dialogue")
        .ok_or_else(|| {
            EngineError::validation(
                "DIALOGUE_GRAPH_UNKNOWN",
                format!("dialogue graph {id} does not exist"),
            )
        })?;
    serde_json::from_value(entry.data().clone())
        .map_err(|error| EngineError::validation("DIALOGUE_GRAPH_INVALID", error.to_string()))
}

fn required_entity_id(value: &Value, key: &str) -> Result<EntityId, EngineError> {
    EntityId::try_new(required_string(value, key)?.to_owned())
}

fn required_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, EngineError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::validation(
                "DIALOGUE_ARGUMENT_INVALID",
                format!("dialogue request requires non-empty {key}"),
            )
        })
}

fn required_i32(value: &Value, key: &str) -> Result<i32, EngineError> {
    value
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| {
            EngineError::validation(
                "DIALOGUE_ARGUMENT_INVALID",
                format!("dialogue request requires 32-bit integer {key}"),
            )
        })
}
