# OpenRPG implementation roadmap

**Assessment date:** 2026-12-09

**Specification:** [`openrpg-spec.md`](../../openrpg-spec.md), version `0.3.0-draft` (Pre-RFC)

**Assessed revision:** `1617e98` (`feat(core): implement RPG mechanics foundation`)
**Scope:** Repository and specification assessment, technical research, sequencing and issue planning. No product implementation or runtime verification was performed.

## Executive summary

OpenRPG has a substantial Rust mechanics prototype. The single `openrpg-core` crate contains entity/component storage, content parsing, stats/resources, inventory, equipment, abilities/effects/statuses, turn-based combat, progression, quests, dialogue, world facts, factions, economy, encounters, loot, formula evaluation, extension registries, mod manifest checks, localization, save helpers and a CLI. The repository has 36 Rust source files, six integration-test files and 109 `#[test]` attributes.

The main gap is integration. Most domain systems are standalone value APIs. The engine does not yet own their runtime state or expose them through a common command/query/event/patch lifecycle. `tick()` only increments the logical tick and drains pending output. Engine snapshots omit domain-system state. The extension registries are exposed but not wired into normal command execution. These gaps prevent the current prototype from meeting the specification's MVP promise of a cohesive, serializable and deterministic mechanics engine.

The recommended sequence is to define the engine contracts, integrate the existing systems into engine-owned state and transactions, implement deterministic scheduling, complete save/restore, and then establish package boundaries and release-quality validation. The planned scripting, spatial world and networking packages remain later opt-in work, as the specification itself describes them.

## Repository baseline

| Area | Observed state |
| --- | --- |
| Git | Clean working tree; `main` at `1617e98`, matching `origin/main` |
| Workspace | Rust 2024; one workspace member, `crates/openrpg-core` |
| Source | 36 Rust source files; domain modules are exported from `src/lib.rs` |
| Tests | Six integration-test files and 109 `#[test]` attributes across source and tests |
| Tooling | CLI for content/config validation, save inspection, loot/combat simulation, rule traces, quest/dialogue checks, migration manifest checks and mod checks |
| CI/release | No `.github` directory or checked-in CI/release workflow |
| GitHub | `starhollow2008/OpenRPG`; at assessment start there were no existing issues or pull requests. This workflow created issues #1–#20; no pull request was created. Existing standard labels were reused. |
| Package metadata | Workspace `repository` currently points to `https://github.com/vyroxat/OpenRPG`, while the configured Git remote is `starhollow2008/OpenRPG` |

The repository recommends Cargo checks, tests, release build, formatting and Clippy in `README.md` and `docs/tooling.md`. This assessment did not run those commands. The research worker environment did not have `cargo` available on `PATH`; no build or test result is claimed here.

## Requirement status matrix

Status meanings: **Complete** means the requirement is supported by a concrete implementation at the specified scope. **Partial** means a useful subset exists, but an explicit contract or integration requirement remains. **Missing** means no implementation was found. **Planned** means the specification explicitly defers it to a future optional package. **Aligned** means the implementation respects a non-goal or target-audience boundary that does not require a runtime feature. **Clarify** means the specification leaves a product or compatibility decision open.

