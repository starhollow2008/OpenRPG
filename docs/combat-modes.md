# Combat modes

Combat sessions select a `CombatMode` through `CombatModeConfig`. The enum is
serialized in `snake_case`; deserializing an unknown mode fails. Validate the
configuration and participant format before creating a session with
`CombatSession::start_with_config`.

## Participant formats

- `party` accepts encounters with multiple participants distributed across at
  least two teams. Teams may have different numbers of participants.
- `one_on_one` requires exactly two participants, one on each of two teams.

The session validates non-empty team IDs and unique participant IDs for both
formats.

## Scheduling contracts

| Mode | Action boundary | Session support |
| --- | --- | --- |
| `turn_based` | Wait for the current actor's input | Turn order, action validation, statuses, events and outcomes are implemented. |
| `active_time_battle` | Commit ready actions on the next host tick, in ready-queue order | Fixed-point gauge advancement, readiness events, action consumption, cooldowns and status boundaries are implemented. |
| `real_time_with_pause` | Pause simulation while requesting player input; resume after acceptance or cancellation | Pause and input contract is defined; host tick and command integration remains required. |
| `real_time_discrete` | Queue commands and commit them on the next host tick in command sequence order | Boundary contract is defined; host tick and command integration remains required. |
| `tactical_grid` | Resolve a host-submitted action batch atomically in submission order | Game-provided grid positions and `PositioningResolver` contract are defined; host batch integration remains required. |
| `theater_of_the_mind` | Resolve a host-submitted action batch atomically in submission order | Game-provided zone/detail positions and `PositioningResolver` contract are defined; host batch integration remains required. |

ATB uses integer gauge units. An actor gains
`initiative * gauge_per_initiative_ms` units per millisecond, with initiative
values below one treated as one. A gauge stops at `ready_threshold` until its
actor resolves an action. Newly ready actors are ordered by exact rational
sub-tick time, then by `EntityId`; floating-point time is not used. Resolving an
action consumes that actor's readiness and resets its gauge. Cooldowns tick
when the actor becomes ready, and status effects use the existing start/end of
turn boundaries at readiness and action completion.

`CombatSession` serializes its selected mode, ATB gauges and ready queue. The
`ActorReady` event carries the actor and its order among newly ready actors in
that scheduling advance. Combat event sequence numbers remain monotonic.

## Game-owned positioning and resolver integration

`PositioningResolver` receives the acting participant, target IDs and a map of
game-owned `CombatPosition` values. Grid coordinates and theater zones are
data supplied by the game. The core does not calculate line of sight, range,
movement, collision or rendering.

The shared engine still owns command transactions, patches, input requests,
resolver registration, rewards and snapshot orchestration. The combat module
does not claim those engine lifecycle integrations: the host must map validated
content/configuration into `CombatModeConfig`, drive non-ATB real-time action
boundaries, and connect mode events and state to the shared command/tick/save
pipeline. `perform_action` currently resolves turn-based and ATB actors only;
the other mode contracts are exposed for that integration work.
