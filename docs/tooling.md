# Core tooling

## Build and test

Use Cargo for the verified workspace checks, tests, release build, formatting, and linting:

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo build --workspace --release
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

[Blaze](https://github.com/indexable-inc/blaze) is under evaluation. Current releases do not publish a Linux x86-64 binary. The last x86-64 release we tested initialized its toolchain but failed to launch dependency build scripts on Ubuntu 26.04, so it is not a working build path for this workspace yet.

`openrpg_core::tooling` contains headless helpers for build pipelines, editor backends,
debug consoles, and deterministic balance checks. The crate also ships an `openrpg` CLI.

## CLI commands

Run the CLI with `cargo run --bin openrpg -- <command>`:

```bash
cargo run --bin openrpg -- validate data/content.toml
cargo run --bin openrpg -- config-check openrpg.toml
cargo run --bin openrpg -- inspect-save saves/slot-1.json /world/tutorial.done
cargo run --bin openrpg -- simulate-loot data/loot.json 10000 1234
cargo run --bin openrpg -- rule-trace 'max(level * 2 + bonus, 12)' data/rule-context.json
cargo run --bin openrpg -- simulate-combat data/combat-scenario.json
cargo run --bin openrpg -- quest-check data/quests.json
cargo run --bin openrpg -- dialogue-check data/dialogue.json
cargo run --bin openrpg -- save-migration-check saves/slot-1.json data/save-migrations.json
cargo run --bin openrpg -- mod-check mods/example/mod.toml 0.1.0
```

`validate` accepts JSON, TOML and YAML content packs. `config-check` validates bootstrap
settings. `inspect-save` checks the save envelope and can read a JSON Pointer from its
snapshot. `simulate-loot` runs deterministic weighted rolls from a JSON table. `rule-trace`
evaluates an expression against an optional JSON object of scalar values and returns each
sub-expression result. `simulate-combat` runs an ordered list of actions against a JSON
fixture containing participants, ability definitions, optional status definitions and
actions in initiative order. `quest-check` validates a JSON array of quest definitions,
including objective and quest prerequisite graphs. `dialogue-check` validates a dialogue
graph and rejects unreachable nodes. `save-migration-check` checks that a save envelope
has a contiguous one-version-at-a-time path in a migration manifest; it checks migration
metadata only, while registered application callbacks perform the actual data transforms.
`mod-check` validates a TOML mod manifest against the supplied engine version.

The combat fixture uses participant records with id, team, initiative, optional
player_controlled, optional health: { maximum, current }, optional resources keyed
by resource ID with { maximum, current }, and optional serialized status collections.
Ability definitions use the serialized AbilityDefinition shape. Each action contains
actor, ability_id, and an optional targets array. Actions must follow the session's
initiative order. The simulator returns final participant state, combat events and action
traces as JSON.

Example combat fixture:

```json
{
  "participants": [
    { "id": "hero", "team": "party", "initiative": 10, "health": { "maximum": 100, "current": 100 } },
    { "id": "goblin", "team": "enemy", "initiative": 5, "health": { "maximum": 20, "current": 20 } }
  ],
  "abilities": [
    {
      "id": "slash",
      "ability_type": "Attack",
      "cost": { "resources": {} },
      "cooldown_turns": 0,
      "charges": null,
      "targeting": { "count": "Single", "relation": "Enemy", "min_targets": 1, "max_targets": 1 },
      "effects": [{ "Damage": { "amount": 25, "damage_type": "physical" } }],
      "tags": []
    }
  ],
  "actions": [{ "actor": "hero", "ability_id": "slash", "targets": ["goblin"] }]
}
```

The migration manifest contains a target_version and a migrations array. Each step
contains a unique id, from_version, and to_version; every step must advance exactly
one schema version and the manifest must cover the save's entire path to the target.

```json
{
  "target_version": 3,
  "migrations": [
    { "id": "v1_to_v2", "from_version": 1, "to_version": 2 },
    { "id": "v2_to_v3", "from_version": 2, "to_version": 3 }
  ]
}
```

## Content validation

`validate_content(&[ContentEntry])` returns stable, machine-readable diagnostics. The
core checks that kinds are non-empty, IDs are namespaced, data is an object, and an
optional `data.references` array contains strings that resolve to IDs in the same
input set. Domain-specific schemas (item fields, quest graphs, dialogue nodes, etc.)
belong in their owning modules and are not guessed by this generic pass.

```rust
use openrpg_core::{ContentEntry, tooling::validate_content};
use serde_json::json;

let content = vec![ContentEntry::new(
    "item",
    "mygame:iron_sword",
    json!({ "references": ["mygame:steel"] }),
)];
let diagnostics = validate_content(&content);
assert!(diagnostics.iter().any(|d| d.code == "CONTENT_REFERENCE_MISSING"));
```

## Inspecting state and event history

`StateInspector` accepts a live `StateSnapshot` or serialized snapshot JSON. `summary`
provides basic counts, and `get` reads a JSON Pointer. It intentionally treats snapshot
contents as read-only data. `EventLog` stores events in append order, rejects duplicate
event IDs, filters by event type or minimum tick, and exports pretty JSON.

The engine also supports `subscribe_event` and `unsubscribe_event` for in-process event
listeners. Listeners run in registration order after a command succeeds. Custom content
validators can be registered with `content_types_mut().register(kind, validator)`; pack
loading remains atomic when any entry fails its registered validator.

Scoped world values use `WorldScope::{Global, Entity, Region, Faction}` and typed
`WorldValue` variants. `set_scoped_world_value` emits a state patch and
`world.stateChanged` event only when the value changes. Call `set_world_history_enabled`
to retain a serialized change history.

```rust
use openrpg_core::{EngineConfig, OpenRpgCore, tooling::{EventLog, StateInspector}};

let engine = OpenRpgCore::new(EngineConfig::default());
let inspector = StateInspector::from_snapshot(&engine.snapshot()?)?;
println!("{} entities", inspector.summary().entity_count);
let mut log = EventLog::default();
// Append events returned by commands/ticks, then inspect or export `log`.
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Loot simulation

`LootTable::simulate(rolls, seed)` runs one weighted selection per roll and returns
counts keyed by namespaced item ID. A fixed table and seed always produce the same
result. Zero-weight entries are permitted, while empty tables, invalid IDs, all-zero
weights, and weight overflow are rejected.

```rust
use openrpg_core::tooling::{LootEntry, LootTable};

let table = LootTable { entries: vec![
    LootEntry { id: "mygame:potion".into(), weight: 80 },
    LootEntry { id: "mygame:relic".into(), weight: 20 },
]};
let report = table.simulate(10_000, 1234)?;
println!("{:?}", report.counts);
# Ok::<(), Box<dyn std::error::Error>>(())
```

This library simulator is a simple single-drop table. The separate `openrpg_core::loot`
system supports nested tables, groups, quantity ranges and rarity tiers.

## Accessibility data

`AccessibilityMetadata` is a presentation-neutral payload shape for announcement and
detail localization keys, priority, and interrupt intent. Frontends decide how to map
these hints to screen readers, focus, and visual feedback. `StructuredError` similarly
provides serializable `code`, `message`, and optional `path` fields for actionable UI
feedback. These types do not change the existing `EngineError` contract yet.

## Current scope

Implemented now: generic content diagnostics, snapshot JSON inspection, an in-memory
event log, seeded weighted loot simulation, accessibility/error metadata, save migrations,
rule expression traces, combat simulation, quest/dialogue graph validation, and migration
manifest checks. A graphical trace viewer, persistent event-log storage, property/fuzz
tests, and multiplayer test harnesses remain future work.