| Spec section | Requirement area | Status | Evidence and remaining work |
| --- | --- | --- | --- |
| §§1–3, 6 | Product goals and headless architecture | Partial | The Rust core is headless and has no renderer/frontend dependencies. Its integration surface, modularity, determinism and inspectable state do not yet meet the full product promise. |
| §4 | Non-goals | Aligned | The repository does not attempt rendering, audio, input, physics, packaging, a required frontend/game engine or a required networking transport. |
| §5 | Target users | Aligned | The headless backend is suitable for the listed developer/designer/tool/server/mod audiences, but there are no official bindings or dedicated designer-facing editors yet. |
| §7 | Rust reference direction and bindings | Partial | Cargo workspace and Rust 2024 crate establish the reference implementation. Official TypeScript, Python and GDScript bindings are absent and their priority remains open. |
| §8 | Mandatory core plus opt-in packages | Partial | Only `openrpg-core` exists; all domain modules are compiled into it. No independent opt-in crates or package-level version boundaries exist. |
| §9 | Module registration lifecycle | Partial | `ModuleDescriptor` and dependency sorting exist (`module.rs`, `engine.rs::boot`); no module registration callback, module-owned system registration, module version compatibility checks, migration registration or debug trace provider registration. The missing registrar capabilities are specified in #2. |
| §10 | Content, rules, state and integration layers | Partial | Data types exist across modules, but the integration layer does not consistently own or expose domain state and behavior. |
| §11 | Fixed/variable tick model and scheduled work | Partial | `engine.rs::tick` increments a counter and drains queues. No fixed-step accumulator, queued command processing, tick handlers, status/cooldown scheduling, delayed effects or ATB timing. `tick_rate_ms` is parsed but not applied by the engine. |
| §12.1–12.2 | Commands and structured results | Partial | Generic command handlers, metadata, events, patches and errors exist. Built-in domain commands are not registered; failures only roll back the limited state currently exposed by `CommandContext`. `CommandSuccess` returns events/patches but not the optional snapshot/trace payload described by the spec. |
| §12.3 | Event bus | Partial | In-process subscriptions and event records exist. Domain events are often kept inside standalone subsystem results instead of flowing through one engine event lifecycle. |
| §§12.4, 37 | Interceptors, hooks, resolvers and middleware | Partial | Interceptors support pre-command allow/deny. Hook, resolver and middleware registries exist, but `OpenRpgCore::execute` does not invoke them; event/outcome interception and trace integration remain incomplete. |
| §12.5 | State patches | Partial | `PatchOp` includes add/remove/replace/increment/decrement, but the public `StatePatch` constructors and current mutation paths only produce add/remove/replace. There is no patch application/replay API; compatibility with an external patch standard is undecided. |
| §12.6 | Read-only query API | Partial | Direct registry getters exist. There is no consistent engine-owned query facade for the listed stats, inventory, abilities, quests, dialogue and vendor queries. |
| §13 | Entity/component model | Partial | Entity registry, tags, metadata and a custom component-schema API exist, but `ComponentRegistry` is empty by default and none of the 15 built-in component families are registered. Position and AIBehavior components are absent; several other families live only as standalone domain structs. |
| §14 | Stats and resources | Partial | `StatBlock` supports base values, flat/percentage modifiers and bounds, with resource primitives. Categorical stat values, modifier priorities/configurable stacking, source tracking, tags/scaling groups and derived formula integration remain incomplete. |
| §15 | Progression | Partial | XP/level and skill-tree/perk primitives exist. Skill-use, milestone, class/multiclass/classless and reputation/story-gated progression models are not comprehensively represented or integrated; #7 explicitly covers each model. |
| §16 | Inventory | Partial | Templates, instances, stacks, containers, limits, ownership, binding and transfer/consumption primitives exist. Engine command/query integration and save coverage are missing. |
| §17 | Equipment | Partial | Slots/groups, requirements, modifiers, passives, sets and durability exist. Engine integration and save coverage are missing. |
| §§18–19 | Abilities, effects and statuses | Partial | Costs, cooldowns, targeting, effect resolution and status duration/stack/tick/immunity/periodic primitives exist. Charges, conditions, scaling/tags and engine integration remain incomplete; summon, forced movement, item creation/destruction, quest/world/dialogue effects, availability/interrupt rules, dispel/resistance and explicit expiration events are tracked in #6. |
| §20 | Combat | Partial | Standalone deterministic turn-based `CombatSession` exists. Default hit/miss/crit/block/dodge, AI selection, rewards and combat traces need integration in #6. Active Time Battle, real-time with pause, real-time discrete action resolution, tactical grid and theater-of-the-mind modes remain; party and one-on-one configurations and mode-specific resolver contracts are tracked in #20. |
| §21 | Quests | Partial | Quest definitions, objective graphs, prerequisites, progress, event matching, failure and outcome selection exist. Timed expiry, complete support for all nine listed objective types, item/XP reward execution and automatic engine event/transaction integration remain; tracked in #7. |
| §22 | Dialogue | Partial | Validated graphs, sessions, fact/flag/variable/reputation/quest/history conditions, consequences and history exist. Consequences are returned as data for the host to apply; deterministic skill checks, engine command integration and complete localization flow remain. Tracked in #8. |
| §23 | World state | Partial | Flat flags and scoped global/entity/region/faction values with history, patches and events exist. Timed world events and scheduler integration remain. |
| §24 | Factions and reputation | Partial | Definitions, membership, reputation and relationship primitives exist. Event-driven updates and integration with dialogue, vendor pricing and combat need wiring through #8 and #9. |
| §25 | Economy and vendors | Partial | Multiple currencies, balances, price modifiers, vendor state, trade and restock primitives exist. Engine transaction, tick scheduling, event/save integration, reputation discounts and a deterministic barter/price resolver hook remain; tracked in #9. |
| §26 | Encounters | Partial | Definitions, spawn groups, scaling, conditions and completion state exist. All seven encounter types, failure handling and integration with combat, quests, loot and world state remain; tracked in #9. |
| §27 | Loot | Partial | Weighted tables, conditions, quantity ranges, rarity, unique-item rules, context-aware seeded generation and simulation exist in the domain module. The existing CLI has a basic weighted-roll distribution simulator; engine reward integration and a Milestone 7 CLI path over domain loot tables are tracked in #9. Full domain-feature CLI coverage is a later Milestone 8 expansion in #18. |
| §28 | Scripting package | Planned | Bounded formula/condition expression evaluation exists. The optional `openrpg-script` package and designer-authored action runtime do not exist. |
| §29 | Spatial world package | Planned | `world.rs` stores scoped facts; it is not the planned area graph/spatial query/procedural generation package. |
| §30 | Networking package | Planned | No networking crate or multiplayer transport exists. The spec defers it until deterministic single-process simulation is proven. |
| §31 | Save/load | Partial | JSON snapshots, save envelopes, a generic `PartialSnapshot` helper and migration callbacks exist. `StateSnapshot` omits all domain-system state and `restore_snapshot` restores only core registries; engine-integrated per-system partial selection, restore validation and atomicity need completion. Tracked in #11. |
| §32 | Bootstrap configuration | Partial | JSON/TOML/YAML config parsing and code-native `BootstrapConfig` construction exist. Validation is basic; settings do not bootstrap modules, apply RNG seed/tick rate, load content roots or configure strict/localization behavior. Tracked in #10. |
| §33 | Content model and formats | Partial | JSON/TOML/YAML content-pack parsing and code-native `ContentEntry`/`ContentPack` constructors exist. Filesystem root loading, normalized domain schemas and atomic multi-pack resolution remain. Tracked in #10. |
| §34 | Namespaced IDs | Partial | Namespaced ID parsing and duplicate checks exist. Reserved `core:` ownership and complete mod namespace/override rules need enforcement at final content resolution. |
| §35 | Content validation | Partial | Shape, ID, references, selected graph checks and opt-in validators exist. Strict unknown tags/stats/resources/damage types, complete domain schemas, cross-pack conflicts and localization validation are not all part of one boot/CLI path. |
| §36 | Rules runtime | Partial | Bounded arithmetic/boolean expression parsing, custom functions and traces exist. Rule priority, general condition context and resolver integration remain incomplete. |
| §37 | Plugin and extension model | Partial | Hooks, resolver and middleware registries exist as standalone APIs. They need defined lifecycle phases, execution wiring, rollback semantics and module registration. Dynamic code loading is not required by the spec and should remain opt-in/trusted. |
| §§38–39 | Public API and frontend integration | Partial | Rust APIs and debug-world snippets exist. The documented end-to-end frontend flow cannot yet be completed through a single engine-owned command/query/state surface; official bindings are absent. |
| §40 | Debugging and tooling | Partial | The content validator, state inspector, combat/quest/dialogue validators, migration checker and a basic weighted-roll loot distribution CLI exist. `EventLog` is only an in-memory helper and has no engine history/CLI viewer; `rule-trace` evaluates formula subexpressions rather than explaining command outcomes. Required event-log and rule-trace viewers are missing. #9 completes the Milestone 7 baseline loot simulator against domain loot tables; #18 expands it to the full domain model and adds Milestone 8 balance/scenario tools. Visual editors, encounter simulator, mod conflict inspector and hot reload are nice-to-have. |
| §41 | Testing strategy | Partial | Unit and integration tests cover core mechanics. Full command-log replay, property/fuzz tests, plugin behavior conformance and multiplayer determinism harnesses are absent. Plugin conformance is assigned to #3; replay, property/fuzz and two-instance authoritative determinism checks are assigned to #12. |
| §42 | Multiplayer readiness | Partial | Seeded RNG, serializable patch types and headless APIs are foundations. The event log is not engine-owned or replayed; durable event-log persistence is an open §52 decision. Complete state serialization, deterministic command replay, authoritative state queries and prediction/authority boundaries are not yet established. Replay/event diagnostics are tracked in #12 and #17; future transport/authority boundaries are scoped in #14. |
| §43 | Modding | Partial | Manifests, basic dependency ordering, namespace checks and conflict declarations exist. There is no complete pack loader/override resolver; version parsing is a small custom subset of SemVer. |
| §44 | Localization | Partial | Catalog and referenced-key validation exist. Configured locale validation is not integrated into content boot/validation, and player-facing errors/content schemas need consistent key coverage. |
| §45 | Accessibility boundaries | Partial | Presentation-neutral `AccessibilityMetadata` and structured errors exist (`tooling.rs`), but metadata is not consistently carried by event, input-request and domain result payloads. The shared payload contract is assigned to #3, with domain propagation through #5–#9. |
| §46 | Security | Partial | Formula evaluation is bounded and no arbitrary script execution exists. External file input limits, full save validation, mod override validation and a clear trust boundary need strengthening. |
| §47 | Versioning | Partial | Crate version is `0.1.0` and save schema version/migration helpers exist, but there is no documented engine/module/content/save/plugin compatibility policy or integrated migration/release process. |
| §48 | MVP | Partial | Most named systems have standalone primitives, but the required integrated deterministic engine, complete saves, CLI validation path and basic integration experience are not yet delivered. |
| §49 | Milestones | Complete | All ten specification milestones are mapped to implementation phases, issues and proposed versions. GitHub milestone objects are not configured because the repository has no existing milestones; tracker metadata is not a specification requirement. |
| §50 | Version roadmap | Partial | This document maps the proposed 0.1–1.0 versions to implementation phases. The repository has not adopted that release plan yet; the current crate version remains `0.1.0`. |
| §51 | Success criteria | Partial | The full criteria are not met: there is no demonstrated end-to-end flow through one command/query/event/patch/save contract, no complete replayable command log, no verified data-only mod-without-fork workflow, and no two distinct consumer RPG examples. The mod workflow is assigned to #10 and distinct consumer examples to #13. |
| §52 | Open design questions | Clarify | Binding priority, file-format guarantees, script timing, event-log persistence, dynamic plugin policy, ATB ordering, stable content schema and future world/network guarantees need explicit decisions. |
| §53 | Initial implementation direction | Partial | The Rust-first headless deterministic nucleus and many standalone mechanics exist. Module registration, domain integration, complete snapshots, content validation and command lifecycle remain unfinished. |

