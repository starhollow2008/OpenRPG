use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use openrpg_core::{
    AbilityDefinition, AbilityModule, AtbSettings, CombatFormat, CombatMode, CombatModeConfig,
    CombatModule, Combatant, Command, CommandOutcome, CommandResult, ContentEntry, ContentPack,
    DialogueCondition, DialogueConsequence, DialogueGraph, DialogueModule, DialogueNode,
    DialogueOption, Effect, EffectState, EffectsModule, EngineConfig, EngineError, EntityId,
    EquipmentDefinition, EquipmentModule, EquipmentSetBonus, FactionDefinition, FactionModule,
    Health, InterceptorDecision, InventoryModule, ItemTemplate, ModuleDescriptor, OpenRpgCore,
    PatchOp, PeriodicEffect, ProgressionModel, ProgressionModule, QuestDefinition, QuestModule,
    QuestObjective, QuestObjectiveType, QuestReward, QuestStatus, RelationshipState,
    ReputationThreshold, StatsModule, StatusEffectDefinition, StatusTickTiming, WorldScope,
    WorldValue,
};
use serde_json::{Value, json};

fn demo_module(id: &str) -> ModuleDescriptor {
    ModuleDescriptor::new(id, "0.1.0")
}

#[test]
fn boots_modules_when_dependencies_are_registered() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .register_module(demo_module("openrpg-inventory"))
        .unwrap();
    engine
        .register_module(
            ModuleDescriptor::new("openrpg-equipment", "0.1.0").requires("openrpg-inventory"),
        )
        .unwrap();

    engine.boot().expect("module dependencies should be valid");

    assert!(engine.is_booted());
    assert_eq!(
        engine.module_order(),
        vec!["openrpg-inventory", "openrpg-equipment"]
    );
}

#[test]
fn boot_fails_when_required_module_is_missing() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .register_module(
            ModuleDescriptor::new("openrpg-equipment", "0.1.0").requires("openrpg-inventory"),
        )
        .unwrap();

    let error = engine
        .boot()
        .expect_err("missing dependency should fail boot");

    assert_eq!(error.code(), "MODULE_DEPENDENCY_MISSING");
    assert!(error.message().contains("openrpg-inventory"));
}

#[test]
fn boot_rejects_duplicate_module_ids() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .register_module(demo_module("openrpg-inventory"))
        .unwrap();
    engine
        .register_module(demo_module("openrpg-inventory"))
        .unwrap();

    let error = engine.boot().expect_err("duplicate modules must fail boot");
    assert_eq!(error.code(), "MODULE_ID_DUPLICATE");
}

