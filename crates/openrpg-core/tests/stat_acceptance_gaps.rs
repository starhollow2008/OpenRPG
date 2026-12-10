use std::collections::BTreeMap;

use openrpg_core::rules::{FormulaRegistry, RuleValue};
use openrpg_core::stats::{StatBlock, StatModifier, StatModifierStacking};
use openrpg_core::{Command, EngineConfig, EntityId, OpenRpgCore, StatsModule};
use serde_json::json;

fn stats_engine() -> OpenRpgCore {
    let mut engine = OpenRpgCore::new(EngineConfig::default().with_tick_rate_ms(1));
    engine.register_module(StatsModule::descriptor()).unwrap();
    engine.boot().unwrap();
    engine
        .entities_mut()
        .create(EntityId::new("entity:hero"))
        .unwrap();
    engine
}

#[test]
fn modifiers_resolve_by_priority_and_configurable_group_stacking() {
    let mut stats = StatBlock::new();
    stats.define_stat("power", 10.0);
    stats
        .add_modifier_with_metadata(
            "power",
            StatModifier::flat("low", 3.0).with_metadata(
                1,
                StatModifierStacking::Replace,
                Vec::<String>::new(),
                Some("stance".into()),
                None,
            ),
        )
        .unwrap();
    stats
        .add_modifier_with_metadata(
            "power",
            StatModifier::flat("high", 7.0).with_metadata(
                5,
                StatModifierStacking::Replace,
                Vec::<String>::new(),
                Some("stance".into()),
                None,
            ),
        )
        .unwrap();
    assert_eq!(stats.final_value("power"), Some(17.0));

    stats
        .add_modifier_with_metadata(
            "power",
            StatModifier::flat("buff-a", 2.0).with_metadata(
                0,
                StatModifierStacking::Highest,
                Vec::<String>::new(),
                Some("buffs".into()),
                None,
            ),
        )
        .unwrap();
    stats
        .add_modifier_with_metadata(
            "power",
            StatModifier::flat("buff-b", 4.0).with_metadata(
                0,
                StatModifierStacking::Highest,
                Vec::<String>::new(),
                Some("buffs".into()),
                None,
            ),
        )
        .unwrap();
    assert_eq!(stats.final_value("power"), Some(21.0));
}

#[test]
fn source_and_tag_removal_and_categorical_queries_work() {
    let mut stats = StatBlock::new();
    stats.define_stat("armor", 5.0);
    stats.define_category("damage_type", "fire");
    stats
        .add_modifier_with_metadata(
            "armor",
            StatModifier::flat("gear:ring", 2.0).with_metadata(
                0,
                StatModifierStacking::Additive,
                vec!["equipment".to_owned()],
                None,
                None,
            ),
        )
        .unwrap();
    stats
        .add_modifier_with_metadata(
            "armor",
            StatModifier::flat("aura", 3.0).with_metadata(
                0,
                StatModifierStacking::Additive,
                vec!["temporary".to_owned()],
                None,
                None,
            ),
        )
        .unwrap();
    stats.remove_modifiers_by_tag("equipment");
    assert_eq!(stats.final_value("armor"), Some(8.0));
    stats.remove_modifiers_by_source("aura");
    assert_eq!(stats.final_value("armor"), Some(5.0));
    assert_eq!(stats.category_value("damage_type"), Some("fire"));
}

#[test]
fn temporary_modifiers_expire_on_common_tick_and_snapshot_restores_them() {
    let mut engine = stats_engine();
    engine
        .execute(Command::new(
            "stats:define",
            json!({"entity_id":"entity:hero","stat_id":"strength","base":10.0}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "stats:define_category",
            json!({
                "entity_id":"entity:hero","stat_id":"damage_type","value":"fire"
            }),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "stats:category",
                &json!({
                    "entity_id":"entity:hero","stat_id":"damage_type"
                })
            )
            .unwrap()["value"],
        json!("fire")
    );
    assert!(engine.execute(Command::new("stats:add_modifier", json!({
        "entity_id":"entity:hero","stat_id":"missing","source":"bad","kind":"flat","value":1.0
    }))).is_err());
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({
                    "entity_id":"entity:hero","stat_id":"strength"
                })
            )
            .unwrap()["value"],
        json!(10.0)
    );
    engine.execute(Command::new("stats:add_modifier", json!({
        "entity_id":"entity:hero","stat_id":"strength","source":"potion","kind":"flat","value":5.0,"duration_ticks":1
    }))).unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({"entity_id":"entity:hero","stat_id":"strength"})
            )
            .unwrap()["value"],
        json!(15.0)
    );
    engine.tick(1).unwrap();
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({"entity_id":"entity:hero","stat_id":"strength"})
            )
            .unwrap()["value"],
        json!(10.0)
    );
    engine.restore_snapshot(snapshot).unwrap();
    assert_eq!(
        engine
            .query(
                "stats:get",
                &json!({"entity_id":"entity:hero","stat_id":"strength"})
            )
            .unwrap()["value"],
        json!(15.0)
    );
}

