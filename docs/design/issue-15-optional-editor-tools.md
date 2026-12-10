# Optional editor and simulation tools brief (#15)

Status: proposal; tools remain optional and outside the mandatory headless core.

This brief answers [issue #15](https://github.com/starhollow2008/OpenRPG/issues/15) and the nice-to-have list in spec §40. The issue explicitly places these tools after required event/rule trace viewers and the milestone-8 scenario/balance tools. Dependencies are #3, #10, #12, #17, and #18. The intended result is a family of thin frontends over shared headless tooling APIs.

## Priority

| Rank | Tool | Workflow value | Cost | Rationale / prerequisite |
| --- | --- | --- | --- | --- |
| 1 | Mod conflict inspector | High | S–M | Reuses existing manifest validation and dependency resolver; useful to mod authors and pack maintainers. |
| 2 | Visual quest editor | High | M | Strong graph-authoring workflow; requires stable quest schema and graph validator. |
| 3 | Visual dialogue editor | High | M–L | Similar graph workflow plus conditions, localization keys, and reachability; share editor infrastructure with quest editor. |
| 4 | Encounter simulator | High | M | Reuses deterministic combat/scenario simulation; needs stable scenario fixtures and combat traces. |
| 5 | Balance report generator UI | Medium | S–M | CLI/library output should exist first; a report viewer is a small presentation layer. |
| 6 | Test scenario runner UI | Medium | M | Useful for authoring/running fixtures, but milestone-8 runner and stable diagnostics are prerequisites. |
| 7 | Development content hot reload | Medium | M–L | Highest consistency and trust risk; last because it changes live content while state and execution may depend on it. |

This ranks workflow usefulness and implementation cost together. The first deliverable should be reusable graph/diagnostic APIs and a small mod conflict report; full graphical applications can be separate projects and may use different UI frameworks.

## Shared service contracts

All tools call the same versioned headless services used by CLI and runtime. A UI must not reimplement validation, resolution, simulation, or trace interpretation.

```rust
// Conceptual API; names are proposals, not existing exported symbols.
trait ContentValidator {
    fn validate(&self, input: ContentBundle, context: ValidationContext)
        -> ValidationReport;
}

trait PackResolver {
    fn resolve(&self, manifests: Vec<ModManifest>, policy: ResolvePolicy)
        -> Result<ResolvedPackSet, ResolveReport>;
}

trait TraceSource {
    fn inspect(&self, request: TraceRequest) -> Result<TraceDocument, ToolError>;
}
```

**Validator.** Input is an immutable content bundle plus engine/schema version and explicit strictness/options. Output is a stable report with diagnostics carrying code, severity, message, content ID, structured field path, and optional related locations. Diagnostics must be serializable and have stable codes; human text may improve between versions. Domain validators remain owned by their modules, but the CLI, editors, CI, and runtime call the same registry. Validation must be side-effect free.

**Resolver.** Input is the complete candidate manifest set, engine version, enabled/disabled pack set, and explicit conflict/override policy. Output is a canonical dependency order plus provenance for each selected content entry, override decisions, conflicts, and rejected packs. Boot and the mod inspector must call the same resolver implementation and policy. A preview must be labeled as a preview when runtime configuration differs. The current `resolve_mod_order` checks duplicate IDs, missing dependencies, conflicts, and cycles, and `validate_mod_pack` checks namespaces/overrides; this is a useful starting point, but it does not yet expose a complete resolved content set or provenance report.

**Trace.** A trace document should carry schema version, engine/core and module versions, content fingerprint, command/tick identity, ordered steps, input references, resolver/validator decisions where relevant, and typed output references. Each step has a stable kind/code, sequence, optional parent/causal ID, structured inputs/results, and source location where available. Keep traces data-only and presentation-neutral; a viewer can render a tree, timeline, or table. Redact secrets and apply size/retention limits before exporting traces. Existing formula `RuleTraceEntry` records expression/result pairs; command results and events already carry trace/event data; tooling currently has `EventLog`, `StateInspector`, and CLI output. Normalize these behind a stable trace envelope only after required trace viewers establish the schema.

**Common errors and versions.** Services return structured, machine-readable errors/diagnostics and identify the schema version they speak. Inputs are immutable snapshots. Reports include input fingerprints so an editor can discard stale asynchronous results after content changes. UI state and widget models are not part of the engine API.

## Tool-specific design

**Mod conflict inspector.** Load manifests and candidate packs, call the boot resolver and pack validator, then display missing dependencies, cycles, declared conflicts, duplicate IDs, namespace violations, override provenance, and final load order. Provide a dry-run plan with the exact engine version and resolver policy. Never invent a second ordering algorithm or silently auto-resolve conflicts.

**Quest and dialogue editors.** Use a shared graph editor shell with typed node/edge adapters. Quest editing covers objective prerequisites, terminal outcomes, and event triggers. Dialogue editing adds option conditions, consequences, localization keys, and reachability. Every save/preview runs the exact domain validator used by CLI/runtime and shows diagnostics at node/edge/field locations. Graph editing must preserve unknown extension fields when round-tripping supported schema versions. An editor may offer convenience checks, but they must be clearly advisory and cannot override validator results.

**Encounter simulator.** Accept the same versioned scenario fixture as the headless simulator and call the deterministic simulation API with explicit seed, engine/content fingerprint, and scenario inputs. Show ordered actions, state changes, events, and trace steps. Repeated runs with the same fixture and seed must match. Interactive parameter sweeps are separate independent runs and must display each seed/configuration.

**Balance and scenario tools.** Wrap existing CLI/library functions first. Reports should record inputs, seed, iteration count, engine/content versions, and aggregation method. A scenario runner should consume checked-in fixtures and return the same structured diagnostics and traces as command-line execution.

## Hot reload consistency and trust boundary

Hot reload is development-only, opt-in, and disabled in production/server authoritative sessions by default. It must not mutate a live registry in place. The tool builds a candidate content generation off to the side, validates it with the shared validator, resolves packs with the shared resolver, computes a content fingerprint, and then requests an explicit engine-controlled swap at a defined tick/command boundary. The engine atomically switches the content generation; every command observes exactly one generation. If validation, resolution, migration, or compatibility checks fail, discard the candidate and keep the prior generation.

Classify changes before applying them:

- Presentation-only/localized text and other proven immutable metadata may be swapped at a tick boundary.
- Definitions referenced by live entities, active quests/dialogue/combat, or save state require a compatibility check and possibly an explicit migration plan.
- Changes to command handlers, resolvers, schemas, trusted plugins, RNG algorithms, or executable scripts require a full restart unless a separately specified migration and replay policy exists.
- Removal or renaming of referenced IDs must be rejected or migrated explicitly; never leave dangling live references.

Each live session pins a content generation/fingerprint. Snapshots and traces record it. Rollback/replay must retain the exact old generation for the full history window or refuse replay with a clear version mismatch. Do not mix events produced under different generations inside one command. A swap cannot change past committed events or retroactively reinterpret state.

Content packs and scripts are untrusted data. Hot reload must use the same schema validators, namespace/override rules, resolver, and sandbox capability policy as normal boot. It must not load arbitrary native code, invoke filesystem/network capabilities from scripts, or trust editor-supplied diagnostics. The local editor is a privileged developer tool, but content remains untrusted until validated. Trusted native plugins require explicit user/developer configuration and restart-level lifecycle management.

## Dependencies and acceptance

The order is: required event/rule trace viewers and stable diagnostic envelope; milestone-8 scenario/balance APIs; stable quest/dialogue schemas and validators; stable mod resolver/provenance; then optional graphical clients. Keep the validator, resolver, simulator, and trace source usable from CLI, CI, and headless server processes without a GUI dependency.

Acceptance for the design and eventual implementations:

- Quest/dialogue editor results match CLI/runtime validator codes and paths for identical content.
- Mod inspector and boot produce identical resolution order and conflict decisions for identical inputs/policy.
- Encounter simulator and CLI share the same deterministic API and produce matching results for fixed fixtures/seeds.
- Trace output is versioned, serializable, ordered, and identifies the content/engine generation that produced it.
- A failed hot reload leaves the active generation untouched; a successful swap is atomic at a tick boundary and all commands pin one generation.
- Live references, saves, rollback history, and trusted plugin/script versions have explicit compatibility rules; production hot reload is off unless a host explicitly opts in.

## Deferred decisions

- Desktop/web UI framework and whether editors ship as standalone apps, embedded panels, or third-party clients.
- Exact diagnostic and trace schema versions, stable source-location format, and trace retention policy.
- Whether hot reload supports only metadata or later supports definition migrations; migration authoring and rollback retention policy.
- Conflict resolution UX and whether any override policy is configurable beyond explicit manifest declarations.
- Encounter simulator UI features beyond the deterministic headless API (visualization, batch sweeps, statistical reports).