#[test]
fn module_callbacks_register_services_in_dependency_order_and_freeze_at_boot() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    let base = ModuleDescriptor::new("game:base", "1.2.0")
        .requires_engine_version("^0.1")
        .on_register(|registrar| {
            registrar
                .components_mut()
                .define(openrpg_core::ComponentSchema::new("game:marker"))?;
            registrar
                .commands_mut()
                .register("game:ping", |_ctx, _| Ok(CommandOutcome))?;
            registrar.commands_mut().register("game:calc", |ctx, _| {
                let result = ctx.resolve("game:damage", &json!({"base": 4}))?;
                ctx.set_world_value("resolved_damage", result);
                Ok(CommandOutcome)
            })?;
            registrar.commands_mut().register("game:kill", |ctx, _| {
                ctx.emit("combat.entity_killed", json!({"entity_type":"wolf"}))?;
                Ok(CommandOutcome)
            })?;
            registrar
                .commands_mut()
                .register("game:schedule_kill", |ctx, _| {
                    ctx.schedule_event_after(
                        1,
                        "combat.entity_killed",
                        json!({"entity_type":"wolf"}),
                    )?;
                    Ok(CommandOutcome)
                })?;
            registrar.tick_handlers_mut().register("game:tick", |ctx| {
                ctx.set_world_value("module_tick", json!(true));
                Ok(())
            })?;
            registrar
                .hooks_mut()
                .register("command.before", "game:before", 10, |_context| Ok(()))?;
            registrar.interceptors_mut().before_command_named(
                "game:ping",
                "game:guard",
                |_command| InterceptorDecision::Continue,
            )?;
            registrar
                .content_types_mut()
                .register("game:config", |entry| {
                    if entry.data().get("valid").and_then(Value::as_bool) == Some(true) {
                        Ok(())
                    } else {
                        Err(EngineError::validation(
                            "GAME_CONFIG_INVALID",
                            "game config must set valid=true",
                        ))
                    }
                })?;
            registrar.content_mut().insert(ContentEntry::new(
                "game:config",
                "game:settings",
                json!({"valid":true}),
            ))?;
            let quest = QuestDefinition::new("game:wolf_hunt")
                .objective(
                    QuestObjective::typed("kill_wolf", QuestObjectiveType::KillEntityType, 1)
                        .matching("entity_type", json!("wolf")),
                )
                .outcome_with_rewards(
                    "success",
                    vec![
                        QuestReward::Experience { amount: 25 },
                        QuestReward::Item {
                            item_id: "game:token".into(),
                            quantity: 2,
                        },
                        QuestReward::WorldFlag {
                            key: "game:wolf_hunt_done".into(),
                            value: true,
                        },
                        QuestReward::Reputation {
                            faction_id: "game:wardens".into(),
                            amount: 5,
                        },
                    ],
                );
            registrar.content_mut().insert(ContentEntry::new(
                "quest",
                "game:wolf_hunt",
                serde_json::to_value(quest).unwrap(),
            ))?;
            let timed_quest = QuestDefinition::new("game:timed_hunt").objective(
                QuestObjective::typed("kill_wolf", QuestObjectiveType::KillEntityType, 1)
                    .matching("entity_type", json!("wolf")),
            );
            registrar.content_mut().insert(ContentEntry::new(
                "quest",
                "game:timed_hunt",
                serde_json::to_value(timed_quest).unwrap(),
            ))?;
            let faction = FactionDefinition {
                id: "game:wardens".into(),
                name_key: "faction.wardens".into(),
                reputation_min: -100,
                reputation_max: 100,
                thresholds: vec![ReputationThreshold {
                    id: "friendly".into(),
                    minimum: 10,
                    relationship: RelationshipState::Friendly,
                }],
            };
            registrar.content_mut().insert(ContentEntry::new(
                "faction",
                "game:wardens",
                serde_json::to_value(faction).unwrap(),
            ))?;
            registrar
                .formulas_mut()
                .register("double", |args| match args.first() {
                    Some(openrpg_core::RuleValue::Number(value)) => {
                        Ok(openrpg_core::RuleValue::Number(value * 2.0))
                    }
                    _ => Err(EngineError::validation(
                        "DOUBLE_ARGUMENT_INVALID",
                        "double expects a number",
                    )),
                })?;
            registrar
                .resolvers_mut()
                .register("game:damage", "game:base_damage", 10, |input| {
                    Ok(json!(input["base"].as_i64().unwrap_or_default() + 1))
                })?;
            registrar
                .middleware_mut()
                .register("game:trace", |command, next| next(command))?;
            registrar.serializers_mut().register(
                "game:state",
                2,
                |value| Ok(value.clone()),
                |value| Ok(value.clone()),
            )?;
            registrar
                .migrations_mut()
                .register("game:state", 1, |mut value| {
                    value["value"] = json!(value["value"].as_i64().unwrap_or_default() + 1);
                    Ok(value)
                })?;
            registrar
                .debug_traces_mut()
                .register("game:state", |value| Ok(vec![format!("state:{value}")]))?;
            Ok(())
        });
    let dependent = ModuleDescriptor::new("game:ui", "0.4.0")
        .requires_version("game:base", "^1.2")
        .on_register(|registrar| {
            registrar
                .queries_mut()
                .register("game:tick", |context, _| Ok(json!(context.tick())))?;
            Ok(())
        });
    engine.register_module(dependent).unwrap();
    engine.register_module(base).unwrap();
    engine.register_module(QuestModule::descriptor()).unwrap();
    engine.register_module(FactionModule::descriptor()).unwrap();
    engine
        .register_module(ProgressionModule::descriptor(ProgressionModel::SkillUse {
            skill_id: "sword".into(),
            uses_per_point: 2,
        }))
        .unwrap();
    engine.boot().unwrap();

    assert_eq!(
        engine.module_order(),
        vec![
            "game:base",
            "game:ui",
            "openrpg-quest",
            "openrpg-factions",
            "openrpg-progression"
        ]
    );
    assert_eq!(engine.query("game:tick", &json!({})).unwrap(), json!(0));
    assert!(matches!(
        engine
            .execute(Command::new("game:ping", json!({})))
            .unwrap(),
        CommandResult::Success(_)
    ));
    let calc = engine
        .execute(Command::new("game:calc", json!({})))
        .unwrap();
    let CommandResult::Success(calc) = calc;
    assert_eq!(engine.world_value("resolved_damage"), Some(&json!(5)));
    assert!(
        calc.trace()
            .iter()
            .any(|entry| entry.starts_with("resolver:game:damage:game:base_damage"))
    );
    assert!(calc.trace().contains(&"middleware:game:trace".to_owned()));
    assert!(
        calc.trace()
            .contains(&"hook:command.before:game:before".to_owned())
    );
    assert_eq!(
        engine
            .formulas_mut()
            .evaluate_formula("double(2)", &BTreeMap::new())
            .unwrap()
            .0,
        4.0
    );
    assert!(engine.content().get("game:settings").is_some());
    assert_eq!(engine.tick(16).unwrap().simulation_steps(), 1);
    assert_eq!(engine.world_value("module_tick"), Some(&json!(true)));
    engine
        .execute(Command::new(
            "quest:accept",
            json!({"quest_id":"game:wolf_hunt"}),
        ))
        .unwrap();
    assert_eq!(
        engine.quest_log().state("game:wolf_hunt").unwrap().status(),
        QuestStatus::Active
    );
    let kill = engine
        .execute(Command::new("game:kill", json!({})).with_id("cmd:kill"))
        .unwrap();
    let CommandResult::Success(kill) = kill;
    assert_eq!(
        engine.quest_log().state("game:wolf_hunt").unwrap().status(),
        QuestStatus::Completed
    );
    assert!(
        kill.events()
            .iter()
            .any(|event| event.event_type() == "quest.completed")
    );
    let quest_status = engine
        .query("quest:status", &json!({"quest_id":"game:wolf_hunt"}))
        .unwrap();
    assert_eq!(quest_status["status"], json!("Completed"));
    engine
        .execute(Command::new(
            "quest:choose_outcome",
            json!({"quest_id":"game:wolf_hunt","outcome_id":"success"}),
        ))
        .unwrap();
    assert_eq!(engine.progression().xp(), 25);
    assert_eq!(engine.quest_inventory().quantity("game:token"), 2);
    assert_eq!(
        engine.factions().reputation("party", "game:wardens"),
        Some(5)
    );
    assert_eq!(
        engine
            .world_state()
            .get(&WorldScope::Global, "game:wolf_hunt_done"),
        Some(&WorldValue::Flag(true))
    );
    engine
        .execute(Command::new(
            "progression:signal",
            json!({"signal":{"signal":"skill_use","skill_id":"sword","amount":2}}),
        ))
        .unwrap();
    assert_eq!(engine.progression().skill_points(), 1);
    engine
        .execute(Command::new(
            "quest:accept",
            json!({"quest_id":"game:timed_hunt"}),
        ))
        .unwrap();
    engine
        .execute(Command::new("game:schedule_kill", json!({})))
        .unwrap();
    let scheduled_tick = engine.tick(16).unwrap();
    assert!(
        scheduled_tick
            .events()
            .iter()
            .any(|event| event.event_type() == "quest.completed")
    );
    assert_eq!(
        engine
            .query("quest:status", &json!({"quest_id":"game:timed_hunt"}))
            .unwrap()["status"],
        json!("Completed")
    );
    assert_eq!(
        engine
            .components_mut()
            .define(openrpg_core::ComponentSchema::new("game:late"))
            .unwrap_err()
            .code(),
        "REGISTRY_FROZEN"
    );
    assert_eq!(
        engine
            .commands_mut()
            .register("game:late", |_ctx, _| Ok(CommandOutcome))
            .unwrap_err()
            .code(),
        "REGISTRY_FROZEN"
    );
    assert_eq!(
        engine
            .register_module(ModuleDescriptor::new("game:late", "1.0.0"))
            .unwrap_err()
            .code(),
        "MODULE_REGISTRY_FROZEN"
    );

    engine
        .set_system_value("game:state", json!({"value": 4}))
        .unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(
        snapshot
            .module_versions()
            .get("game:base")
            .map(String::as_str),
        Some("1.2.0")
    );
    let mut encoded = serde_json::to_value(snapshot).unwrap();
    encoded["system_state"]["game:state"]["version"] = json!(1);
    encoded["system_state"]["game:state"]["payload"] = json!({"value": 4});
    let snapshot = serde_json::from_value(encoded).unwrap();

    let mut restored = OpenRpgCore::new(EngineConfig::default());
    restored
        .register_module(
            ModuleDescriptor::new("game:base", "1.2.0")
                .requires_engine_version("^0.1")
                .on_register(|registrar| {
                    registrar
                        .content_types_mut()
                        .register("game:config", |entry| {
                            if entry.data().get("valid").and_then(Value::as_bool) == Some(true) {
                                Ok(())
                            } else {
                                Err(EngineError::validation(
                                    "GAME_CONFIG_INVALID",
                                    "game config must set valid=true",
                                ))
                            }
                        })?;
                    registrar.serializers_mut().register(
                        "game:state",
                        2,
                        |value| Ok(value.clone()),
                        |value| Ok(value.clone()),
                    )?;
                    registrar
                        .migrations_mut()
                        .register("game:state", 1, |mut value| {
                            value["value"] = json!(value["value"].as_i64().unwrap_or_default() + 1);
                            Ok(value)
                        })?;
                    registrar
                        .debug_traces_mut()
                        .register("game:state", |value| Ok(vec![format!("state:{value}")]))?;
                    Ok(())
                }),
        )
        .unwrap();
    restored.register_module(QuestModule::descriptor()).unwrap();
    restored
        .register_module(FactionModule::descriptor())
        .unwrap();
    restored
        .register_module(ProgressionModule::descriptor(ProgressionModel::SkillUse {
            skill_id: "sword".into(),
            uses_per_point: 2,
        }))
        .unwrap();
    restored
        .register_module(
            ModuleDescriptor::new("game:ui", "0.4.0")
                .requires_version("game:base", "^1.2")
                .on_register(|registrar| {
                    registrar
                        .queries_mut()
                        .register("game:tick", |context, _| Ok(json!(context.tick())))?;
                    Ok(())
                }),
        )
        .unwrap();
    restored.boot().unwrap();
    restored.restore_snapshot(snapshot).unwrap();
    assert_eq!(
        restored.system_value("game:state"),
        Some(&json!({"value": 5}))
    );
    assert_eq!(restored.debug_trace().unwrap(), vec!["state:{\"value\":5}"]);
}

