# ADR 0001: Engine lifecycle and runtime contracts

- Status: Accepted for the 0.x implementation
- Date: 2026-12-09
- Scope: OpenRPG Rust reference engine, lifecycle, transactions, timing, state and package boundaries

## Context

The prototype has useful domain value APIs, but module registration, command mutation, extension execution, ticking and save ownership do not yet share one runtime contract. These decisions are prerequisites for integrating domain systems without making their behavior dependent on call order or host frame timing.

## Decisions

### Reference implementation and package boundary

Rust remains the reference implementation. The first cohesive MVP stays in one Cargo workspace crate with explicit module registration and selectable domain modules. This keeps the public ownership and serialization contracts stable while the domain APIs are integrated. The intended 1.0 architecture remains a mandatory core plus independently selectable packages; extraction happens after module dependencies and public APIs are stable. Separate packages are not required to prove the first MVP.

### Module registration and boot

Modules are trusted game code registered statically by the host. A module descriptor declares its ID, semantic version, required dependencies, optional dependencies and a registration callback. Boot validates the complete dependency graph and compatibility constraints before invoking callbacks in deterministic topological order, with module ID as the tie-breaker. Missing required dependencies, duplicate IDs, cycles, incompatible versions or duplicate registrations fail boot. Optional dependencies are available only when present and compatible. Registration is staged so failed boot leaves the engine unbooted and its live registries unchanged. Successful boot freezes registration. Dynamic library loading is out of scope; any future dynamic plugin loader must be an explicit trusted-code feature.

### Commands, transactions and events

Commands are the only runtime mutation entry point. Setup APIs are available before boot; runtime handlers receive a transaction-scoped context. The transaction owns every mutable engine state surface exposed to handlers, including entity/component data, world facts, registered system state, deterministic RNG and pending output queues. A command either commits all of these changes or restores the complete pre-command state. Event IDs are allocated inside the transaction. Events are dispatched exactly once, in command emission order, after commit. Listener panics are isolated and reported as diagnostics after commit; listeners cannot roll back committed state or re-enter command execution synchronously. A listener may enqueue a later command.

### Queries and extensions

Queries are registered by stable ID and receive immutable state access. They cannot mutate state or consume RNG. Query results are deterministic for a fixed snapshot and input. The command pipeline order is: validate command shape, run pre-command interceptors, run middleware in registration order around the terminal handler, execute registered resolvers when requested by domain code, run observational hooks at their declared lifecycle points, then commit and dispatch events. Interceptors may deny before mutation. Middleware, resolvers and hooks have deterministic registration/priority ordering; failures abort the transaction when they run before commit. Observational post-commit hooks cannot change the committed result.

### Patches and command results

Patches use JSON Pointer paths and Add, Remove, Replace, Increment and Decrement operations. Applying a sequence is atomic: malformed paths, invalid operations or failed preconditions leave the target unchanged. Increment and Decrement require numeric values. Patch application validates optional previous values when supplied. Command results may include committed patches/events and optional snapshot and structured trace payloads. Patches describe committed state changes; they are not an independent mutation channel.

### Fixed-step timing and queued work

The default simulation step is 16 ms, matching the existing bootstrap default. `tick(delta_ms)` accumulates host elapsed time and executes zero or more fixed steps; it never advances simulation by a variable-sized step. Catch-up is capped at five steps per call, with remaining accumulated time retained for the next call. A paused engine does not consume accumulated time or execute scheduled work. Queued commands are drained at the start of each fixed step in FIFO order. Tick handlers run by module dependency order, then registration order, after queued commands. Delayed work and timed statuses use the same logical tick clock. Counter exhaustion is an explicit error and never wraps. Turn-based combat remains the MVP mode and advances turn-scoped durations only at documented action/turn boundaries; real-time modes use the fixed-step scheduler.

### Determinism and combat timing

All random decisions use the engine-owned seeded RNG. Iteration that can affect outcomes uses stable IDs or ordered collections. For Active Time Battle, gauges advance by fixed simulation step; ready actors are ordered by descending gauge, then ascending stable participant ID. A single actor resolves at a time. Excess gauge carries forward, and simultaneous readiness is resolved in that stable order. No wall-clock time, thread scheduling or floating-point map iteration may affect outcomes.

### Content formats, rules and trust

JSON, TOML and YAML remain supported for the initial content/configuration surface. The bounded formula language remains the only built-in rule execution mechanism; a general scripting runtime is deferred to the optional `openrpg-script` package and must have explicit capability and execution limits. Data-only content and mods are untrusted input and are validated with bounded file/collection sizes before boot. Rust module callbacks are trusted code. Content schemas remain versioned independently from the Rust API and become stable only with the 1.0 compatibility policy.

### Saves and event history

The initial durable save format stores validated snapshots, not a required append-only event journal. Engine-owned in-memory event history and deterministic export are diagnostic/replay inputs; durable event-log persistence remains deferred until storage, retention and migration requirements are defined. A snapshot contains the state required to continue deterministically, including RNG algorithm/state metadata and every registered system's versioned payload. Partial snapshots name registered systems explicitly and preserve omitted systems on restore. Restore validates a complete candidate before atomically replacing live state.

### World and future packages

Core world state contains global/entity/region/faction scoped facts and abstract position/target references needed by core mechanics. Spatial coordinates, area graphs, pathfinding and procedural generation belong in `openrpg-world`. Networking transport and authority/replication policy belong in `openrpg-net`; the core guarantees deterministic local command execution and replay inputs but does not promise rollback networking until the network package defines it.

### Bindings and compatibility

No official language binding is selected before a real consumer exists. TypeScript, Python and GDScript remain candidates. Public engine/module APIs, content schemas, save schemas, plugin APIs and CLI are versioned separately. Patch releases preserve compatibility; minor releases add backward-compatible capabilities; major releases may break APIs or schemas and require migration guidance. Save migrations advance one schema version at a time and are validated before application.

## Public lifecycle example

```rust
let mut engine = OpenRpgCore::new(EngineConfig::default().with_seed(42));
engine.register_module(
    ModuleDescriptor::new("game:doors", "1.0.0").on_register(|registrar| {
        registrar.commands_mut().register("game:open_door", |ctx, _| {
            ctx.set_world_value("game:gate.open", json!(true));
            ctx.emit("game:door_opened", json!({"door":"game:gate"}))?;
            Ok(CommandOutcome)
        })?;
        registrar.queries_mut().register("game:door_state", |ctx, _| {
            Ok(ctx.world_value("game:gate.open").cloned().unwrap_or(json!(false)))
        })?;
        Ok(())
    }),
)?;
engine.boot()?;

let result = engine.execute(Command::new("game:open_door", json!({})))?;
let door_open = engine.query("game:door_state", &json!({}))?;
let tick = engine.tick(16)?; // advances one 16 ms simulation step
let snapshot = engine.snapshot()?;
```

## Consequences

- Engine-owned state and the transaction boundary must be established before domain commands are considered integrated.
- The tick scheduler is independent of host frame partitioning and can be replayed from elapsed fixed steps and command logs.
- The first MVP can ship as one Rust crate while retaining the path to independently selectable packages.
- Event diagnostics can be delivered before choosing a durable event journal format.
- Spatial, network, scripting and official binding work can proceed later without expanding the mandatory core trust boundary.

## Deferred decisions

The exact stable content schema and first official binding require a concrete 1.0 consumer. Durable event-log persistence requires product-level retention and storage requirements. Dynamic trusted-code loading remains unsupported unless a later ADR defines its deployment and security model.