## Key architectural findings

1. **Domain systems are not engine systems yet.** `combat.rs`, `inventory.rs`, `equipment.rs`, `quest.rs`, `dialogue.rs`, `economy.rs` and related modules expose useful types and functions, but `OpenRpgCore` does not own their live state or route their operations through built-in commands and queries.
2. **The command transaction boundary is too narrow.** `CommandContext` exposes the flat world map and output queues. The current rollback in `engine.rs::execute` snapshots those values, not entities, domain state or RNG. This must be resolved before built-in domain commands can promise atomic state transitions.
3. **Ticking is only an output drain.** The current `tick(delta_ms)` does not schedule domain systems. Fixed-step accumulation, deterministic ordering, bounded catch-up and the relationship between host frame time and logical ticks need a defined contract.
4. **Save state does not match live gameplay state.** `StateSnapshot` stores tick/RNG/world/content/entities and pending output, while the specification lists all active domain state. Restore also needs validation before mutation and a candidate-state swap so invalid saves cannot leave a partially restored engine.
5. **Extension APIs are disconnected.** Hook/resolver/middleware registries have their own behavior and tests, but normal engine execution does not invoke them. Define their order and failure semantics as part of the command lifecycle.
6. **Package boundaries are premature to extract.** The spec requires opt-in packages, but splitting the current modules before engine ownership and public contracts settle would duplicate cross-crate churn. Define the registrar/state contracts first, then extract packages with explicit dependency and feature tests.
7. **Content/mod validation is uneven.** Basic parsing and validation are present, but there is no complete boot-time pipeline that resolves multiple packs, applies explicit overrides, validates domain schemas and checks localization before publishing content.