#[test]
fn failed_module_callback_discards_every_staged_registration() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .register_module(
            ModuleDescriptor::new("game:first", "1.0.0").on_register(|registrar| {
                registrar
                    .components_mut()
                    .define(openrpg_core::ComponentSchema::new("game:staged"))?;
                registrar
                    .commands_mut()
                    .register("game:duplicate", |_ctx, _| Ok(CommandOutcome))?;
                Ok(())
            }),
        )
        .unwrap();
    engine
        .register_module(
            ModuleDescriptor::new("game:second", "1.0.0").on_register(|registrar| {
                registrar
                    .commands_mut()
                    .register("game:duplicate", |_ctx, _| Ok(CommandOutcome))?;
                Ok(())
            }),
        )
        .unwrap();

    assert_eq!(engine.boot().unwrap_err().code(), "COMMAND_DUPLICATE");
    engine
        .components_mut()
        .define(openrpg_core::ComponentSchema::new("game:staged"))
        .unwrap();
    engine
        .commands_mut()
        .register("game:duplicate", |_ctx, _| Ok(CommandOutcome))
        .unwrap();
    assert!(!engine.is_booted());
}

#[test]
fn module_semver_requirements_are_enforced() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .register_module(ModuleDescriptor::new("game:base", "1.1.0"))
        .unwrap();
    engine
        .register_module(
            ModuleDescriptor::new("game:consumer", "1.0.0").requires_version("game:base", "^2.0"),
        )
        .unwrap();
    assert_eq!(
        engine.boot().unwrap_err().code(),
        "MODULE_DEPENDENCY_VERSION_INCOMPATIBLE"
    );

    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .register_module(
            ModuleDescriptor::new("game:future", "1.0.0").requires_engine_version(">=9.0"),
        )
        .unwrap();
    assert_eq!(
        engine.boot().unwrap_err().code(),
        "MODULE_ENGINE_VERSION_INCOMPATIBLE"
    );
}

#[test]
fn bootstrap_config_applies_seed_tick_content_modules_combat_and_locale() {
    let root = std::env::temp_dir().join(format!("openrpg-bootstrap-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("settings.json"),
        r#"{"entries":[{"kind":"item","id":"game:settings","data":{"enabled":true}}]}"#,
    )
    .unwrap();

    let mut config = openrpg_core::BootstrapConfig::default();
    config.engine.tick_rate_ms = 25;
    config.engine.rng_seed = "42".into();
    config.engine.dev_hot_reload = true;
    config.content.root = root.to_string_lossy().into_owned();
    config.content.formats = vec![openrpg_core::ContentFormatName::Json];
    config.localization.default_locale = "fr".into();
    config.modules.insert("game:base".into(), true);
    config.combat.mode = openrpg_core::CombatMode::ActiveTimeBattle;

    let mut engine = OpenRpgCore::from_bootstrap_config(config).unwrap();
    assert_eq!(engine.default_locale(), "fr");
    assert!(engine.dev_hot_reload_enabled());
    assert_eq!(
        engine.default_combat_config().mode,
        openrpg_core::CombatMode::ActiveTimeBattle
    );
    assert!(engine.content().get("game:settings").is_none());
    engine
        .register_module(ModuleDescriptor::new("game:base", "1.0.0"))
        .unwrap();
    engine.boot().unwrap();
    assert!(engine.content().get("game:settings").is_some());
    assert_eq!(engine.tick(24).unwrap().simulation_steps(), 0);
    assert_eq!(engine.tick(1).unwrap().simulation_steps(), 1);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bootstrap_strict_validation_controls_unknown_content_type_rejection() {
    let root = std::env::temp_dir().join(format!("openrpg-strict-content-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("custom.json"),
        r#"{"entries":[{"kind":"game:custom","id":"game:custom_entry","data":{"value":1}}]}"#,
    )
    .unwrap();

    let mut permissive = openrpg_core::BootstrapConfig::default();
    permissive.engine.rng_seed = "7".into();
    permissive.engine.strict_validation = false;
    permissive.content.root = root.to_string_lossy().into_owned();
    let mut engine = OpenRpgCore::from_bootstrap_config(permissive).unwrap();
    engine.boot().unwrap();
    assert!(engine.content().get("game:custom_entry").is_some());

    let mut strict = openrpg_core::BootstrapConfig::default();
    strict.engine.rng_seed = "7".into();
    strict.engine.strict_validation = true;
    strict.content.root = root.to_string_lossy().into_owned();
    let mut strict_engine = OpenRpgCore::from_bootstrap_config(strict).unwrap();
    assert_eq!(
        strict_engine.boot().unwrap_err().code(),
        "CONTENT_TYPE_UNKNOWN"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn creates_entities_with_components_and_records_patch() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    let entity_id = engine
        .entities_mut()
        .create_with_component(
            EntityId::new("entity:hero"),
            "core:identity",
            json!({ "name_key": "character.hero.name" }),
        )
        .expect("registered component should be accepted");

    let entities = engine.entities();
    let entity = entities.get(&entity_id).expect("entity exists");
    assert_eq!(entity.id(), &entity_id);
    assert_eq!(
        entity.component("core:identity").unwrap()["name_key"],
        "character.hero.name"
    );

    let patches = engine.drain_patches();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].op(), PatchOp::Add);
    assert_eq!(patches[0].path(), "/entities/entity:hero");
}

#[test]
fn creates_and_removes_plain_entities_with_patches_and_tags() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    let id = EntityId::new("entity:scout");
    engine.entities_mut().create(id.clone()).unwrap();
    engine.entities_mut().add_tag(&id, "party").unwrap();
    engine.entities_mut().add_tag(&id, "party").unwrap();

    {
        let entities = engine.entities();
        let entity = entities.get(&id).unwrap();
        assert!(entity.has_tag("party"));
        assert_eq!(entity.tags(), &["party"]);
        assert_eq!(entities.with_tag("party").count(), 1);
        assert_eq!(entities.iter().count(), 1);
    }

    engine.entities_mut().remove(&id).unwrap();
    assert!(engine.entities().get(&id).is_none());
    assert_eq!(engine.drain_patches().len(), 3);
}

#[test]
fn registered_command_can_emit_events_and_patches() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("world.setFlag", |ctx, command| {
            let key = command.payload()["key"].as_str().ok_or_else(|| {
                EngineError::validation("INVALID_FLAG_KEY", "flag key is required")
            })?;
            let value = command.payload()["value"].clone();

            ctx.set_world_value(key, value.clone());
            ctx.emit("world.flagSet", json!({ "key": key, "value": value }))?;

            Ok(CommandOutcome)
        })
        .unwrap();

    let result = engine
        .execute(Command::new(
            "world.setFlag",
            json!({ "key": "tutorial.done", "value": true }),
        ))
        .expect("known command should execute");

    assert!(matches!(result, CommandResult::Success(_)));
    assert_eq!(engine.world_value("tutorial.done"), Some(&json!(true)));

    let tick = engine.tick(16).unwrap();
    assert_eq!(tick.tick(), 1);
    assert_eq!(tick.events().len(), 1);
    assert_eq!(tick.events()[0].event_type(), "world.flagSet");
    assert_eq!(tick.patches()[0].path(), "/world/tutorial.done");
}

