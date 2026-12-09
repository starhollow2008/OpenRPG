use std::{collections::BTreeMap, env, error::Error, fs, path::Path};

use openrpg_core::{
    AbilityDefinition, BootstrapConfig, CombatSession, Combatant, ConfigFormat, ContentFormat,
    ContentPack, DialogueGraph, EffectState, EntityId, Health, ModManifest, QuestDefinition,
    QuestLog, ResourcePool, SaveEnvelope, StateInspector, StatusEffectDefinition,
    ValidationOptions,
    combat::CombatStatus,
    rules::{FormulaRegistry, RuleValue},
    status::StatusCollection,
    tooling::LootTable as SimulationLootTable,
    validate_pack,
};
use serde::Deserialize;
use serde_json::{Value, json};

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let Some(command) = args.next() else {
        print_usage();
        return Ok(());
    };

    match command.as_str() {
        "validate" => {
            let path = required_arg(args.next(), "content file")?;
            let input = fs::read_to_string(&path)?;
            let format = content_format(&path)?;
            let pack = ContentPack::from_str(&input, format)?;
            let report = validate_pack(&pack, &[], &ValidationOptions::default())?;
            println!("valid: {} content entries", report.checked_entries);
            for warning in report.warnings {
                println!("warning: {warning}");
            }
        }
        "config-check" => {
            let path = required_arg(args.next(), "config file")?;
            let input = fs::read_to_string(&path)?;
            let config = BootstrapConfig::from_str(&input, config_format(&path)?)?;
            config.validate()?;
            println!(
                "valid bootstrap config: {} ms tick rate",
                config.engine.tick_rate_ms
            );
        }
        "inspect-save" => {
            let path = required_arg(args.next(), "save file")?;
            let input = fs::read_to_string(path)?;
            let envelope = SaveEnvelope::from_json(&input)?;
            let snapshot_json = serde_json::to_string(envelope.snapshot_value())?;
            let inspector = StateInspector::from_json(&snapshot_json)?;
            let summary = inspector.summary();
            println!("save schema: {}", envelope.schema_version());
            println!("tick: {}", summary.tick);
            println!("entities: {}", summary.entity_count);
            println!("content entries: {}", summary.content_count);
            println!("world values: {}", summary.world_value_count);
            if let Some(pointer) = args.next() {
                match inspector.get(&pointer) {
                    Some(value) => println!("{}", serde_json::to_string_pretty(value)?),
                    None => {
                        return Err(cli_error(format!(
                            "JSON pointer {pointer:?} does not exist"
                        )));
                    }
                }
            }
        }
        "simulate-loot" => {
            let path = required_arg(args.next(), "loot table JSON file")?;
            let rolls = required_arg(args.next(), "roll count")?.parse::<u64>()?;
            let seed = required_arg(args.next(), "seed")?.parse::<u64>()?;
            let table: SimulationLootTable = serde_json::from_str(&fs::read_to_string(path)?)?;
            let result = table.simulate(rolls, seed).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error.message)
            })?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        "mod-check" => {
            let path = required_arg(args.next(), "mod manifest TOML file")?;
            let engine_version = required_arg(args.next(), "engine version")?;
            let manifest = ModManifest::from_toml(&fs::read_to_string(path)?)?;
            manifest.validate(&engine_version)?;
            println!(
                "valid mod manifest: {} {}",
                manifest.metadata.id, manifest.metadata.version
            );
        }
        "rule-trace" => {
            let expression = required_arg(args.next(), "rule expression")?;
            let context_value = if let Some(path) = args.next() {
                serde_json::from_str::<Value>(&fs::read_to_string(path)?)?
            } else {
                json!({})
            };
            let context_object = context_value
                .as_object()
                .ok_or_else(|| cli_error("rule context must be a JSON object"))?;
            let context = context_object
                .iter()
                .map(|(key, value)| Ok((key.clone(), RuleValue::from_json(value)?)))
                .collect::<Result<BTreeMap<_, _>, openrpg_core::EngineError>>()?;
            let evaluation = FormulaRegistry::new().evaluate(&expression, &context)?;
            let trace = evaluation
                .trace()
                .iter()
                .map(|entry| {
                    json!({
                        "expression": entry.expression(),
                        "result": rule_value_json(entry.result()),
                    })
                })
                .collect::<Vec<_>>();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "value": rule_value_json(evaluation.value()),
                    "trace": trace,
                }))?
            );
        }
        "simulate-combat" => {
            let path = required_arg(args.next(), "combat fixture JSON file")?;
            let input: CombatSimulationInput = serde_json::from_str(&fs::read_to_string(path)?)?;
            let mut participants = Vec::with_capacity(input.participants.len());
            for input_participant in input.participants {
                let mut resources = ResourcePool::new();
                for (id, resource) in input_participant.resources {
                    if !resource.maximum.is_finite()
                        || resource.maximum < 0.0
                        || !resource.current.is_finite()
                        || resource.current < 0.0
                        || resource.current > resource.maximum
                    {
                        return Err(cli_error(format!("resource {id} has invalid values")));
                    }
                    resources.define(id, resource.maximum, resource.current);
                }
                let health = input_participant
                    .health
                    .map(|health| Health::new(health.maximum, health.current))
                    .transpose()?;
                let state = EffectState {
                    health,
                    resources,
                    statuses: input_participant.statuses,
                };
                let mut participant = Combatant::new(
                    input_participant.id,
                    input_participant.team,
                    input_participant.initiative,
                    state,
                );
                participant.player_controlled = input_participant.player_controlled;
                participants.push(participant);
            }
            let mut abilities = BTreeMap::new();
            for ability in input.abilities {
                ability.validate()?;
                if abilities.insert(ability.id.clone(), ability).is_some() {
                    return Err(cli_error("combat fixture contains duplicate ability ids"));
                }
            }
            let mut session = CombatSession::start(participants)?;
            let mut status_ids = std::collections::BTreeSet::new();
            for status in input.status_definitions {
                if !status_ids.insert(status.id.clone()) {
                    return Err(cli_error("combat fixture contains duplicate status ids"));
                }
                session.register_status(status)?;
            }
            let mut traces = Vec::new();
            for (index, action) in input.actions.iter().enumerate() {
                if session.status() != CombatStatus::Active {
                    return Err(cli_error(format!(
                        "combat ended before action {}",
                        index + 1
                    )));
                }
                if session.current_actor() != Some(&action.actor) {
                    return Err(cli_error(format!(
                        "action {} belongs to {}, but the current actor is {:?}; actions must follow initiative order",
                        index + 1,
                        action.actor,
                        session.current_actor()
                    )));
                }
                let ability = abilities
                    .get(&action.ability_id)
                    .ok_or_else(|| cli_error(format!("unknown ability {}", action.ability_id)))?;
                let result = session.perform_action(&action.actor, ability, &action.targets)?;
                traces.push(json!({
                    "actor": action.actor,
                    "ability": action.ability_id,
                    "trace": result.trace,
                }));
                if session.status() == CombatStatus::Active {
                    session.advance_turn()?;
                }
            }
            let participants = session
                .participants()
                .values()
                .map(|participant| {
                    Ok(json!({
                        "id": participant.id,
                        "team": participant.team,
                        "player_controlled": participant.player_controlled,
                        "defeated": participant.is_defeated(),
                        "state": serde_json::to_value(&participant.state)?,
                    }))
                })
                .collect::<Result<Vec<_>, serde_json::Error>>()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "status": session.status(),
                    "winning_team": session.winning_team(),
                    "turn": session.turn(),
                    "current_actor": session.current_actor(),
                    "participants": participants,
                    "events": session.events(),
                    "traces": traces,
                }))?
            );
        }
        "quest-check" => {
            let path = required_arg(args.next(), "quest definitions JSON file")?;
            let definitions: Vec<QuestDefinition> =
                serde_json::from_str(&fs::read_to_string(path)?)?;
            let count = definitions.len();
            let mut log = QuestLog::new();
            for definition in definitions {
                log.register(definition)?;
            }
            log.validate_graph()?;
            println!("valid quest graph: {count} quests");
        }
        "dialogue-check" => {
            let path = required_arg(args.next(), "dialogue graph JSON file")?;
            let graph: DialogueGraph = serde_json::from_str(&fs::read_to_string(path)?)?;
            graph.validate()?;
            let option_count = graph
                .nodes
                .values()
                .map(|node| node.options.len())
                .sum::<usize>();
            println!(
                "valid dialogue graph: {} nodes, {option_count} options",
                graph.nodes.len()
            );
        }
        "save-migration-check" => {
            let save_path = required_arg(args.next(), "save JSON file")?;
            let manifest_path = required_arg(args.next(), "migration manifest JSON file")?;
            let envelope = SaveEnvelope::from_json(&fs::read_to_string(save_path)?)?;
            let manifest: MigrationManifest =
                serde_json::from_str(&fs::read_to_string(manifest_path)?)?;
            let path = manifest.validate(envelope.schema_version())?;
            println!(
                "valid save migration path: {}",
                path.iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(" -> ")
            );
            println!(
                "migration metadata checked; application migration callbacks perform the data transforms"
            );
        }
        "help" | "--help" | "-h" => print_usage(),
        other => {
            return Err(cli_error(format!(
                "unknown command {other:?}; run `openrpg help`"
            )));
        }
    }

    Ok(())
}

