use std::{collections::BTreeMap, env, error::Error, fs, io::Read, path::Path};

use openrpg_core::{
    AbilityDefinition, AbilityModule, BootstrapConfig, CombatMode, CombatModeConfig, CombatModule,
    CombatSession, Combatant, CommandContext, CommandOutcome, ConfigFormat, ContentFormat,
    ContentPack, DialogueGraph, DialogueModule, EffectState, EffectsModule, EntityId,
    EquipmentModule, FactionModule, Health, InventoryModule, LootContext, ModManifest,
    QuestDefinition, QuestLog, QuestModule, ResourcePool, SaveEnvelope, StateInspector,
    StatsModule, StatusEffectDefinition, ValidationOptions,
    combat::CombatStatus,
    loot::LootTable as DomainLootTable,
    rules::{FormulaRegistry, RuleValue},
    status::StatusCollection,
    tooling::{
        EventLog, LootTable as SimulationLootTable, ReplayFrame, ScenarioFixture,
        build_balance_report, build_loot_balance_report, run_scenario,
    },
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
            let input = read_input(&path)?;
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
            let input = read_input(&path)?;
            let config = BootstrapConfig::from_str(&input, config_format(&path)?)?;
            config.validate()?;
            println!(
                "valid bootstrap config: {} ms tick rate",
                config.engine.tick_rate_ms
            );
        }
        "inspect-save" => {
            let path = required_arg(args.next(), "save file")?;
            let input = read_input(path)?;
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
            let table: SimulationLootTable = serde_json::from_str(&read_input(path)?)?;
            let result = table.simulate(rolls, seed).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error.message)
            })?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        "simulate-domain-loot" => {
            let path = required_arg(args.next(), "domain loot table JSON file")?;
            let generations = required_arg(args.next(), "generation count")?.parse::<u32>()?;
            let rolls = required_arg(args.next(), "rolls per generation")?.parse::<u32>()?;
            let seed = required_arg(args.next(), "seed")?.parse::<u64>()?;
            let table: DomainLootTable = serde_json::from_str(&read_input(path)?)?;
            let mut context = LootContext::new();
            if let Some(context_path) = args.next() {
                let context_json: Value = serde_json::from_str(&read_input(context_path)?)?;
                let tags = context_json
                    .get("tags")
                    .and_then(Value::as_array)
                    .ok_or_else(|| cli_error("loot context must contain a tags array"))?;
                for tag in tags {
                    let tag = tag
                        .as_str()
                        .ok_or_else(|| cli_error("loot context tags must be strings"))?;
                    context = context.with_tag(tag);
                }
            }
            let result = table.simulate(generations, rolls, &context, seed)?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        "event-log" => {
            let path = required_arg(args.next(), "event log JSON file")?;
            let event_type = args.next();
            let since_tick = args.next().map(|value| value.parse::<u64>()).transpose()?;
            let entity_id = args.next();
            let events: Vec<openrpg_core::OpenRpgEvent> = serde_json::from_str(&read_input(path)?)?;
            let mut log = EventLog::default();
            for event in events {
                log.append(event)
                    .map_err(|error| cli_error(error.message))?;
            }
            let filtered = log
                .matching(event_type.as_deref(), since_tick, entity_id.as_deref())
                .collect::<Vec<_>>();
            println!("{}", serde_json::to_string_pretty(&filtered)?);
        }
        "replay-compare" => {
            let first_path = required_arg(args.next(), "first replay frame JSON file")?;
            let second_path = required_arg(args.next(), "second replay frame JSON file")?;
            let first: ReplayFrame = serde_json::from_str(&read_input(first_path)?)?;
            let second: ReplayFrame = serde_json::from_str(&read_input(second_path)?)?;
            let comparison = first.compare(&second);
            println!("{}", serde_json::to_string_pretty(&comparison)?);
            if !comparison.snapshot_matches || !comparison.events_match || !comparison.patches_match
            {
                return Err(cli_error("replay frames differ"));
            }
        }
        "scenario" => {
            let path = required_arg(args.next(), "scenario fixture JSON file")?;
            let human = args.next().as_deref() == Some("--human");
            let fixture: ScenarioFixture = serde_json::from_str(&read_input(path)?)?;
            let result = run_scenario(&fixture, cli_engine)?;
            if human {
                println!(
                    "scenario {}: {} (seed {}, tick {})",
                    result.id,
                    if result.passed { "PASS" } else { "FAIL" },
                    result.seed,
                    result.run.frame.snapshot.tick()
                );
                if let Some(mismatch) = result
                    .comparison
                    .and_then(|comparison| comparison.first_mismatch)
                {
                    println!(
                        "first mismatch: {} {:?} {:?}",
                        mismatch.section, mismatch.index, mismatch.path
                    );
                }
            } else {
                println!("{}", serde_json::to_string_pretty(&result)?);
            }
            if !result.passed {
                return Err(cli_error("scenario expectations did not match"));
            }
        }
        "balance-report" => {
            let path = required_arg(args.next(), "scenario fixture JSON file")?;
            let seeds = required_arg(args.next(), "comma-separated seeds")?
                .split(',')
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()?;
            let human = args.next().as_deref() == Some("--human");
            let fixture: ScenarioFixture = serde_json::from_str(&read_input(path)?)?;
            let report = build_balance_report(&fixture, &seeds, cli_engine)?;
            if human {
                println!(
                    "balance report: {} runs, {} passed, {} failed; {} events, {} patches; {} total ticks",
                    report.runs,
                    report.passed,
                    report.failed,
                    report.event_counts.values().sum::<u64>(),
                    report.patch_counts.values().sum::<u64>(),
                    report.final_tick_total
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
        }
        "loot-balance-report" => {
            let path = required_arg(args.next(), "domain loot table JSON file")?;
            let generations = required_arg(args.next(), "generation count")?.parse::<u32>()?;
            let rolls = required_arg(args.next(), "rolls per generation")?.parse::<u32>()?;
            let seeds = required_arg(args.next(), "comma-separated seeds")?
                .split(',')
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()?;
            let context_path = args.next();
            let mut context = LootContext::new();
            if let Some(context_path) = context_path {
                let context_json: Value = serde_json::from_str(&read_input(context_path)?)?;
                let tags = context_json
                    .get("tags")
                    .and_then(Value::as_array)
                    .ok_or_else(|| cli_error("loot context must contain a tags array"))?;
                for tag in tags {
                    context = context.with_tag(
                        tag.as_str()
                            .ok_or_else(|| cli_error("loot context tags must be strings"))?,
                    );
                }
            }
            let table: DomainLootTable = serde_json::from_str(&read_input(path)?)?;
            let report = build_loot_balance_report(&table, generations, rolls, &context, &seeds)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "mod-check" => {
            let path = required_arg(args.next(), "mod manifest TOML file")?;
            let engine_version = required_arg(args.next(), "engine version")?;
            let manifest = ModManifest::from_toml(&read_input(path)?)?;
            manifest.validate(&engine_version)?;
            println!(
                "valid mod manifest: {} {}",
                manifest.metadata.id, manifest.metadata.version
            );
        }
        "rule-trace" => {
            let expression = required_arg(args.next(), "rule expression")?;
            let context_value = if let Some(path) = args.next() {
                serde_json::from_str::<Value>(&read_input(path)?)?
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
            let input: CombatSimulationInput = serde_json::from_str(&read_input(path)?)?;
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
            let config = input.config.unwrap_or_default();
            let mode = config.mode;
            let mut session = CombatSession::start_with_config(participants, config)?;
            let mut status_ids = std::collections::BTreeSet::new();
            for status in input.status_definitions {
                if !status_ids.insert(status.id.clone()) {
                    return Err(cli_error("combat fixture contains duplicate status ids"));
                }
                session.register_status(status)?;
            }
            let mut traces = Vec::new();
            if matches!(
                mode,
                CombatMode::TacticalGrid | CombatMode::TheaterOfTheMind
            ) {
                session.begin_action_batch()?;
                for action in &input.actions {
                    let ability = abilities.get(&action.ability_id).ok_or_else(|| {
                        cli_error(format!("unknown ability {}", action.ability_id))
                    })?;
                    session.queue_action(
                        action.actor.clone(),
                        ability.clone(),
                        action.targets.clone(),
                    )?;
                }
                for result in session.resolve_action_batch()? {
                    traces.extend(result.trace.into_iter().map(|entry| json!({"trace":entry})));
                }
            } else {
                for (index, action) in input.actions.iter().enumerate() {
                    if session.status() != CombatStatus::Active {
                        return Err(cli_error(format!(
                            "combat ended before action {}",
                            index + 1
                        )));
                    }
                    if mode == CombatMode::TurnBased
                        && session.current_actor() != Some(&action.actor)
                    {
                        return Err(cli_error(format!(
                            "action {} belongs to {}, but the current actor is {:?}; actions must follow initiative order",
                            index + 1,
                            action.actor,
                            session.current_actor()
                        )));
                    }
                    let ability = abilities.get(&action.ability_id).ok_or_else(|| {
                        cli_error(format!("unknown ability {}", action.ability_id))
                    })?;
                    if mode == CombatMode::ActiveTimeBattle {
                        let advance_ms = if action.advance_ms == 0 {
                            config.atb.ready_threshold
                        } else {
                            action.advance_ms
                        };
                        session.advance_time(advance_ms)?;
                    }
                    let result = session.perform_action_with_pause(
                        &action.actor,
                        ability,
                        &action.targets,
                        input.simulation_paused,
                    )?;
                    traces.push(json!({
                        "actor": action.actor,
                        "ability": action.ability_id,
                        "trace": result.trace,
                    }));
                    if mode == CombatMode::TurnBased && session.status() == CombatStatus::Active {
                        session.advance_turn()?;
                    }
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
            let definitions: Vec<QuestDefinition> = serde_json::from_str(&read_input(path)?)?;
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
            let graph: DialogueGraph = serde_json::from_str(&read_input(path)?)?;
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
            let envelope = SaveEnvelope::from_json(&read_input(save_path)?)?;
            let manifest: MigrationManifest = serde_json::from_str(&read_input(manifest_path)?)?;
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

fn cli_engine(seed: u64) -> openrpg_core::OpenRpgCore {
    let mut engine =
        openrpg_core::OpenRpgCore::new(openrpg_core::EngineConfig::default().with_seed(seed));
    engine
        .register_module(QuestModule::descriptor())
        .expect("CLI quest module registration");
    engine
        .register_module(FactionModule::descriptor())
        .expect("CLI faction module registration");
    engine
        .register_module(AbilityModule::descriptor())
        .expect("CLI ability module registration");
    engine
        .register_module(CombatModule::descriptor())
        .expect("CLI combat module registration");
    engine
        .register_module(StatsModule::descriptor())
        .expect("CLI stats module registration");
    engine
        .register_module(InventoryModule::descriptor())
        .expect("CLI inventory module registration");
    engine
        .register_module(EquipmentModule::descriptor())
        .expect("CLI equipment module registration");
    engine
        .register_module(EffectsModule::descriptor())
        .expect("CLI effects module registration");
    engine
        .register_module(DialogueModule::descriptor())
        .expect("CLI dialogue module registration");
    engine
        .commands_mut()
        .register("world.set", |context: &mut CommandContext<'_>, command| {
            let key = command
                .payload()
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    openrpg_core::EngineError::validation(
                        "SCENARIO_WORLD_KEY",
                        "world.set requires a string key",
                    )
                })?;
            let value = command.payload().get("value").cloned().ok_or_else(|| {
                openrpg_core::EngineError::validation(
                    "SCENARIO_WORLD_VALUE",
                    "world.set requires a value",
                )
            })?;
            context.set_world_value(key, value);
            context.emit("world.value_set", json!({"key": key}))?;
            Ok(CommandOutcome)
        })
        .expect("CLI world.set command registration");
    engine
        .commands_mut()
        .register(
            "world.remove",
            |context: &mut CommandContext<'_>, command| {
                let key = command
                    .payload()
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        openrpg_core::EngineError::validation(
                            "SCENARIO_WORLD_KEY",
                            "world.remove requires a string key",
                        )
                    })?;
                context.remove_world_value(key);
                context.emit("world.value_removed", json!({"key": key}))?;
                Ok(CommandOutcome)
            },
        )
        .expect("CLI world.remove command registration");
    engine
}

const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;

fn read_input(path: impl AsRef<Path>) -> Result<String, Box<dyn Error>> {
    let path = path.as_ref();
    let file = fs::File::open(path)?;
    let mut input = String::new();
    file.take(MAX_INPUT_BYTES + 1).read_to_string(&mut input)?;
    if input.len() as u64 > MAX_INPUT_BYTES {
        return Err(cli_error(format!(
            "input {} exceeds the 16 MiB limit",
            path.display()
        )));
    }
    Ok(input.strip_prefix('\u{feff}').unwrap_or(&input).to_owned())
}

#[derive(Deserialize)]
struct CombatSimulationInput {
    participants: Vec<CombatantInput>,
    abilities: Vec<AbilityDefinition>,
    #[serde(default)]
    config: Option<CombatModeConfig>,
    #[serde(default)]
    simulation_paused: bool,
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
    #[serde(default)]
    advance_ms: u64,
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
        "OpenRPG developer tools\n\nCommands:\n  openrpg validate <content.json|toml|yaml>\n  openrpg config-check <config.json|toml|yaml>\n  openrpg inspect-save <save.json> [json-pointer]\n  openrpg simulate-loot <weighted-table.json> <rolls> <seed>\n  openrpg simulate-domain-loot <table.json> <generations> <rolls> <seed> [context.json]\n  openrpg loot-balance-report <table.json> <generations> <rolls> <seed,seed,...> [context.json]\n  openrpg event-log <events.json> [event-type] [since-tick] [entity-id]\n  openrpg replay-compare <frame-a.json> <frame-b.json>\n  openrpg scenario <fixture.json> [--human]\n  openrpg balance-report <fixture.json> <seed,seed,...> [--human]\n  openrpg simulate-combat <fixture.json>\n  openrpg rule-trace <expression> [context.json]\n  openrpg quest-check <quests.json>\n  openrpg dialogue-check <graph.json>\n  openrpg save-migration-check <save.json> <manifest.json>\n  openrpg mod-check <manifest.toml> <engine-version>"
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