#[test]
fn command_results_events_and_input_requests_carry_accessibility_and_optional_snapshot() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("dialogue.present", |ctx, _| {
            ctx.set_accessibility(openrpg_core::AccessibilityMetadata {
                announcement_key: Some("dialogue.greeting".into()),
                detail_key: Some("dialogue.greeting.detail".into()),
                priority: openrpg_core::AnnouncementPriority::High,
                interrupt: true,
            });
            ctx.emit("dialogue.started", json!({"node":"greeting"}))?;
            ctx.request_input(openrpg_core::InputRequest::new(
                "input:choice",
                "dialogue_choice",
                None,
                json!({"options":["yes","no"]}),
            ));
            ctx.request_snapshot();
            Ok(CommandOutcome)
        })
        .unwrap();

    let result = engine
        .execute(Command::new("dialogue.present", json!({})))
        .unwrap();
    let CommandResult::Success(success) = result;
    let metadata = success.accessibility().unwrap();
    assert_eq!(
        metadata.announcement_key.as_deref(),
        Some("dialogue.greeting")
    );
    assert_eq!(success.events()[0].accessibility(), Some(metadata));
    assert!(success.snapshot().unwrap().get("tick").is_some());
    let tick = engine.tick(16).unwrap();
    assert_eq!(
        tick.pending_input_requests()[0].accessibility(),
        Some(metadata)
    );
}

#[test]
fn interceptors_can_deny_commands_before_handlers_run() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("debug.secret", |_ctx, _command| Ok(CommandOutcome))
        .unwrap();
    engine
        .interceptors_mut()
        .before_command("debug.secret", |_command| {
            InterceptorDecision::deny(EngineError::forbidden(
                "COMMAND_FORBIDDEN",
                "secret command denied",
            ))
        })
        .unwrap();

    let error = engine
        .execute(Command::new("debug.secret", json!({})))
        .expect_err("interceptor should deny command");

    assert_eq!(error.code(), "COMMAND_FORBIDDEN");
}

#[test]
fn failed_commands_roll_back_world_events_patches_and_event_ids() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("world.fail", |ctx, _| {
            ctx.set_world_value("temporary", json!(true));
            ctx.emit("world.temporary", json!({}))?;
            Err(EngineError::validation("EXPECTED_FAILURE", "rollback"))
        })
        .unwrap();

    let error = engine
        .execute(Command::new("world.fail", json!({})))
        .unwrap_err();
    assert_eq!(error.code(), "EXPECTED_FAILURE");
    assert_eq!(engine.world_value("temporary"), None);
    let tick = engine.tick(16).unwrap();
    assert!(tick.events().is_empty());
    assert!(tick.patches().is_empty());
}

#[test]
fn failed_commands_roll_back_entities_scoped_world_and_rng() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(19));
    let rng_before = engine.rng_mut().state();
    engine
        .commands_mut()
        .register("game:atomic_failure", |ctx, _| {
            ctx.entities_mut().create_with_component(
                EntityId::new("entity:temporary"),
                "core:identity",
                json!({"name_key":"game.temporary"}),
            )?;
            ctx.set_scoped_world_value(WorldScope::Global, "temporary", WorldValue::Flag(true))?;
            ctx.next_random_u64()?;
            Err(EngineError::validation(
                "EXPECTED_FAILURE",
                "rollback all state",
            ))
        })
        .unwrap();

    assert_eq!(
        engine
            .execute(Command::new("game:atomic_failure", json!({})))
            .unwrap_err()
            .code(),
        "EXPECTED_FAILURE"
    );
    assert!(
        engine
            .entities()
            .get(&EntityId::new("entity:temporary"))
            .is_none()
    );
    assert_eq!(
        engine.world_state().get(&WorldScope::Global, "temporary"),
        None
    );
    assert_eq!(engine.rng_mut().state(), rng_before);
    let tick = engine.tick(16).unwrap();
    assert!(tick.events().is_empty());
    assert!(tick.patches().is_empty());
}

#[test]
fn commands_can_attach_metadata_and_return_input_requests_and_traces() {
    let actor = EntityId::new("entity:hero");
    let command = Command::new("dialogue.start", json!({"graph":"game:guard"}))
        .with_id("cmd:42")
        .with_actor(actor.clone())
        .with_metadata("source", json!("frontend"));
    assert_eq!(command.id(), Some("cmd:42"));
    assert_eq!(command.actor_id(), Some(&actor));
    assert_eq!(command.metadata()["source"], "frontend");

    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("dialogue.start", |ctx, _| {
            ctx.request_input(openrpg_core::InputRequest::new(
                "input:1",
                "dialogue_choice",
                None,
                json!({"options": ["yes"]}),
            ));
            ctx.add_trace("dialogue.start -> greeting");
            Ok(CommandOutcome)
        })
        .unwrap();
    engine.execute(command).unwrap();
    let tick = engine.tick(16).unwrap();
    assert_eq!(tick.pending_input_requests().len(), 1);
    assert_eq!(tick.pending_input_requests()[0].kind(), "dialogue_choice");
    assert_eq!(tick.trace(), &["dialogue.start -> greeting"]);
}

#[test]
fn event_subscriptions_receive_emitted_events_and_can_be_removed() {
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = observed.clone();
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    let subscription = engine
        .subscribe_event("world.changed", move |event| {
            sink.lock().unwrap().push(event.id().to_owned());
        })
        .unwrap();
    engine
        .commands_mut()
        .register("world.change", |ctx, _| {
            ctx.emit("world.changed", json!({"flag": "door_open"}))?;
            Ok(CommandOutcome)
        })
        .unwrap();
    engine
        .execute(Command::new("world.change", json!({})))
        .unwrap();
    assert_eq!(*observed.lock().unwrap(), vec!["event:0".to_owned()]);
    assert!(engine.unsubscribe_event(subscription));
    assert_eq!(engine.event_listener_count("world.changed"), 0);
}

#[test]
fn listener_panics_are_isolated_and_committed_events_are_kept_in_the_event_log() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .subscribe_event("game:changed", |_event| panic!("listener failure"))
        .unwrap();
    let calls = Arc::new(Mutex::new(0));
    let calls_sink = Arc::clone(&calls);
    engine
        .subscribe_event("game:changed", move |_event| {
            *calls_sink.lock().unwrap() += 1;
        })
        .unwrap();
    engine
        .commands_mut()
        .register("game:change", |ctx, _| {
            ctx.emit("game:changed", json!({"value": 1}))?;
            Ok(CommandOutcome)
        })
        .unwrap();

    engine
        .execute(Command::new("game:change", json!({})))
        .unwrap();
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(engine.event_listener_failure_count(), 1);
    assert_eq!(engine.event_history().len(), 1);
    assert_eq!(engine.event_log().by_type("game:changed").count(), 1);
}

#[test]
fn interceptor_ids_are_unique_and_execution_order_is_in_command_trace() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("game:allowed", |_ctx, _| Ok(CommandOutcome))
        .unwrap();
    engine
        .interceptors_mut()
        .before_command_named("game:allowed", "first", |_command| {
            InterceptorDecision::Continue
        })
        .unwrap();
    assert_eq!(
        engine
            .interceptors_mut()
            .before_command_named("game:allowed", "first", |_command| {
                InterceptorDecision::Continue
            })
            .unwrap_err()
            .code(),
        "INTERCEPTOR_DUPLICATE"
    );
    let result = engine
        .execute(Command::new("game:allowed", json!({})))
        .unwrap();
    let CommandResult::Success(success) = result;
    assert_eq!(success.trace(), &["interceptor:first"]);
}

#[test]
fn custom_content_types_validate_entries_and_pack_loads_remain_atomic() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .content_types_mut()
        .register("item", |entry| {
            if entry
                .data()
                .get("weight")
                .and_then(serde_json::Value::as_f64)
                .is_some_and(|weight| weight >= 0.0)
            {
                Ok(())
            } else {
                Err(EngineError::validation(
                    "ITEM_WEIGHT_REQUIRED",
                    "item content requires a non-negative weight",
                ))
            }
        })
        .unwrap();

    let valid = ContentEntry::new("item", "game:stone", json!({"weight": 1.5}));
    let invalid = ContentEntry::new("item", "game:broken", json!({}));
    assert_eq!(
        engine
            .content_mut()
            .insert(invalid.clone())
            .unwrap_err()
            .code(),
        "ITEM_WEIGHT_REQUIRED"
    );
    let pack = ContentPack::new(vec![valid, invalid]);
    assert_eq!(
        engine.load_content_pack(pack).unwrap_err().code(),
        "ITEM_WEIGHT_REQUIRED"
    );
    assert!(engine.content().get("game:stone").is_none());
}

