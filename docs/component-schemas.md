# Built-in component schemas

OpenRPG registers these 15 extensible JSON object schemas before module boot. The fields listed below are optional because a game may use only part of a component family. When a listed field is present, its JSON type is checked. Additional fields are permitted for game-specific data. Components remain data; the named system owns their behavior.

| Component ID | Core schema fields | Behavior owner |
|---|---|---|
| `core:identity` | `name`, `name_key`, `description_key`, `kind`: strings | Core entity model |
| `core:stats` | `stats`: object | Optional `openrpg-stats` |
| `core:health` | `current`, `maximum`: numbers; `alive`: boolean | Optional `openrpg-effects` / `openrpg-combat` |
| `core:resources` | `resources`: object | Optional `openrpg-stats` |
| `core:inventory` | `stacks`, `instances`, `containers`, `limits`: objects; `owner`: string; `used_weight`, `used_volume`: numbers | Optional `openrpg-inventory` |
| `core:equipment` | `slots`: array; `equipped`, `slot_groups`, `durability`: objects | Optional `openrpg-equipment` |
| `core:abilities` | `known`: array; `cooldowns`, `charges`: objects | Optional `openrpg-abilities` |
| `core:status_effects` | `active`: object; `immunities`: array | Optional `openrpg-effects` |
| `core:progression` | `level`, `xp`, `skill_points`: integers; `classes`, `reputation`, `skill_uses`: objects; `milestones`, `story_flags`: arrays | Optional `openrpg-progression` |
| `core:faction` | `definitions`, `memberships`, `reputation`, `relations`: objects | Optional `openrpg-factions` |
| `core:dialogue_state` | `session_id`, `node_id`: strings; `history`: array | Optional `openrpg-dialogue` |
| `core:quest_log` | `definitions`, `states`: objects | Optional `openrpg-quest` |
| `core:position` | `region_id`: string; `x`, `y`: numbers; `grid`: object | Optional `openrpg-world` |
| `core:ai_behavior` | `behavior_id`, `target_id`: strings; `state`: object | Optional `openrpg-ai` |
| `core:vendor` | `vendor_id`, `name_key`, `currency_id`: strings; `stock`, `buy_prices`, `sell_prices`, `restock`: objects | Optional `openrpg-economy` |

Custom schemas use namespaced IDs and are registered through `ModuleRegistrar::components_mut`. Duplicate IDs are rejected. Registration is staged during boot, so a failed module callback or schema validation leaves the live component registry unchanged. Successful boot freezes schema registration.

```rust
registrar.components_mut().define(
    ComponentSchema::new("mygame:crafting_skill")
        .field("rank", ComponentValueType::Integer)
        .field("recipes", ComponentValueType::Array)
        .requiring("rank"),
)?;
```