## Parallel research and independent review

- **Specification traceability:** the spec audit decomposed all 53 sections and confirmed that the major runtime requirements are present only as standalone APIs or partial integration. It verified that hook/resolver/middleware registries are not called by engine execution, increment/decrement exist in the `PatchOp` enum but are not emitted by current mutation paths, and the `core:` namespace is not reserved.
- **Architecture assessment:** the architecture audit independently confirmed the single-crate workspace, descriptor-only module boot, drain-only tick, narrow command transaction and snapshots that omit domain state. It recommended stabilizing one engine-owned state and transaction API before package extraction.
- **Technical research:** fixed-step scheduling with bounded catch-up is recommended; Bevy's fixed clock is a useful reference. Keep the existing bounded expression language for formulas and evaluate Rhai only for a later sandboxed script package. Use the standard `semver` crate unless a deliberately narrower mod version syntax is documented. Decide whether to retain custom patches or provide an RFC 6902 adapter; the protocols are not equivalent. Replay full command logs and compare snapshots, events and patches.
- **Reliability/security/performance assessment:** the existing 109 tests (37 integration tests) cover many isolated mechanics. Missing guardrails include CI, replay/property/fuzz testing, multiplayer determinism tests and a benchmark harness. Additional defects to address include unbounded CLI file reads, snapshot/envelope validation bypasses, invalid RNG state silently reseeding, saturating event/subscription IDs and duplicate loot IDs being merged by simulation. Loot generation also rebuilds eligible entries and scans linearly per roll, so benchmark representative workloads before optimizing.
- **Sequencing assessment:** settle runtime contracts first; implement module registration, transactions, queries and tick scheduling; integrate MVP systems in reviewable slices; complete content loading in parallel once contracts are set; finish save/migration coverage after systems are integrated; then harden CI/replay and extract opt-in packages.
- **Independent feasibility review:** confirmed the phase order and found no dependency cycles or duplicate issues. It identified a duplicate command-registration criterion in #12 (removed because #3 owns it), missing ability availability/interrupt acceptance in #6 (added), and an insufficiently visible full loot CLI deliverable in #18 (added to title and scope). It also confirmed that event-log persistence is an open §52 decision, so #17 now requires engine-owned in-memory history and JSON export while #1 records the persistence decision. A final subrequirement pass clarified partial snapshots in #11, code-native config in #10, distinct consumer RPG examples in #13, and the dialogue/faction-to-economy integration order (#8 before #9). The review recommended explicit query purity, duplicate-registration errors, exactly-once event dispatch, listener failure/reentrancy rules, fixed-step partition equivalence and atomic RNG-aware restore; these are reflected in the contracts and acceptance criteria above.
- **Independent coverage review:** identified four issue-level gaps despite the matrix correctly marking them incomplete: §41 multiplayer determinism tests, §41 plugin behavior conformance, §45 propagation of accessibility metadata, and explicit duplicate component-schema rejection. These are now assigned to #12, #3, #3 with domain follow-through in #5–#9, and #2 respectively. The review also confirmed all 15 §13 component families, §12.2 result payloads, §21 timed quests/rewards/skill-check objectives, §22 dialogue skill checks, required §40 viewers, and Milestone 8 tooling are represented.

## Technical recommendations