fn required_arg(value: Option<String>, description: &str) -> Result<String, Box<dyn Error>> {
    value.ok_or_else(|| cli_error(format!("missing {description}")))
}

#[derive(Deserialize)]
struct CombatSimulationInput {
    participants: Vec<CombatantInput>,
    abilities: Vec<AbilityDefinition>,
    #[serde(default)]
    status_definitions: Vec<StatusEffectDefinition>,
    #[serde(default)]
    actions: Vec<CombatActionInput>,
}

#[derive(Deserialize)]
struct CombatantInput {
    id: EntityId,
    team: String,
    initiative: i64,
    #[serde(default)]
    player_controlled: bool,
    health: Option<HealthInput>,
    #[serde(default)]
    resources: BTreeMap<String, ResourceInput>,
    #[serde(default)]
    statuses: StatusCollection,
}

#[derive(Deserialize)]
struct HealthInput {
    maximum: f64,
    current: f64,
}

#[derive(Deserialize)]
struct ResourceInput {
    maximum: f64,
    current: f64,
}

#[derive(Deserialize)]
struct CombatActionInput {
    actor: EntityId,
    ability_id: String,
    #[serde(default)]
    targets: Vec<EntityId>,
}

#[derive(Deserialize)]
struct MigrationManifest {
    target_version: u32,
    migrations: Vec<MigrationStep>,
}

