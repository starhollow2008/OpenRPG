# Optional package design brief (#14)

Status: proposal; no package implementation is authorized by this brief.

This brief scopes the four future integration surfaces requested by [issue #14](https://github.com/starhollow2008/OpenRPG/issues/14). The core remains the source of command, state, event, patch, content, and deterministic RNG contracts. These packages consume those contracts and stay opt-in.

## Dependency order

```text
openrpg-core stable API and schemas
  ├─ openrpg-script
  ├─ openrpg-world ── optional openrpg-quests / openrpg-encounters
  ├─ openrpg-net ──── optional openrpg-combat
  └─ language bindings (one at a time, against a stable API)
```

Issue dependencies #1 and #13 are prerequisites. Script, world, and networking are Phase 8 / P2 exploration after the core and package boundaries stabilize. Bindings should follow a real consumer and stable serialization contract. No package should make core depend on an optional package.

## `openrpg-script`

**Responsibility.** Designer-authored event handlers, quest/dialogue consequences, timed actions, custom conditions, and explicit entity mutations. It is not a replacement for the bounded formula evaluator or trusted Rust extension hooks.

**Current foundation.** `rules.rs` already parses a bounded expression grammar (source, token, node, and nesting limits), evaluates scalar values, rejects non-finite numeric results, and emits expression traces. Registered formula functions are host closures and therefore trusted code.

**Options.** Keep extending the current DSL (smallest attack surface, deterministic semantics, limited authoring power); define a purpose-built ORS bytecode/DSL (more expressive while retaining a closed capability model, but requires language/runtime/tooling work); or embed Rhai (mature embeddable scripting and custom host API, but a larger runtime surface and determinism must be constrained explicitly). Rhai is a candidate, not a decision. Lua is another option mentioned by the spec, but would need the same isolation proof.

**Recommendation.** Keep formulas and predicates in the existing DSL. Prototype ORS against a small set of real quest/dialogue workflows before choosing an embedded runtime. Compare authoring ergonomics, deterministic replay, serialized VM state, runtime size, error traces, and worst-case execution. Do not add a general script runtime until these workflows cannot be expressed cleanly in the current model.

**Proposed API boundary.** A script package accepts an immutable `ScriptContext` snapshot and a `ScriptProgram`; it returns a bounded `ScriptOutcome` containing ordered, typed intents such as `EmitEvent`, `SetWorldValue`, or `SubmitCommand`, plus trace and structured error data. The core validates and applies intents through its normal command path. A script cannot borrow mutable engine internals or commit state directly. Program identity/version and any persistent VM state must be serializable if replay/save support is claimed.

**Security and determinism.** Default capabilities are data reads from an explicit context and emission of allowlisted intents. No ambient filesystem, network, process, clock, environment, reflection into host objects, or arbitrary native calls. Host functions must be registered by trusted code, named/versioned, pure or explicitly command-producing, and deterministic. Enforce instruction/fuel, recursion, memory, collection, string, output-count, and wall-clock watchdog limits; deterministic acceptance must be based on fuel/instruction counts, not wall time. Bound input/output sizes and reject non-finite values. Script effects are ordered, validated, and traced. Untrusted mods may supply data/scripts only within this sandbox; native plugins remain trusted-code execution.

**Acceptance.** Demonstrate replay-identical outcomes for fixed program/content/context/seed; prove resource exhaustion returns a structured error without partial state mutation; show capability denial for filesystem/network access; serialize/restore any supported VM state; and expose source/program identity plus ordered intent trace.

## `openrpg-world`

**Responsibility.** Spatial topology and placement: areas, region connectivity, coordinates, spatial queries, procedural map/dungeon generation, encounter placement, and hooks that associate quest objectives with locations. It does not render maps, simulate physics/collision, or replace core world facts.

**Boundary with current `world.rs`.** `WorldState` stores typed values addressed by `WorldScope::{Global, Entity, Region, Faction}` and a key, with optional change history. A `Region` scope is a namespace for facts; it is not a geometric region, coordinate system, area graph, or spatial index. Keep these concepts distinct. A world package may store stable area/region IDs and reference them from facts, but geometry/topology belongs to `openrpg-world`.

**Proposed contracts.** Define versioned, serializable `WorldDefinition`, `AreaId`, `Area`, `Coordinate`, `AreaLink`, and `Placement` types. An area graph has stable namespaced IDs and explicitly directed or undirected links with typed traversal metadata. Coordinates declare their dimensionality, units, origin, axis orientation, and coordinate frame; never infer units or mix frames. Grid/tile and continuous coordinates should be separate tagged variants. Spatial queries are read-only and deterministic, with explicit shape, frame, boundary inclusion, and stable result ordering (distance then ID, for example). Procedural generation takes a versioned algorithm identifier, canonical input parameters, and an explicit RNG seed/stream; it returns serializable output and generation metadata. Rendering, collision, navmesh, and physics remain host responsibilities.

**Dependencies.** Hard dependency on stable core IDs, serialization, content validation, and deterministic RNG. Quest and encounter integrations are optional adapters. Procedural generation should not become a hidden source of RNG consumption in unrelated core systems; use a named/derived stream or explicit RNG state contract.

**Acceptance.** Two runs with identical versioned inputs and seed produce byte-equivalent canonical output; invalid frames/units/links fail validation; query boundary and ordering semantics have fixtures; region facts remain independent of spatial topology; and the package works headlessly without rendering dependencies.

## `openrpg-net`

**Responsibility.** Transport-independent multiplayer protocol helpers: authoritative command submission, validation, patch/event replication, replay metadata, deterministic sync checks, prediction/rollback hooks, and session/lobby integration points. It does not own sockets, matchmaking services, identity providers, or a required wire protocol.

**Authority model.** The server owns canonical content/version, RNG state, tick progression, command acceptance, and committed state. Clients submit intent commands with session/player identity, sequence number, observed tick/revision, and idempotency key. The server authenticates and authorizes the actor, validates command schema and ownership, applies rate/size limits, then executes through the ordinary core command pipeline. Only server-committed results become canonical events/patches. A client prediction is provisional and must be replaceable by an authoritative snapshot/patch stream.

**Replication and replay.** Every accepted command should be associated with an ordered server sequence, tick, content/schema fingerprint, RNG state or reproducible seed-stream position, and resulting patches/events. Clients detect gaps and request a snapshot plus subsequent ordered deltas. Replay guarantees apply only when core, package versions, content, command ordering, RNG algorithm/state, and trusted resolver/plugin versions match. The protocol must state whether replay is exact within one build/platform or cross-platform; do not promise cross-platform floating-point equivalence without a numeric policy and tests.

**Rollback.** Defer rollback implementation until deterministic snapshots, command logs, and replay are proven. Define checkpoint interval, retained history window, late-command policy, side-effect suppression/reconciliation, and resimulation boundary before enabling it. External side effects (analytics, notifications, persistence, network sends) must not be repeated during speculative replay. Transport can be selected after message ordering, acknowledgement, reconnect, and payload contracts are stable.

**Security boundary.** Treat every client field as untrusted. Never accept client-authored state patches, events, RNG state, authority claims, or resolver code as canonical. Enforce per-session actor ownership, command allowlists, payload bounds, sequence/replay protection, authorization, and server-side validation. Serialization must reject unsupported/oversized payloads. TLS/authentication and transport-level denial-of-service controls belong to the selected host transport but are required for deployment.

**Acceptance.** Two headless servers given the same canonical command stream produce the same declared deterministic result; client-supplied state mutation is rejected; duplicate/out-of-order commands have specified idempotent/rejection behavior; patch-gap recovery returns a consistent snapshot; and prediction is visibly provisional until server confirmation.

## Official language bindings

The spec names TypeScript/JavaScript, Python, and GDScript. No concrete integration target is recorded in this issue or repository, so a first binding cannot yet be chosen responsibly. Rust is the reference implementation direction. Prioritize **TypeScript first only if** a browser/Node consumer is selected; **GDScript first only if** a Godot integration is selected; **Python first only if** a Python tooling/automation consumer is selected. Otherwise defer the choice.

Before a binding, freeze a versioned language-neutral wire schema for IDs, commands, results, errors, events, patches, snapshots, content diagnostics, and numeric values. Bindings should be thin adapters over the same Rust engine (likely generated or maintained FFI/WASM surfaces), not independent reimplementations of mechanics. Define ownership/lifetimes, async boundaries, error mapping, and supported platforms. JSON is a practical initial interchange format, but numeric precision, map ordering, null/optional semantics, and schema evolution must be explicit. Determinism is guaranteed by the Rust engine result; do not claim that arbitrary host-language arithmetic or callbacks are deterministic. Only serializable data crosses the boundary; host callbacks must enter through explicitly trusted extension registration.

**Acceptance.** Pick a named consumer and demonstrate a real end-to-end command/query/save workflow; run shared serialization fixtures across Rust and the binding; verify stable error/event/patch shapes and version negotiation; and prove that the binding does not duplicate rule resolution.

## Deferred decisions

- Script language/runtime and bytecode format; exact fuel and memory budgets; whether scripts can suspend across ticks.
- Spatial coordinate units/frames, grid versus continuous support, graph traversal cost model, and generation algorithm catalogue.
- Numeric determinism policy across architectures; network protocol, transport, authentication integration, tick authority, rollback window, and persistence model.
- First binding, FFI/WASM mechanism, package publication/version policy, and supported runtime matrix.

These are implementation gates, not reasons to expand the mandatory core before a consumer and acceptance fixtures exist.