#[test]
fn scoped_world_changes_emit_patches_events_and_optional_history() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine.set_world_history_enabled(true);
    let scope = WorldScope::Entity("entity:hero".into());
    let change = engine
        .set_scoped_world_value(scope.clone(), "door.open", WorldValue::Flag(true))
        .unwrap();
    assert!(change.is_some());
    assert!(
        engine
            .set_scoped_world_value(scope.clone(), "door.open", WorldValue::Flag(true))
            .unwrap()
            .is_none()
    );
    assert_eq!(engine.world_state().history().len(), 1);
    assert_eq!(engine.world_state().flag(&scope, "door.open"), Some(true));

    let tick = engine.tick(16).unwrap();
    assert_eq!(tick.events().len(), 1);
    assert_eq!(tick.events()[0].event_type(), "world.stateChanged");
    assert_eq!(
        tick.patches()[0].path(),
        "/world/scopes/entity/entity:hero/door.open"
    );
}

#[test]
fn engine_snapshots_serialize_scoped_world_state() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    let scope = WorldScope::Region("region:harbor".into());
    engine
        .set_scoped_world_value(scope.clone(), "weather", WorldValue::Enum("rain".into()))
        .unwrap();
    let snapshot = engine.snapshot().unwrap();
    let encoded = serde_json::to_string(&snapshot).unwrap();
    let decoded = serde_json::from_str(&encoded).unwrap();

    let mut restored = OpenRpgCore::new(EngineConfig::default());
    restored.restore_snapshot(decoded).unwrap();
    assert_eq!(
        restored.world_state().get(&scope, "weather"),
        Some(&WorldValue::Enum("rain".into()))
    );
}

#[test]
fn snapshots_identify_the_rng_algorithm_and_reject_unsupported_versions_atomically() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(42));
    let before = engine.snapshot().unwrap();
    assert_eq!(before.rng_algorithm(), "xoshiro256**");
    assert_eq!(before.rng_algorithm_version(), 1);

    let mut encoded = serde_json::to_value(&before).unwrap();
    encoded["rng_algorithm_version"] = json!(2);
    let incompatible = serde_json::from_value(encoded).unwrap();
    assert_eq!(
        engine.restore_snapshot(incompatible).unwrap_err().code(),
        "SAVE_RNG_ALGORITHM_UNSUPPORTED"
    );
    assert_eq!(engine.snapshot().unwrap(), before);
}

#[test]
fn snapshots_reject_all_zero_rng_state_without_mutating_the_live_engine() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(42));
    let before = engine.snapshot().unwrap();

    let mut encoded = serde_json::to_value(&before).unwrap();
    encoded["rng_state"] = json!([0, 0, 0, 0]);
    let invalid = serde_json::from_value(encoded).unwrap();
    assert_eq!(
        engine.restore_snapshot(invalid).unwrap_err().code(),
        "SAVE_RNG_STATE_INVALID"
    );
    assert_eq!(engine.snapshot().unwrap(), before);
}

#[test]
fn combat_module_connects_atb_commands_events_and_save_state() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(1));
    let mut ability = AbilityDefinition::new("game:slash");
    ability.effects.push(Effect::Damage {
        amount: 5.0,
        damage_type: "physical".into(),
    });
    ability.effects.push(Effect::ApplyStatus {
        definition: StatusEffectDefinition::new("game:poison", Some(2)),
    });
    engine
        .load_content_pack(ContentPack::new(vec![ContentEntry::new(
            "ability",
            "game:slash",
            serde_json::to_value(ability).unwrap(),
        )]))
        .unwrap();
    engine.register_module(AbilityModule::descriptor()).unwrap();
    engine.register_module(CombatModule::descriptor()).unwrap();
    engine.boot().unwrap();

    let hero = Combatant::new(
        EntityId::new("entity:hero"),
        "blue",
        10,
        EffectState {
            health: Some(Health::new(20.0, 20.0).unwrap()),
            ..EffectState::default()
        },
    );
    let mut wolf_state = EffectState {
        health: Some(Health::new(20.0, 20.0).unwrap()),
        ..EffectState::default()
    };
    wolf_state
        .statuses
        .set_status_resistance("game:poison", 1.0)
        .unwrap();
    let wolf = Combatant::new(EntityId::new("entity:wolf"), "red", 5, wolf_state);
    let config = CombatModeConfig {
        mode: CombatMode::ActiveTimeBattle,
        format: CombatFormat::Party,
        atb: AtbSettings {
            gauge_per_initiative_ms: 1,
            ready_threshold: 10,
        },
    };
    engine
        .execute(Command::new(
            "combat:start",
            json!({"participants":[hero,wolf],"config":config}),
        ))
        .unwrap();
    let tick = engine.tick(1).unwrap();
    assert!(
        tick.events()
            .iter()
            .any(|event| event.event_type() == "combat.event")
    );

    let action_result = engine
        .execute(Command::new(
            "combat:perform_action",
            json!({
                "actor_id":"entity:hero",
                "target_ids":["entity:wolf"],
                "ability_id":"game:slash",
            }),
        ))
        .unwrap();
    let CommandResult::Success(action_success) = action_result;
    assert!(
        action_success
            .patches()
            .iter()
            .any(|patch| patch.path() == "/rng_state")
    );
    let state = engine.query("combat:state", &json!({})).unwrap();
    assert_eq!(
        state["participants"]["entity:wolf"]["state"]["health"]["current"],
        json!(15.0)
    );
    assert!(
        state["participants"]["entity:wolf"]["state"]["statuses"]["active"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    assert!(
        engine
            .event_history()
            .iter()
            .any(|event| event.event_type() == "combat.event")
    );

    let envelope = engine.save_envelope().unwrap();
    let mut restored = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(1));
    restored
        .register_module(AbilityModule::descriptor())
        .unwrap();
    restored
        .register_module(CombatModule::descriptor())
        .unwrap();
    restored.boot().unwrap();
    restored.restore_envelope(&envelope).unwrap();
    assert_eq!(restored.query("combat:state", &json!({})).unwrap(), state);
}

