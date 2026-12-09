use openrpg_core::{
    Command, CommandOutcome, CommandResult, ComponentSchema, ContentEntry, ContentPack,
    EngineConfig, EngineError, EntityId, InterceptorDecision, ModuleDescriptor, OpenRpgCore,
    PatchOp, WorldScope, WorldValue,
};
use serde_json::json;

fn demo_module(id: &str) -> ModuleDescriptor {
    ModuleDescriptor::new(id, "0.1.0")
}

#[test]
fn boots_modules_when_dependencies_are_registered() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine.register_module(demo_module("openrpg-inventory"));
    engine.register_module(
        ModuleDescriptor::new("openrpg-equipment", "0.1.0").requires("openrpg-inventory"),
    );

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
    engine.register_module(
        ModuleDescriptor::new("openrpg-equipment", "0.1.0").requires("openrpg-inventory"),
    );

    let error = engine
        .boot()
        .expect_err("missing dependency should fail boot");

    assert_eq!(error.code(), "MODULE_DEPENDENCY_MISSING");
    assert!(error.message().contains("openrpg-inventory"));
}

#[test]
fn boot_rejects_duplicate_module_ids() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine.register_module(demo_module("openrpg-inventory"));
    engine.register_module(demo_module("openrpg-inventory"));

    let error = engine.boot().expect_err("duplicate modules must fail boot");
    assert_eq!(error.code(), "MODULE_ID_DUPLICATE");
}

#[test]
fn creates_entities_with_components_and_records_patch() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .components_mut()
        .define(ComponentSchema::new("core:identity"));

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
            ctx.emit("world.flagSet", json!({ "key": key, "value": value }));

            Ok(CommandOutcome)
        });

    let result = engine
        .execute(Command::new(
            "world.setFlag",
            json!({ "key": "tutorial.done", "value": true }),
        ))
        .expect("known command should execute");

    assert!(matches!(result, CommandResult::Success(_)));
    assert_eq!(engine.world_value("tutorial.done"), Some(&json!(true)));

    let tick = engine.tick(16);
    assert_eq!(tick.tick(), 1);
    assert_eq!(tick.events().len(), 1);
    assert_eq!(tick.events()[0].event_type(), "world.flagSet");
    assert_eq!(tick.patches()[0].path(), "/world/tutorial.done");
}

#[test]
fn interceptors_can_deny_commands_before_handlers_run() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine
        .commands_mut()
        .register("debug.secret", |_ctx, _command| Ok(CommandOutcome));
    engine
        .interceptors_mut()
        .before_command("debug.secret", |_command| {
            InterceptorDecision::deny(EngineError::forbidden(
                "COMMAND_FORBIDDEN",
                "secret command denied",
            ))
        });

    let error = engine
        .execute(Command::new("debug.secret", json!({})))
        .expect_err("interceptor should deny command");

    assert_eq!(error.code(), "COMMAND_FORBIDDEN");
}

#[test]
fn failed_commands_roll_back_world_events_patches_and_event_ids() {
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    engine.commands_mut().register("world.fail", |ctx, _| {
        ctx.set_world_value("temporary", json!(true));
        ctx.emit("world.temporary", json!({}));
        Err(EngineError::validation("EXPECTED_FAILURE", "rollback"))
    });

    let error = engine
        .execute(Command::new("world.fail", json!({})))
        .unwrap_err();
    assert_eq!(error.code(), "EXPECTED_FAILURE");
    assert_eq!(engine.world_value("temporary"), None);
    let tick = engine.tick(16);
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
    engine.commands_mut().register("dialogue.start", |ctx, _| {
        ctx.request_input(openrpg_core::InputRequest::new(
            "input:1",
            "dialogue_choice",
            None,
            json!({"options": ["yes"]}),
        ));
        ctx.add_trace("dialogue.start -> greeting");
        Ok(CommandOutcome)
    });
    engine.execute(command).unwrap();
    let tick = engine.tick(16);
    assert_eq!(tick.pending_input_requests().len(), 1);
    assert_eq!(tick.pending_input_requests()[0].kind(), "dialogue_choice");
    assert_eq!(tick.trace(), &["dialogue.start -> greeting"]);
}

#[test]
fn event_subscriptions_receive_emitted_events_and_can_be_removed() {
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = observed.clone();
    let mut engine = OpenRpgCore::new(EngineConfig::default());
    let subscription = engine.subscribe_event("world.changed", move |event| {
        sink.lock().unwrap().push(event.id().to_owned());
    });
    engine.commands_mut().register("world.change", |ctx, _| {
        ctx.emit("world.changed", json!({"flag": "door_open"}));
        Ok(CommandOutcome)
    });
    engine
        .execute(Command::new("world.change", json!({})))
        .unwrap();
    assert_eq!(*observed.lock().unwrap(), vec!["event:0".to_owned()]);
    assert!(engine.unsubscribe_event(subscription));
    assert_eq!(engine.event_listener_count("world.changed"), 0);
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

    let tick = engine.tick(16);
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
    engine.commands_mut().register("snapshot.emit", |ctx, _| {
        ctx.emit("snapshot.event", json!({"ok": true}));
        ctx.request_input(openrpg_core::InputRequest::new(
            "input:resume",
            "confirm",
            None,
            json!({}),
        ));
        ctx.add_trace("snapshot event queued");
        Ok(CommandOutcome)
    });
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
    restored.commands_mut().register("snapshot.emit", |ctx, _| {
        ctx.emit("snapshot.event", json!({"ok": true}));
        ctx.request_input(openrpg_core::InputRequest::new(
            "input:resume",
            "confirm",
            None,
            json!({}),
        ));
        ctx.add_trace("snapshot event queued");
        Ok(CommandOutcome)
    });
    restored.restore_snapshot(snapshot).unwrap();
    restored
        .execute(Command::new("snapshot.emit", json!({})))
        .unwrap();
    let actual = (0..8)
        .map(|_| restored.rng_mut().next_u32())
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    let tick = restored.tick(16);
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