#[derive(Deserialize)]
struct MigrationStep {
    from_version: u32,
    to_version: u32,
    id: String,
}

impl MigrationManifest {
    fn validate(&self, source_version: u32) -> Result<Vec<u32>, Box<dyn Error>> {
        if source_version == 0 || self.target_version < source_version {
            return Err(cli_error(
                "migration target must be at least the save schema version",
            ));
        }
        let mut steps = BTreeMap::new();
        for migration in &self.migrations {
            if migration.id.trim().is_empty()
                || migration.from_version == 0
                || migration.to_version != migration.from_version.saturating_add(1)
                || steps.insert(migration.from_version, migration).is_some()
            {
                return Err(cli_error(format!(
                    "invalid or duplicate migration step {} -> {}",
                    migration.from_version, migration.to_version
                )));
            }
        }
        let mut path = vec![source_version];
        let mut version = source_version;
        while version < self.target_version {
            let migration = steps
                .get(&version)
                .ok_or_else(|| cli_error(format!("missing migration from schema {version}")))?;
            version = migration.to_version;
            path.push(version);
        }
        Ok(path)
    }
}

fn rule_value_json(value: &RuleValue) -> Value {
    match value {
        RuleValue::Number(value) => json!(value),
        RuleValue::Bool(value) => json!(value),
        RuleValue::String(value) => json!(value),
        RuleValue::Null => Value::Null,
    }
}

fn content_format(path: &str) -> Result<ContentFormat, Box<dyn Error>> {
    match extension(path).as_str() {
        "json" => Ok(ContentFormat::Json),
        "toml" => Ok(ContentFormat::Toml),
        "yaml" | "yml" => Ok(ContentFormat::Yaml),
        other => Err(cli_error(format!(
            "unsupported content format .{other}; use JSON, TOML or YAML"
        ))),
    }
}

fn config_format(path: &str) -> Result<ConfigFormat, Box<dyn Error>> {
    match extension(path).as_str() {
        "json" => Ok(ConfigFormat::Json),
        "toml" => Ok(ConfigFormat::Toml),
        "yaml" | "yml" => Ok(ConfigFormat::Yaml),
        other => Err(cli_error(format!(
            "unsupported config format .{other}; use JSON, TOML or YAML"
        ))),
    }
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn cli_error(message: impl Into<String>) -> Box<dyn Error> {
    Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message.into(),
    ))
}

fn print_usage() {
    println!(
        "OpenRPG developer tools\n\nCommands:\n  openrpg validate <content.json|toml|yaml>\n  openrpg config-check <config.json|toml|yaml>\n  openrpg inspect-save <save.json> [json-pointer]\n  openrpg simulate-loot <table.json> <rolls> <seed>\n  openrpg simulate-combat <fixture.json>\n  openrpg rule-trace <expression> [context.json]\n  openrpg quest-check <quests.json>\n  openrpg dialogue-check <graph.json>\n  openrpg save-migration-check <save.json> <manifest.json>\n  openrpg mod-check <manifest.toml> <engine-version>"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_manifest_requires_a_contiguous_one_step_path() {
        let manifest = MigrationManifest {
            target_version: 3,
            migrations: vec![
                MigrationStep {
                    from_version: 1,
                    to_version: 2,
                    id: "v1_to_v2".into(),
                },
                MigrationStep {
                    from_version: 2,
                    to_version: 3,
                    id: "v2_to_v3".into(),
                },
            ],
        };
        assert_eq!(manifest.validate(1).unwrap(), [1, 2, 3]);
        assert_eq!(manifest.validate(2).unwrap(), [2, 3]);
    }

    #[test]
    fn migration_manifest_rejects_gaps_and_duplicate_sources() {
        let gap = MigrationManifest {
            target_version: 3,
            migrations: vec![MigrationStep {
                from_version: 2,
                to_version: 3,
                id: "v2_to_v3".into(),
            }],
        };
        assert!(gap.validate(1).is_err());

        let duplicate = MigrationManifest {
            target_version: 2,
            migrations: vec![
                MigrationStep {
                    from_version: 1,
                    to_version: 2,
                    id: "first".into(),
                },
                MigrationStep {
                    from_version: 1,
                    to_version: 2,
                    id: "second".into(),
                },
            ],
        };
        assert!(duplicate.validate(1).is_err());
    }
}