#[test]
fn combat_module_enforces_paused_and_batched_action_boundaries() {
    let mut realtime = OpenRpgCore::new(EngineConfig::default());
    realtime
        .register_module(CombatModule::descriptor())
        .unwrap();
    realtime.boot().unwrap();
    let hero = Combatant::new(
        EntityId::new("entity:hero"),
        "blue",
        10,
        EffectState::default(),
    );
    let wolf = Combatant::new(
        EntityId::new("entity:wolf"),
        "red",
        5,
        EffectState {
            health: Some(Health::new(20.0, 20.0).unwrap()),
            ..EffectState::default()
        },
    );
    let config = CombatModeConfig {
        mode: CombatMode::RealTimeWithPause,
        ..CombatModeConfig::default()
    };
    realtime
        .execute(Command::new(
            "combat:start",
            json!({"participants":[hero,wolf],"config":config}),
        ))
        .unwrap();
    let mut ability = AbilityDefinition::new("game:slash");
    ability.effects.push(Effect::Damage {
        amount: 5.0,
        damage_type: "physical".into(),
    });
    let action = || {
        Command::new(
            "combat:perform_action",
            json!({
                "actor_id":"entity:hero", "target_ids":["entity:wolf"], "ability":ability.clone(),
            }),
        )
    };
    assert_eq!(
        realtime.execute(action()).unwrap_err().code(),
        "COMBAT_SIMULATION_NOT_PAUSED"
    );
    realtime.set_paused(true);
    realtime.execute(action()).unwrap();
    assert_eq!(
        realtime.query("combat:state", &json!({})).unwrap()["participants"]["entity:wolf"]["state"]
            ["health"]["current"],
        json!(15.0)
    );

    let mut tactical = OpenRpgCore::new(EngineConfig::default());
    tactical
        .register_module(CombatModule::descriptor())
        .unwrap();
    tactical.boot().unwrap();
    let hero = Combatant::new(
        EntityId::new("entity:hero"),
        "blue",
        10,
        EffectState::default(),
    );
    let wolf = Combatant::new(
        EntityId::new("entity:wolf"),
        "red",
        5,
        EffectState {
            health: Some(Health::new(20.0, 20.0).unwrap()),
            ..EffectState::default()
        },
    );
    let config = CombatModeConfig {
        mode: CombatMode::TacticalGrid,
        ..CombatModeConfig::default()
    };
    tactical
        .execute(Command::new(
            "combat:start",
            json!({"participants":[hero,wolf],"config":config}),
        ))
        .unwrap();
    tactical
        .execute(Command::new("combat:begin_batch", json!({})))
        .unwrap();
    tactical
        .execute(Command::new(
            "combat:queue_action",
            json!({
                "actor_id":"entity:hero", "target_ids":["entity:wolf"], "ability":ability,
            }),
        ))
        .unwrap();
    tactical
        .execute(Command::new("combat:resolve_batch", json!({})))
        .unwrap();
    assert_eq!(
        tactical.query("combat:state", &json!({})).unwrap()["participants"]["entity:wolf"]["state"]
            ["health"]["current"],
        json!(15.0)
    );
}