#[test]
fn derived_stat_uses_the_existing_formula_context() {
    let mut stats = StatBlock::new();
    stats.define_stat("derived", 4.0);
    stats
        .set_derived_formula("derived", "base * level + bonus")
        .unwrap();
    stats.add_flat_modifier("derived", "gear", 1.0);
    let formulas = FormulaRegistry::new();
    let context = BTreeMap::from([
        ("level".into(), RuleValue::Number(3.0)),
        ("bonus".into(), RuleValue::Number(2.0)),
    ]);
    assert_eq!(
        stats.derived_value("derived", &formulas, &context).unwrap(),
        Some(15.0)
    );
}

#[test]
fn modifier_command_rejects_malformed_optional_metadata() {
    for (field, value) in [
        ("priority", json!("high")),
        ("priority", json!(i64::MAX)),
        ("scaling_group", json!(42)),
        ("source_tags", json!("equipment")),
        ("source_tags", json!(["equipment", 7])),
    ] {
        let mut engine = stats_engine();
        engine
            .execute(Command::new(
                "stats:define",
                json!({"entity_id":"entity:hero","stat_id":"strength","base":10.0}),
            ))
            .unwrap();
        let mut payload = json!({"entity_id":"entity:hero","stat_id":"strength","source":"test","kind":"flat","value":1.0});
        payload[field] = value;
        let error = engine
            .execute(Command::new("stats:add_modifier", payload))
            .unwrap_err();
        assert!(matches!(
            error.code(),
            "STAT_PRIORITY_INVALID" | "STAT_SCALING_GROUP_INVALID" | "STAT_MODIFIER_INVALID"
        ));
        assert_eq!(
            engine
                .query(
                    "stats:get",
                    &json!({"entity_id":"entity:hero","stat_id":"strength"})
                )
                .unwrap()["value"],
            json!(10.0)
        );
    }
}

#[test]
fn modifier_duration_overflow_is_a_structured_error() {
    let mut engine = stats_engine();
    engine
        .execute(Command::new(
            "stats:define",
            json!({"entity_id":"entity:hero","stat_id":"strength","base":10.0}),
        ))
        .unwrap();
    engine.tick(1).unwrap();
    let error = engine.execute(Command::new("stats:add_modifier", json!({
        "entity_id":"entity:hero","stat_id":"strength","source":"long","kind":"flat","value":1.0,"duration_ticks":u64::MAX
    }))).unwrap_err();
    assert_eq!(error.code(), "STAT_DURATION_OVERFLOW");
}

#[test]
fn engine_exposes_bounded_formula_derived_stat_query() {
    let mut engine = stats_engine();
    engine
        .execute(Command::new(
            "stats:define",
            json!({"entity_id":"entity:hero","stat_id":"derived","base":4.0}),
        ))
        .unwrap();
    engine
        .execute(Command::new(
            "stats:set_formula",
            json!({"entity_id":"entity:hero","stat_id":"derived","formula":"base * level + bonus"}),
        ))
        .unwrap();
    assert_eq!(
        engine
            .query(
                "stats:derived",
                &json!({
                    "entity_id":"entity:hero","stat_id":"derived","context":{"level":3,"bonus":2}
                })
            )
            .unwrap()["value"],
        json!(14.0)
    );
    let too_many = (0..33)
        .map(|index| (format!("v{index}"), json!(index)))
        .collect::<serde_json::Map<_, _>>();
    let error = engine
        .query(
            "stats:derived",
            &json!({
                "entity_id":"entity:hero","stat_id":"derived","context":too_many
            }),
        )
        .unwrap_err();
    assert_eq!(error.code(), "STAT_FORMULA_CONTEXT_INVALID");
}

#[test]
fn deserialized_derived_formula_is_validated() {
    let mut stats = StatBlock::new();
    stats.define_stat("derived", 1.0);
    let mut serialized = serde_json::to_value(stats).unwrap();
    serialized["stats"]["derived"]["derived_formula"] = json!("  ");
    let decoded: StatBlock = serde_json::from_value(serialized).unwrap();
    assert_eq!(decoded.validate().unwrap_err().code(), "STAT_BLOCK_INVALID");
}
