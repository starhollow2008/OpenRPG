# OpenRPG

A modular, extensible backend framework for RPG mechanics.

See `openrpg-spec.md` for full specification.

## Current Status

OpenRPG now has a deterministic Rust core with validated components and custom content types, transactional commands, entity queries, scoped world state, event subscriptions, patches, input requests, snapshots, and serializable RNG state. The core also includes stats, inventory and containers, equipment, abilities, effects, statuses, turn-based combat, progression, quests, dialogue, factions, economy, encounters, loot, content validation, mod manifests, localization, save migrations, formula evaluation, extension hooks, and developer tooling.

## Build and Test

Build and verify the workspace with Cargo:

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo build --workspace --release
cargo run --bin openrpg -- help
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

[Blaze](https://github.com/indexable-inc/blaze) is being evaluated as an incremental build tool. Current releases do not publish a Linux x86-64 binary, and the last x86-64 release we tested failed while launching dependency build scripts on Ubuntu 26.04. Cargo is the verified build and test path for now.

## Baseplate Debug World

OpenRPG keeps a baseplate debug world for tested backend/frontend integration snippets. See `docs/baseplate/openrpg-core-debug-world.md` and run:

```bash
cargo run --example baseplate_debug_world
```