#[test]
fn stats_inventory_and_equipment_modules_update_entity_components_transactionally() {
    let entity_id = EntityId::new("entity:hero");
    let item = ItemTemplate::new("game:sword", 1)
        .unwrap()
        .with_dimensions(2.5, 1.0)
        .unwrap();
    let equipment = EquipmentDefinition::new("game:sword", ["main_hand"])
        .with_flat_modifier("strength", 2.0)
        .with_passive("game:blade_mastery")
        .with_set("game:knight_set")
        .with_durability(50.0, 0.2)
        .unwrap();
    let set_bonus = EquipmentSetBonus::new("game:knight_set", 1)
        .unwrap()
        .with_flat_modifier("strength", 1.0)
        .with_passive("game:guard");

    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine.register_module(StatsModule::descriptor()).unwrap();
    engine
        .register_module(InventoryModule::descriptor())
        .unwrap();
    engine
        .register_module(EquipmentModule::descriptor())
        .unwrap();
    engine.entities_mut().create(entity_id.clone()).unwrap();
    engine
        .stage_content_pack(ContentPack::new(vec![
            ContentEntry::new("item", "game:sword", serde_json::to_value(item).unwrap()),
            ContentEntry::new(
                "equipment",
                "game:sword_equipment",
                serde_json::to_value(equipment).unwrap(),
            ),
            ContentEntry::new(
                "equipment_set",
                "game:knight_set",
                serde_json::to_value(set_bonus).unwrap(),
            ),
        ]))
        .unwrap();
    engine.boot().unwrap();

    engine
        .execute(Command::new(
            "stats:define",
            json!({"entity_id":"entity:hero","stat_id":"strength","base":10.0}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "resources:define",
            json!({"entity_id":"entity:hero","resource_id":"mana","max":20.0,"current":10.0}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "resources:spend",
            json!({"entity_id":"entity:hero","resource_id":"mana","amount":5.0}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "resources:restore",
            json!({"entity_id":"entity:hero","resource_id":"mana","amount":3.0}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "resources:get",
                &json!({"entity_id":"entity:hero","resource_id":"mana"})
            )
            .unwrap()["current"],
        json!(8.0)
    );

    engine
        .execute(Command::new(
            "inventory:add",
            json!({"entity_id":"entity:hero","item_id":"game:sword","quantity":1}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "equipment:define_slot",
            json!({"entity_id":"entity:hero","slot_id":"main_hand"}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "equipment:define_slot_group",
            json!({
                "entity_id":"entity:hero",
                "group":{"id":"hands","slots":["main_hand"]}
            }),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "equipment:equip",
            json!({"entity_id":"entity:hero","item_id":"game:sword","slot_id":"main_hand"}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({"entity_id":"entity:hero","stat_id":"strength"})
            )
            .unwrap()["value"],
        json!(13.0)
    );
    assert_eq!(
        engine
            .query("equipment:passives", &json!({"entity_id":"entity:hero"}))
            .unwrap(),
        json!(["game:blade_mastery", "game:guard"])
    );

    engine
        .execute(Command::new(
            "equipment:damage",
            json!({"entity_id":"entity:hero","item_id":"game:sword","amount":50.0}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({"entity_id":"entity:hero","stat_id":"strength"})
            )
            .unwrap()["value"],
        json!(11.4)
    );
    engine
        .execute(Command::new(
            "equipment:repair",
            json!({"entity_id":"entity:hero","item_id":"game:sword","amount":50.0}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({"entity_id":"entity:hero","stat_id":"strength"})
            )
            .unwrap()["value"],
        json!(13.0)
    );
    engine
        .execute(Command::new(
            "equipment:unequip",
            json!({"entity_id":"entity:hero","slot_id":"main_hand"}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "inventory:quantity",
                &json!({"entity_id":"entity:hero","item_id":"game:sword"})
            )
            .unwrap()["quantity"],
        json!(1)
    );
}

#[test]
fn effects_module_uses_seeded_resistance_and_applies_periodic_status_ticks() {
    let entity_id = EntityId::new("entity:target");
    let mut poison = StatusEffectDefinition::new("game:poison", Some(1));
    poison.periodic_effect = Some(PeriodicEffect::Damage {
        amount: 2.0,
        damage_type: "poison".into(),
    });
    poison.tick_timing = StatusTickTiming::EndOfTurn;
    poison.tags.insert("poison".into());

    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(1234));
    engine.register_module(EffectsModule::descriptor()).unwrap();
    engine.entities_mut().create(entity_id.clone()).unwrap();
    engine
        .entities_mut()
        .set_component(
            &entity_id,
            "core:health",
            serde_json::to_value(Health::new(30.0, 30.0).unwrap()).unwrap(),
        )
        .unwrap();
    engine
        .stage_content_pack(ContentPack::new(vec![ContentEntry::new(
            "status",
            "game:poison",
            serde_json::to_value(poison).unwrap(),
        )]))
        .unwrap();
    engine.boot().unwrap();

    engine
        .execute(Command::new(
            "status:set_resistance",
            json!({
                "entity_id":"entity:target", "status_id":"game:poison", "resistance":1.0,
            }),
        ))
        .unwrap();
    let rejected = engine
        .execute(Command::new(
            "status:apply",
            json!({
                "entity_id":"entity:target", "status_id":"game:poison",
            }),
        ))
        .unwrap();
    let CommandResult::Success(rejected) = rejected;
    assert!(
        rejected
            .patches()
            .iter()
            .any(|patch| patch.path() == "/rng_state")
    );
    assert!(
        engine
            .query("status:state", &json!({"entity_id":"entity:target"}))
            .unwrap()["active"]
            .as_object()
            .unwrap()
            .is_empty()
    );

    engine
        .execute(Command::new(
            "status:set_resistance",
            json!({
                "entity_id":"entity:target", "status_id":"game:poison", "resistance":0.0,
            }),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "status:apply",
            json!({
                "entity_id":"entity:target", "status_id":"game:poison",
            }),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "status:tick",
            json!({
                "entity_id":"entity:target", "timing":"EndOfTurn",
            }),
        ))
        .unwrap();
    let state = engine
        .query("effects:state", &json!({"entity_id":"entity:target"}))
        .unwrap();
    assert_eq!(state["health"]["current"], json!(28.0));
    assert!(state["statuses"]["active"].as_object().unwrap().is_empty());
    assert!(
        engine
            .event_history()
            .iter()
            .any(|event| event.event_type() == "status.expired")
    );
    assert!(
        engine
            .event_history()
            .iter()
            .any(|event| event.event_type() == "effect.event")
    );
}

#[test]
fn dialogue_module_runs_seeded_checks_conditions_and_transactional_consequences() {
    let graph = DialogueGraph {
        id: "town:guard".into(),
        start_node_id: "greeting".into(),
        nodes: BTreeMap::from([
            (
                "greeting".into(),
                DialogueNode {
                    id: "greeting".into(),
                    speaker_id: Some("town:guard_npc".into()),
                    text_key: "guard.greeting".into(),
                    options: vec![
                        DialogueOption {
                            id: "pass".into(),
                            text_key: "guard.pass".into(),
                            target_node_id: Some("thanks".into()),
                            conditions: vec![DialogueCondition::SkillCheck {
                                check_id: "persuasion".into(),
                                expected_success: true,
                            }],
                            consequences: vec![
                                DialogueConsequence::SetFlag {
                                    key: "door_open".into(),
                                    value: true,
                                },
                                DialogueConsequence::SetVariable {
                                    key: "guard_mood".into(),
                                    value: json!("friendly"),
                                },
                            ],
                        },
                        DialogueOption {
                            id: "leave".into(),
                            text_key: "guard.leave".into(),
                            target_node_id: None,
                            conditions: Vec::new(),
                            consequences: Vec::new(),
                        },
                    ],
                },
            ),
            (
                "thanks".into(),
                DialogueNode {
                    id: "thanks".into(),
                    speaker_id: Some("town:guard_npc".into()),
                    text_key: "guard.thanks".into(),
                    options: vec![DialogueOption {
                        id: "finish".into(),
                        text_key: "guard.goodbye".into(),
                        target_node_id: None,
                        conditions: Vec::new(),
                        consequences: Vec::new(),
                    }],
                },
            ),
        ]),
    };
    let entity_id = EntityId::new("entity:hero");
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(42));
    engine
        .register_module(DialogueModule::descriptor())
        .unwrap();
    engine.entities_mut().create(entity_id).unwrap();
    engine
        .stage_content_pack(ContentPack::new(vec![ContentEntry::new(
            "dialogue",
            "town:guard",
            serde_json::to_value(graph).unwrap(),
        )]))
        .unwrap();
    engine.boot().unwrap();

    engine
        .execute(Command::new(
            "dialogue:start",
            json!({
                "entity_id":"entity:hero", "graph_id":"town:guard", "session_id":"session:1",
            }),
        ))
        .unwrap();
    let check = engine.execute(Command::new("dialogue:skill_check", json!({
        "entity_id":"entity:hero", "check_id":"persuasion", "skill_id":"persuasion", "modifier":20, "difficulty":1,
    }))).unwrap();
    let CommandResult::Success(check) = check;
    assert!(
        check
            .patches()
            .iter()
            .any(|patch| patch.path() == "/rng_state")
    );
    let options = engine
        .query("dialogue:options", &json!({"entity_id":"entity:hero"}))
        .unwrap();
    assert_eq!(options.as_array().unwrap().len(), 2);

    engine
        .execute(Command::new(
            "dialogue:choose",
            json!({"entity_id":"entity:hero","option_id":"pass"}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .world_state()
            .flag(&WorldScope::Global, "dialogue.flag.door_open"),
        Some(true)
    );
    assert_eq!(
        engine
            .world_state()
            .get(&WorldScope::Global, "dialogue.variable.guard_mood"),
        Some(&WorldValue::Json(json!("friendly")))
    );
    let state = engine
        .query("dialogue:state", &json!({"entity_id":"entity:hero"}))
        .unwrap();
    assert_eq!(state["session"]["current_node_id"], json!("thanks"));

    engine
        .execute(Command::new(
            "dialogue:choose",
            json!({"entity_id":"entity:hero","option_id":"finish"}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query("dialogue:state", &json!({"entity_id":"entity:hero"}))
            .unwrap()["session"]["finished"],
        json!(true)
    );
    assert!(
        engine
            .event_history()
            .iter()
            .any(|event| event.event_type() == "dialogue.finished")
    );
}

#[test]
fn save_envelopes_round_trip_through_engine_restore() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(123));
    engine.set_world_value("checkpoint", json!({"value": 7}));
    let envelope = engine.save_envelope().unwrap();
    let encoded = envelope.to_json().unwrap();
    let decoded = openrpg_core::SaveEnvelope::from_json(&encoded).unwrap();

    let mut restored = OpenRpgCore::new(EngineConfig::default().with_seed(999));
    restored.restore_envelope(&decoded).unwrap();
    assert_eq!(
        restored.world_value("checkpoint"),
        Some(&json!({"value": 7}))
    );
    assert_eq!(restored.snapshot().unwrap().tick(), 0);
}

#[test]
fn seeded_rng_produces_stable_sequences() {
    let mut first = OpenRpgCore::new(EngineConfig::default().with_seed(42));
    let mut second = OpenRpgCore::new(EngineConfig::default().with_seed(42));

    let first_rolls = [
        first.rng_mut().next_u32(),
        first.rng_mut().next_u32(),
        first.rng_mut().range_u32(1..=20),
    ];
    let second_rolls = [
        second.rng_mut().next_u32(),
        second.rng_mut().next_u32(),
        second.rng_mut().range_u32(1..=20),
    ];

    assert_eq!(first_rolls, second_rolls);
}

#[test]
fn snapshots_preserve_the_rng_sequence() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(77));
    for _ in 0..5 {
        engine.rng_mut().next_u32();
    }
    engine
        .commands_mut()
        .register("snapshot.emit", |ctx, _| {
            ctx.emit("snapshot.event", json!({"ok": true}))?;
            ctx.request_input(openrpg_core::InputRequest::new(
                "input:resume",
                "confirm",
                None,
                json!({}),
            ));
            ctx.add_trace("snapshot event queued");
            Ok(CommandOutcome)
        })
        .unwrap();
    engine
        .execute(Command::new("snapshot.emit", json!({})))
        .unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.pending_event_count(), 1);
    assert_eq!(snapshot.pending_patch_count(), 0);
    let expected = (0..8)
        .map(|_| engine.rng_mut().next_u32())
        .collect::<Vec<_>>();

    let mut restored = OpenRpgCore::new(EngineConfig::default());
    restored
        .commands_mut()
        .register("snapshot.emit", |ctx, _| {
            ctx.emit("snapshot.event", json!({"ok": true}))?;
            ctx.request_input(openrpg_core::InputRequest::new(
                "input:resume",
                "confirm",
                None,
                json!({}),
            ));
            ctx.add_trace("snapshot event queued");
            Ok(CommandOutcome)
        })
        .unwrap();
    restored.restore_snapshot(snapshot).unwrap();
    restored
        .execute(Command::new("snapshot.emit", json!({})))
        .unwrap();
    let actual = (0..8)
        .map(|_| restored.rng_mut().next_u32())
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    let tick = restored.tick(16).unwrap();
    assert_eq!(
        tick.events()
            .iter()
            .map(|event| event.id())
            .collect::<Vec<_>>(),
        vec!["event:0", "event:1"]
    );
    assert_eq!(tick.pending_input_requests().len(), 2);
    assert_eq!(tick.trace().len(), 2);
}

#[test]
fn fixed_step_tick_is_partition_independent_and_caps_catch_up() {
    let mut one_frame = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));
    let mut split_frames = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));

    let one = one_frame.tick(30).unwrap();
    let first = split_frames.tick(7).unwrap();
    let second = split_frames.tick(8).unwrap();
    let third = split_frames.tick(15).unwrap();

    assert_eq!(one.simulation_steps(), 3);
    assert_eq!(
        first.simulation_steps() + second.simulation_steps() + third.simulation_steps(),
        3
    );
    assert_eq!(one_frame.current_tick(), split_frames.current_tick());

    let mut capped = OpenRpgCore::new(
        EngineConfig::default()
            .with_tick_rate_ms(10)
            .with_max_catch_up_steps(2),
    );
    assert_eq!(capped.tick(50).unwrap().simulation_steps(), 2);
    assert_eq!(capped.tick(0).unwrap().simulation_steps(), 2);
    assert_eq!(capped.tick(0).unwrap().simulation_steps(), 1);
}

#[test]
fn pause_freezes_simulation_and_queued_commands_run_fifo_on_fixed_steps() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));
    engine
        .commands_mut()
        .register("world.set", |ctx, command| {
            let value = command.payload()["value"].as_i64().unwrap();
            ctx.set_world_value("sequence", json!(value));
            Ok(CommandOutcome)
        })
        .unwrap();
    engine.enqueue_command(Command::new("world.set", json!({"value": 1})));
    engine.enqueue_command(Command::new("world.set", json!({"value": 2})));
    engine.set_paused(true);
    assert_eq!(engine.tick(100).unwrap().simulation_steps(), 0);
    assert_eq!(engine.world_value("sequence"), None);
    engine.set_paused(false);
    assert_eq!(engine.tick(10).unwrap().simulation_steps(), 1);
    assert_eq!(engine.world_value("sequence"), Some(&json!(2)));
}