| Topic | Recommendation | References / rationale |
| --- | --- | --- |
| Tick scheduling | Use an accumulator-based fixed-step clock with a documented catch-up cap and deterministic system ordering. Keep host frame timing separate from simulation steps. | [Bevy fixed clock](https://docs.rs/bevy/latest/bevy/time/struct.Fixed.html) demonstrates zero/one/multiple fixed updates per frame. Avoid opportunistic parallel scheduling until access/order rules are explicit. |
| Engine modules | Introduce a narrow module registration contract and registrar. Validate required/optional dependencies and versions, register systems/commands/queries/validators/serializers in dependency order, then freeze registries after boot. | Preserves current descriptor and dependency-sort foundation while implementing spec §§8–9. |
| Transactions | Execute commands against staged or journaled engine state and commit only after handler and extension phases succeed. Include entity/domain state and RNG in rollback semantics. | Required for spec command failure behavior, deterministic replay and server authority. |
| Extensions | Define explicit before-resolution, before-commit and after-commit phases. Integrate hooks, resolvers, middleware and interceptors with deterministic priority/tie ordering and trace output. | Existing registries provide building blocks; avoid multiple competing extension semantics. |
| State patches | Decide whether OpenRPG owns a custom delta protocol or offers a JSON Patch adapter. Document path semantics and implement application/replay atomically. | [RFC 6902](https://www.rfc-editor.org/rfc/rfc6902.html) is a useful interoperability reference, but its operation set differs from OpenRPG's custom increment/decrement model. |
| Saves | Register per-system serializers and versions; include engine/module/content/RNG algorithm metadata. Validate a complete candidate snapshot and all references before swapping it into the live engine. | Supports full spec §31 and prevents malformed or incompatible saves from partially mutating state. |
| Mod versions | Replace the handwritten SemVer subset with `semver::Version` and `VersionReq`, unless the project explicitly chooses a narrower documented syntax. | [Rust semver crate](https://docs.rs/semver/latest/semver/) handles standard version and requirement semantics. |
| Formula and scripting | Keep the current bounded expression language for formulas and conditions. If a larger optional script package is approved, evaluate Rhai behind an explicit host API with filesystem/network/import/eval capabilities disabled, execution and collection limits set, and deterministic replay tests. | [Rhai](https://docs.rs/rhai/latest/rhai/) and [Engine limits](https://docs.rs/rhai/latest/rhai/struct.Engine.html). Scripting is explicitly later/optional in spec §28. |
| Determinism | Keep ordered state collections and the current explicit RNG algorithm unless benchmarks or requirements justify a change. Version the RNG algorithm in saves and reject invalid state rather than silently reseeding. | Replays need stable algorithm/state semantics across engine versions. |
| Testing | Add full command-log replay comparisons (snapshot, patches and events), failure atomicity tests, migration fixtures, property/fuzz tests for parsers and graphs, then multiplayer determinism tests. | Directly exercises spec §41 and hardens external content/save boundaries. |

## Prioritized implementation phases

Estimates are relative engineering sizes: **S** (a few focused days), **M** (about a week), **L** (multiple weeks), **XL** (multi-week design and implementation). They are planning estimates, not delivery commitments.

### Phase 0 — Settle engine contracts (M)

Decide the canonical engine-owned state model, command/query API, transaction boundary, extension phase order, patch protocol, module registration contract and tick timing semantics. Define which public mutators are setup-only and which participate in command transactions; specify event listener timing, reentrancy and failure behavior. Clarify whether the MVP needs separate Cargo crates or can initially use one crate with opt-in module/feature selection. Record decisions before moving domain modules. Keep the existing Rust-first direction and headless scope.

**Exit criteria:** written contracts cover system state ownership, command atomicity, read-only query registration/purity, event listener timing and failure behavior, patch application/replay, extension order, zero/one/multiple fixed-step updates per host call, pause/catch-up/command ordering, module registration/version checks, serialization hooks and MVP package boundaries.

### Phase 1 — Complete the engine lifecycle (XL)

Implement module registration callbacks and registry freeze; register system serializers, migrations, validators, tick handlers, interceptors and debug trace providers; reject duplicate command and component-schema registrations; add a consistent read-only query surface; make command execution atomic over the state exposed to handlers (including RNG if commands are allowed to consume it); wire hooks/resolvers/middleware/interceptors into explicit phases and cover their ordering/failure semantics with plugin behavior tests; implement patch application/replay; and build deterministic fixed-step scheduling with queued commands and registered tick handlers. Carry typed accessibility metadata through common event, input-request and result contracts. Define event listener panic/reentrancy behavior and preserve exactly-once dispatch after commit.

**Dependencies:** Phase 0.
Basic CI is started in parallel through issue #19.

**Exit criteria:** a module can register a command, read-only query, tick handler, event hook, interceptor, validator, serializer, migration and debug trace provider; boot rejects duplicate/incompatible registrations and freezes registries; all 15 built-in component families have registered schemas and duplicate schema IDs fail; plugin behavior tests prove extension ordering and failure semantics; a failing command leaves all transaction-owned state unchanged; committed events dispatch exactly once; common event/request/result payloads expose accessibility metadata where applicable; fixed-step replay produces the same outputs from the same seed and command log.

### Phase 2 — Integrate the MVP mechanics (XL)

Move the existing standalone domain types behind engine-owned system state and registered commands/queries/events. Prioritize the explicit MVP set in spec §48: stats/resources, inventory/equipment, abilities/effects/statuses, deterministic turn-based combat, progression, quests and world flags. Integrate ability availability checks and interrupt rules with deterministic context and trace output. Keep the deterministic turn-based combat resolver as the first supported mode; treat other combat modes as later extensions unless product scope changes.

**Dependencies:** Phase 1. Domain groups can be implemented in parallel once the shared contract is stable.
**Exit criteria:** representative end-to-end gameplay flows run only through OpenRPG commands and queries; all state changes emit consistent events and patches; domain systems participate in tick scheduling and transactional rollback.

### Phase 3 — Integrate the remaining core domain systems (L)

Bring dialogue, factions/reputation, economy/vendors, encounters and loot into the same engine-owned state and command/query/event lifecycle. Integrate dialogue/faction command flows first (#8), then connect faction reputation to vendor pricing and trade rules in #9. These systems are part of the full specification and Milestone 7, but are outside the explicit MVP list in §48. Preserve their current standalone APIs where useful while adding end-to-end integration.

**Dependencies:** Phases 1–2; #9 follows #8 for faction-aware vendor pricing and combat/encounter consumers.
**Exit criteria:** dialogue consequences, faction changes, vendor transactions, encounter completion and loot rewards produce transactional state changes, events, patches and traces through the public engine API; the Milestone 7 loot simulator runs seeded domain loot tables repeatedly and reports drop distributions.

### Phase 4 — Complete content loading and validation (L)

Build the boot pipeline that reads configured content roots, parses TOML/YAML/JSON packs, validates domain schemas and references, checks localization and resolves mod dependency/override/conflict rules. Add file-size, entry-count and collection limits at untrusted content boundaries. This work can proceed after Phase 0 contracts while domain integration continues.

**Dependencies:** Phase 0; parallel with Phases 1–3 where contracts permit.
**Exit criteria:** invalid content fails before boot with path-specific diagnostics; explicit mod overrides resolve deterministically; configured formats and strict domain validation behave consistently in CLI and runtime.

### Phase 5 — Complete engine-wide saves and migrations (L)

Register per-system serializers and versions; include active domain state and RNG algorithm metadata; support full snapshots and system-selected partial snapshots; validate a complete candidate snapshot and references before swapping it into the live engine. Validate save envelopes at every public deserialization/migration boundary and reject invalid RNG states rather than silently reseeding.

**Dependencies:** Phases 1–4 and the module/state contracts from Phase 0; Phase 4 supplies the content/schema metadata that saves must validate.
**Exit criteria:** every integrated system round-trips in a full snapshot; partial snapshots select only registered systems and preserve omitted systems on restore; invalid or incompatible saves fail without mutating live state; a mid-combat save reload reproduces subsequent events, patches and RNG output.

### Phase 6 — Establish reliability and developer workflow (L–XL)

Basic CI for formatting, Clippy, workspace checks/tests and release builds is tracked separately in issue #19 and starts during Phase 1. Phase 6 first implements the required event-log and rule-trace viewers (#17), then command-log replay, deterministic golden fixtures, property/fuzz tests, a two-instance multiplayer determinism harness and untrusted input hardening (#12), followed by Milestone 8 balance reports, deterministic scenario testing and the full-featured loot simulator CLI (#18). Complete the remaining combat modes from #20 after the turn-based resolver, tick scheduler and shared command contracts are stable. Expand CLI diagnostics and integration documentation. Correct package metadata through independent issue #16. Keep graphical editors, encounter simulation, mod conflict inspection and hot reload in the optional tooling issue (#15).

**Dependencies:** CI issue #19 starts in Phase 1; viewer work depends on the command/query and tick contracts; replay and fuzz coverage build on Phases 1–5 and the event/trace contracts from #17; #18 follows #12 and #17; #20 follows #4 and #6 and also requires the shared transaction/extension contracts from #1 and #3.
**Exit criteria:** required checks run automatically on pull requests; event and rule trace viewers expose committed engine outcomes; scenario and balance reports are deterministic; replay fixtures and two-instance authoritative determinism checks are stable; fuzz/property coverage exercises untrusted parsers and state transitions; the plugin conformance suite established in Phase 1 runs as part of the full reliability suite; representative command/tick and loot benchmarks establish performance baselines; docs demonstrate a complete frontend integration flow.

### Phase 7 — Extract opt-in packages and stabilize 1.0 contracts (L–XL)

After engine APIs settle, extract systems into the spec's optional package boundaries with declared dependencies and independent compatibility tests. Define API/content/save/plugin/CLI version policy, release notes and migration guidance. Decide the first official binding based on a real integration use case. If Phase 0 decides that separate opt-in crates are required for the MVP, move the package skeleton and core/domain boundary work earlier, immediately after the registrar and state contracts are stable.

**Dependencies:** Phases 1–6, including the required diagnostic and Milestone 8 tooling issues #17–#18, remaining specified combat modes #20 and CI issue #19. Optional graphical tooling #15 is not a 1.0 gate.
**Exit criteria:** a consumer can depend on core plus a selected subset of domain packages; unused systems are not mandatory; compatibility and migration promises are documented and tested.

### Phase 8 — Optional advanced packages (XL, staged by product demand)

- **`openrpg-script`:** decide whether the existing expression DSL is sufficient or a larger deterministic sandbox is justified. Evaluate Rhai only with strict capability and execution limits.
- **`openrpg-world`:** define spatial coordinates, area graph and query contracts before procedural generation or placement APIs.
- **`openrpg-net`:** specify authoritative command flow, identity/authority checks, replication, replay and rollback guarantees before selecting a transport.
- **Official bindings:** choose TypeScript, Python or GDScript based on an actual target integration and define cross-language deterministic serialization behavior.

**Dependencies:** stable core, package contracts and deterministic replay from Phases 1–7. These packages are planned by the spec and are not blockers for the first cohesive single-process MVP.

## Mapping to the specification milestones and versions

| Spec milestone | Spec version | Roadmap work |
| --- | --- | --- |
| 1. Core Skeleton | 0.2.0 | Phases 0–1: module lifecycle, entity/component schemas, commands/events/interceptors, tick, RNG and validation foundation; CI guardrails start with issue #19. |
| 2. Content and State | 0.3.0 | Phase 4 and the baseline of Phase 5: content roots/formats/IDs/validation, snapshots, patches and save/load. Complete domain snapshot coverage finishes in Phase 5. |
| 3. Stats, Inventory and Equipment | 0.4.0 | Phase 2, issue #5. |
| 4. Abilities, Effects and Statuses | 0.5.0 | Phase 2, issue #6. |
| 5. Combat | 0.5.0 | Phase 2, issue #6; deterministic turn-based resolver is the first mode. |
| 6. Progression, Quests and World State | 0.6.0 | Phase 2, issue #7. |
| 7. Dialogue, Factions, Economy, Encounters and Loot | 0.7.0 | Phase 3, issues #8–#9; #9 delivers the required baseline loot simulator. |
| 8. Tooling and Migration | 0.8.0 | Phases 5–6, issues #11–#12, #17 and #18; #18 expands the loot CLI and adds balance/scenario tooling; optional graphical tools are issue #15. |
| 9. Plugin and Modding API | 0.9.0 | Phases 1, 4 and 6: issues #2–#3, #10 and #12. |
| 10. Planned Advanced Packages | Post-1.0 exploration | Phase 8, issue #14. |
| Stable core API and schema compatibility | 1.0.0 | Phase 7, issue #13, after the integrated engine and compatibility tests are stable. |

This maps the spec's version proposal onto the implementation sequence. Content validation can progress in parallel with mechanics integration; complete snapshots wait until all runtime systems have registered their state.

## Issue index

Issues are created in `starhollow2008/OpenRPG`. The issue bodies include specification references, evidence, scope, acceptance criteria, phase/estimate and dependency links. Existing labels are reused; no new labels or milestones were created.

| Work package | Priority | Phase | Issue |
| --- | --- | --- | --- |
| Engine contracts and architecture decisions | P0 | 0 | [#1](https://github.com/starhollow2008/OpenRPG/issues/1) |
| Module lifecycle, registrar and registry freeze | P0 | 1 | [#2](https://github.com/starhollow2008/OpenRPG/issues/2) |
| Atomic command execution, query API and extension wiring | P0 | 1 | [#3](https://github.com/starhollow2008/OpenRPG/issues/3) |
| Deterministic tick scheduler and queued work | P0 | 1 | [#4](https://github.com/starhollow2008/OpenRPG/issues/4) |
| Integrate stats, inventory and equipment | P1 | 2 | [#5](https://github.com/starhollow2008/OpenRPG/issues/5) |
| Integrate abilities, effects, statuses and combat | P1 | 2 | [#6](https://github.com/starhollow2008/OpenRPG/issues/6) |
| Integrate progression, quests and world flags | P1 | 2 | [#7](https://github.com/starhollow2008/OpenRPG/issues/7) |
| Integrate dialogue and faction reputation | P2 | 3 | [#8](https://github.com/starhollow2008/OpenRPG/issues/8) |
| Integrate economy, encounters and loot | P2 | 3 | [#9](https://github.com/starhollow2008/OpenRPG/issues/9) |
| Implement remaining combat modes and resolver strategies | P2 | 6 | [#20](https://github.com/starhollow2008/OpenRPG/issues/20) |
| Content boot pipeline, strict validation and mod resolution | P1 | 4 | [#10](https://github.com/starhollow2008/OpenRPG/issues/10) |
| Engine-wide saves, validation and migrations | P1 | 5 | [#11](https://github.com/starhollow2008/OpenRPG/issues/11) |
| Deterministic replay, multiplayer determinism, fuzz/property tests, input hardening and benchmarks | P1 | 6 | [#12](https://github.com/starhollow2008/OpenRPG/issues/12) |
| Extract optional crates, demonstrate distinct consumer styles and establish compatibility/version policy | P2 | 7 | [#13](https://github.com/starhollow2008/OpenRPG/issues/13) |
| Scope optional scripting, spatial world, networking and bindings | P2 | 8 | [#14](https://github.com/starhollow2008/OpenRPG/issues/14) |
| Required event log and rule trace viewers | P1 | 6 | [#17](https://github.com/starhollow2008/OpenRPG/issues/17) |
| Balance reports, deterministic scenario runner and full-featured loot simulator | P2 | 6 | [#18](https://github.com/starhollow2008/OpenRPG/issues/18) |
| Optional graphical editors and simulation tools | P3 | 6 | [#15](https://github.com/starhollow2008/OpenRPG/issues/15) |
| Correct Cargo repository metadata | P3 | Independent | [#16](https://github.com/starhollow2008/OpenRPG/issues/16) |
| CI for documented Rust workspace checks | P1 | 1 | [#19](https://github.com/starhollow2008/OpenRPG/issues/19) |

## Dependency graph

```mermaid
flowchart TD
  A[Phase 0: contracts] --> B[Phase 1: engine lifecycle]
  B --> G[Phase 6: reliability and tooling]
  B --> C[Phase 2: integrated mechanics]
  B --> D[Phase 3: remaining domain systems]
  C --> D
  B --> E[Phase 4: content loading and validation]
  C --> F[Phase 5: engine-wide saves]
  D --> F
  E --> F
  F --> G
  G --> J[Remaining combat modes #20]
  J --> H[Phase 7: package extraction and stable API]
  H --> I[Phase 8: optional script, world, net and bindings]
```

## Verification strategy

The roadmap should be considered complete only when the following evidence exists:

1. **Requirement traceability:** every normative spec requirement has a status, implementation evidence and either a verified completion or a linked issue. Planned/optional requirements are explicitly identified.
2. **Engine contracts:** integration tests prove module registration, query purity, transaction rollback, extension ordering, tick scheduling and patch replay.
3. **Domain flows:** baseplate tests cover inventory/equipment, ability/combat/status, progression/quest/world and dialogue/economy/faction interactions through engine APIs.
4. **Persistence:** each registered system round-trips through snapshots; invalid and old saves are validated/migrated atomically; RNG continuation is identical after restore.
5. **Content/modding:** TOML/YAML/JSON, domain validators, cross-pack references, localization keys, mod dependency graphs, overrides and conflicts have deterministic diagnostics and negative tests.
6. **Reliability/security:** CI runs fmt, Clippy, check, tests and release build; fuzz/property suites target external parsers and state transitions; resource limits are tested.
7. **Developer usability:** CLI examples and integration docs are exercised in CI; a frontend can complete a representative RPG flow without reimplementing mechanical state.
8. **Release readiness:** package boundaries, version compatibility and migration policy are documented and tested before declaring a stable API.

## Risks and open decisions

| Risk / question | Impact | Recommended handling |
| --- | --- | --- |
| Domain APIs are standalone and state is duplicated between engine and subsystems | High | Establish a single ownership model before adding more features. |
| Save format omits gameplay state | High | Treat complete system serializers and atomic restore as a prerequisite to MVP readiness. |
| Tick behavior is currently underspecified in code | High | Specify fixed-step, frame delta, catch-up cap and deterministic ordering before implementation. |
| Module package split may cause churn | Medium | Stabilize registrar and state contracts first, then extract opt-in crates. |
| Patch protocol differs from JSON Patch | Medium | Decide custom protocol versus adapter and document replay semantics. |
| Mod SemVer parser supports only a subset | Medium | Adopt the standard `semver` crate or publish a deliberately narrow syntax contract. |
| Untrusted content and saves have no comprehensive size/depth limits | High | Add limits at file/parse/restore boundaries and fuzz them. |
| Invalid all-zero RNG state silently reseeds | Medium | Reject invalid serialized RNG state and preserve the original error during restore. |
| No benchmark harness for hot paths | Medium | Establish representative command/tick and weighted-loot baselines before making performance changes. |
| Rust/Cargo checks unavailable in worker shell | Medium | Run the documented verification commands in the repository's configured development environment before implementation PRs are accepted. |
| Official bindings and advanced packages have no priority decision | Low for MVP | Defer until a concrete consumer and stable core contract exist. |

The working reference direction is Rust-first with the existing bounded formula/condition DSL; §1 records the ADR that must ratify that choice and decide whether a larger script runtime should move earlier. The eventual package target remains a mandatory core plus independently versioned opt-in packages; only the timing of the initial MVP crate split is open. Other §52 decisions to resolve in Phase 0 or Phase 7 are: first official binding; whether all three content formats are guaranteed in the first release; snapshot-only versus snapshot plus event-log persistence; static versus dynamic trusted plugins; ATB tie/sub-tick ordering; minimum stable content schema; and the guarantees of future world/network packages.

## Sources

- Repository specification: [`openrpg-spec.md`](../../openrpg-spec.md), especially §§8–12, 28–31, 35–47 and 48–53.
- Runtime: `crates/openrpg-core/src/engine.rs`, `command.rs`, `module.rs`, `extensions.rs`, `interceptor.rs`, `patch.rs`, `save.rs`.
- Domain systems: `ability.rs`, `combat.rs`, `dialogue.rs`, `economy.rs`, `effects.rs`, `encounters.rs`, `equipment.rs`, `factions.rs`, `inventory.rs`, `loot.rs`, `progression.rs`, `quest.rs`, `stats.rs`, `status.rs`, `world.rs`.
- Tooling and current known gaps: [`docs/tooling.md`](../tooling.md), `crates/openrpg-core/src/bin/openrpg.rs`.
- Test suites: `crates/openrpg-core/tests/` and unit tests embedded in source modules.
- Technical references: [RFC 6902](https://www.rfc-editor.org/rfc/rfc6902.html), [Bevy fixed clock](https://docs.rs/bevy/latest/bevy/time/struct.Fixed.html), [Rhai](https://docs.rs/rhai/latest/rhai/), [Rust semver](https://docs.rs/semver/latest/semver/).