#[test]
fn tick_handlers_run_in_registration_order_and_rollback_on_failure() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));
    engine
        .tick_handlers_mut()
        .register("first", |ctx| {
            ctx.set_world_value("first", json!(true));
            Ok(())
        })
        .unwrap();
    engine
        .tick_handlers_mut()
        .register("failing", |ctx| {
            ctx.set_world_value("temporary", json!(true));
            Err(EngineError::validation(
                "TICK_HANDLER_FAILED",
                "rollback this handler",
            ))
        })
        .unwrap();
    engine
        .tick_handlers_mut()
        .register("last", |ctx| {
            ctx.set_world_value("last", json!(true));
            Ok(())
        })
        .unwrap();

    let result = engine.tick(10).unwrap();
    assert_eq!(result.simulation_steps(), 1);
    assert_eq!(result.command_errors().len(), 1);
    assert_eq!(result.command_errors()[0].code(), "TICK_HANDLER_FAILED");
    assert_eq!(engine.world_value("first"), Some(&json!(true)));
    assert_eq!(engine.world_value("temporary"), None);
    assert_eq!(engine.world_value("last"), Some(&json!(true)));
    assert_eq!(result.trace(), &["tick_handler:first", "tick_handler:last"]);
}

#[test]
fn delayed_commands_and_events_follow_the_fixed_tick_clock_and_survive_snapshots() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));
    engine
        .commands_mut()
        .register("game:due", |ctx, _| {
            ctx.set_world_value("delayed_command", json!(true));
            Ok(CommandOutcome)
        })
        .unwrap();
    engine
        .commands_mut()
        .register("game:schedule", |ctx, _| {
            ctx.schedule_event_after(1, "game:delayed_event", json!({"source":"timer"}))?;
            ctx.schedule_command_after(2, Command::new("game:due", json!({})))?;
            Ok(CommandOutcome)
        })
        .unwrap();
    engine
        .execute(Command::new("game:schedule", json!({})))
        .unwrap();
    let snapshot = serde_json::to_string(&engine.snapshot().unwrap()).unwrap();

    let mut restored = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));
    restored
        .commands_mut()
        .register("game:due", |ctx, _| {
            ctx.set_world_value("delayed_command", json!(true));
            Ok(CommandOutcome)
        })
        .unwrap();
    restored
        .commands_mut()
        .register("game:schedule", |_ctx, _| Ok(CommandOutcome))
        .unwrap();
    restored
        .restore_snapshot(serde_json::from_str(&snapshot).unwrap())
        .unwrap();
    restored.set_paused(true);
    assert_eq!(restored.tick(100).unwrap().simulation_steps(), 0);
    assert_eq!(restored.world_value("delayed_command"), None);
    restored.set_paused(false);

    let first = restored.tick(10).unwrap();
    assert_eq!(first.events().len(), 1);
    assert_eq!(first.events()[0].event_type(), "game:delayed_event");
    assert_eq!(first.events()[0].tick(), 1);
    assert_eq!(restored.world_value("delayed_command"), None);
    restored.tick(10).unwrap();
    assert_eq!(restored.world_value("delayed_command"), Some(&json!(true)));
}

#[test]
fn failed_commands_roll_back_scheduled_work_and_reserved_event_ids() {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(10));
    engine
        .commands_mut()
        .register("game:fail_schedule", |ctx, _| {
            ctx.schedule_event_after(1, "game:discarded", json!({}))?;
            Err(EngineError::validation(
                "EXPECTED_FAILURE",
                "discard scheduled work",
            ))
        })
        .unwrap();
    engine
        .commands_mut()
        .register("game:emit", |ctx, _| {
            ctx.emit("game:committed", json!({}))?;
            Ok(CommandOutcome)
        })
        .unwrap();
    assert_eq!(
        engine
            .execute(Command::new("game:fail_schedule", json!({})))
            .unwrap_err()
            .code(),
        "EXPECTED_FAILURE"
    );
    engine
        .execute(Command::new("game:emit", json!({})))
        .unwrap();
    let tick = engine.tick(10).unwrap();
    assert_eq!(tick.events().len(), 1);
    assert_eq!(tick.events()[0].id(), "event:0");
}

#[test]
fn registered_queries_are_read_only_and_reject_duplicate_ids() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine.set_world_value("chapter", json!(3));
    engine
        .queries_mut()
        .register("game:chapter", |context, _| {
            Ok(context.world_value("chapter").cloned().unwrap_or(json!(0)))
        })
        .unwrap();
    assert_eq!(engine.query("game:chapter", &json!({})).unwrap(), json!(3));
    assert_eq!(
        engine
            .queries_mut()
            .register("game:chapter", |_context, _| Ok(json!(0)))
            .unwrap_err()
            .code(),
        "QUERY_DUPLICATE"
    );
    engine.boot().unwrap();
    assert_eq!(
        engine
            .queries_mut()
            .register("game:late", |_context, _| Ok(json!(0)))
            .unwrap_err()
            .code(),
        "REGISTRY_FROZEN"
    );
}

#[test]
fn command_registration_rejects_duplicate_and_post_boot_changes() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("game:noop", |_context, _| Ok(CommandOutcome))
        .unwrap();
    assert_eq!(
        engine
            .commands_mut()
            .register("game:noop", |_context, _| Ok(CommandOutcome))
            .unwrap_err()
            .code(),
        "COMMAND_DUPLICATE"
    );
    engine.boot().unwrap();
    assert_eq!(
        engine
            .commands_mut()
            .register("game:late", |_context, _| Ok(CommandOutcome))
            .unwrap_err()
            .code(),
        "REGISTRY_FROZEN"
    );
}
