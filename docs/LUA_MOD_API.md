# ORPHEUS Lua 5.4 Workshop / Super-Mod API (ABI v3)

ORPHEUS supports sandboxed, hot-reloadable Lua 5.4 Super-Mod scripts (Layer 3, composed cleanly on top of Layer 2 native OW1 Workshop `orpheus-workshop`) via `--features lua-mods` and repeatable `--mod-script <path>`.

## Architecture & Safety Guarantees

- **Per-Room VM Isolation**: Every match room instantiates its own independent Lua 5.4 VM from the loaded script source (`ModHost::instantiate_for_room`). Concurrent rooms never share mutable Lua globals or contend on a shared mutex during 60 Hz ticks.
- **Strict Sandbox**: `os`, `io`, `package`, `require`, `debug`, `dofile`, `loadfile`, `load`, `collectgarbage`, and `string.dump` are never exposed. `string.rep` is bounded to 4,096 bytes.
- **Hard Resource Limits**:
  - Heap memory: **512 KiB** per room VM
  - Instruction budget: **16,384** VM instructions per init and per hook invocation
  - Source file cap: **128 KiB**
  - Action cap: **64** actions per hook invocation
  - Per-hook fault isolation: a faulty hook is silenced after 5 errors in a generation without crashing the room or silencing unrelated hooks.
- **Backwards Compatibility**: `abi = 1`, `abi = 2`, and `abi = 3` scripts are all supported seamlessly. ABI v3 adds bilingual EN/ZH skin name & GUID overrides (`set_skin`, `set_weapon_skin`, `clear_skin_override`, built-in `!skin <name-or-GUID>` backed by `extracted_items.json`) and instant ultimate/ability triggers (`trigger_ultimate`, `trigger_ability`).
- **Live Hot-Reload**: Type `reload` + Enter in the server console to re-validate and hot-swap the mod across all live rooms (invalid edits roll back cleanly).

## Launching with a Mod Script

```powershell
cargo run --profile playtest --features "inspector,lua-mods" --bin orpheus -- play --mod-script assets/mods/dance_party_workshop.lua
```

Included showcase mods:
- `assets/mods/custom_skins.lua` — ABI v3 live custom skin & golden weapon override (`!skin <name-or-0xGUID>`, `!gold on|off`, `!clearskin`)
- `assets/mods/one_key_ultimate.lua` — ABI v3 one-key ultimate (press Interact `F` or `!ult` to charge 100% and cast immediately)
- `assets/mods/dance_party_workshop.lua` — Full ABI v2 showcase (`!dance`, `!danceall`, `!stopdance`, `!voice`, `!spray`, `!hello`, `!hero <name>`, `!ult`, `!tp`, `!slowmo <x>`, `!grav <x>`, `!speed <x>`, `!cd <x>`, `!bot <hero>`, `!fireball`, `!heal`, `!stun`, `!reset`, `!help`)
- `assets/mods/low_gravity_arena.lua` — ABI v1 Low-Gravity Arena with jump/melee impulses and streaks
- `assets/mods/headshot_only_practice.lua` — ABI v1 Headshot-Only Practice with crit lifesteal

## Script Structure

```lua
return {
    abi = 2,
    info = {
        name = "My Workshop Mode",
        version = "1.0.0",
        author = "Author",
        description = "Short summary",
        data_id = "my_mode",     -- optional, see Saved Player Data
    },
    rules = {
        damage_scale = 1.0,      -- [0.0, 10.0]
        healing_scale = 1.0,     -- [0.0, 10.0]
        gravity_scale = 1.0,     -- [0.0, 10.0]
        speed_scale = 1.0,       -- [0.0, 10.0]
        ult_charge_scale = 1.0,  -- [0.0, 10.0]
        cooldown_scale = 1.0,    -- [0.0, 10.0] (0.5 = 2x faster cooldowns)
        time_scale = 1.0,        -- [0.1, 3.0]  (slow-mo / fast-forward)
        friendly_fire = false,
    },
    on_room_start = function(ctx, world) ... end,
    on_player_join = function(ctx, player, world) ... end,
    on_player_leave = function(ctx, player, world) ... end,
    on_player_spawn = function(ctx, player, world) ... end,
    on_hero_switch = function(ctx, player, old_hero_guid, new_hero_guid, world) ... end,
    on_damage = function(ctx, event, world) ... end,
    on_heal = function(ctx, event, world) ... end,
    on_kill = function(ctx, event, world) ... end,
    on_button = function(ctx, player, button, pressed, world) ... end,
    on_emote = function(ctx, player, slot, world) ... end,
    on_chat = function(ctx, sender, text, world) ... end,
    on_tick = function(ctx, dt, world) ... end,
}
```

## Sandbox Libraries & Helpers

- **Base**: `tostring`, `tonumber`, `pairs`, `ipairs`, `next`, `type`, `select`, `pcall`, `xpcall`, `error`, `assert`, `rawget`, `rawset`, `rawequal`, `rawlen`
- **String & UTF-8**: `string.{byte,char,find,format,gmatch,gsub,len,lower,match,rep,reverse,sub,upper}`, `utf8.{char,codepoint,codes,len,offset,charpattern}`
- **Table**: `table.{insert,remove,sort,concat,unpack,move,pack}`
- **Math**: full Lua `math.*`, plus `math.clamp(x, lo, hi)`, `math.lerp(a, b, t)`, `math.round(x)`, and room-isolated deterministic `math.random([m [, n]])`
- **Vectors (`vec3`)**: `vec3.{new,add,sub,scale,dot,cross,len,dist,normalize,lerp}`
- **Constants (`OW`)**: `OW.ABI_VERSION`, `OW.FEATURES.save_data`, `OW.STATUS.*`, `OW.BOT_AI.*`, `OW.COMMS.*`

## Context & Read-Only World Queries

### `ctx`
- `ctx.abi_version`, `ctx.tick`, `ctx.elapsed_secs`, `ctx.map_guid`, `ctx.mode_guid`, `ctx.player_count`, `ctx.time_scale`, `ctx.sender_entity`
- `ctx.rules`: current live `ModRules` table
- `ctx.players` / `ctx.bots`: arrays of actor snapshots (`entity`, `name`, `team`, `hero_guid`, `hero_name`, `health`, `max_health`, `ult_charge`, `position`, `velocity`, `yaw`, `pitch`, `facing`, `alive`, `crouching`, `grounded`, `emoting`, `is_bot`)

### `world`
- `world.raycast(origin, direction, max_distance)` -> `{ hit = true, distance, point, normal }` or `{ hit = false }`
- `world.distance(a, b)` -> Euclidean distance between two `{x, y, z}` vectors
- `world.players_in_radius(center, radius [, team])` -> array of matching players and bots
- `world.get_entity(entity_id)` -> actor snapshot or `nil`
- `world.find_hero(name_or_guid)` -> `{ guid, name, role }` or `nil` (data-driven from `game_heroes_174.json`)
- `world.heroes()` -> list of all heroes in the scene catalog

## Button Names (`on_button`)

Mapped directly to Overwatch 1.74 wire input masks (`pressed` is `true` on press, `false` on release):
`"primary"`, `"secondary"`, `"weapon_swap"`, `"ability1"`, `"ability2"`, `"ultimate"`, `"jump"`, `"crouch"`, `"reload"`, `"melee"`, `"interact"`.

## Supported Actions

| Category | `kind` | Fields |
|---|---|---|
| Emotes / Comms | `play_emote` | `entity`, `slot` (`0..3`, triggers native OW 1.74 emote on players or dance routine on bots) |
| Emotes / Comms | `play_voiceline` | `entity`, `slot` (`0..3`) |
| Emotes / Comms | `place_spray` | `entity`, `slot` (`0..3`) |
| Emotes / Comms | `communication` | `entity`, `message` (`"hello"`, `"need_healing"`, `"thanks"`) |
| Emotes / Comms | `play_voice_cue` | `entity`, `stimulus` (u64 stimulus ID -> emits `CombatNotice::Voice`) |
| Heroes & Ult | `set_hero` | `entity`, `hero` (hero name or GUID -> live native hero switch) |
| Heroes & Ult | `set_ult_charge` | `entity`, `percent` (`0..100`) |
| Heroes & Ult | `add_ult_charge` | `entity`, `amount` (raw ult points) |
| Heroes & Ult | `reset_cooldowns` | `entity` (immediately finishes all active ability cooldowns) |
| Health | `set_health` / `damage` / `heal` | `entity`, `health` or `amount` |
| Health | `kill` / `respawn` | `entity` |
| Health | `add_health_pool` | `entity`, `pool` (`"health"`, `"armor"`, `"shield"`), `amount` |
| Status Effects | `set_status` | `entity`, `status` (`"stun"`, `"sleep"`, `"freeze"`, `"anti_heal"`, `"heal_boost"`, `"hack"`, `"invulnerable"`, `"cc_immune"`), `duration` |
| Status Effects | `clear_status` | `entity`, `status` (status name or `"all"`) |
| Movement | `apply_impulse` / `set_velocity` | `entity`, `velocity` (`{x, y, z}`) |
| Movement | `teleport` | `entity`, `position` (`{x, y, z}`) |
| Movement | `set_facing` | `entity`, `yaw` (deg), `pitch` (deg, optional) |
| Movement | `set_speed_scale` / `set_gravity_scale` | `entity`, `scale` (`0..10`) |
| Combat Scaling | `set_damage_scale` / `set_damage_taken_scale` / `set_healing_scale` | `entity`, `scale` (`0..10`) |
| Bots | `spawn_bot` | `hero` (name or GUID), `team` (`0`/`1`), `position`, `name` (optional) |
| Bots | `despawn_bot` | `entity` |
| Bots | `set_bot_ai` | `entity`, `mode` (`"default"`, `"idle"`, `"dance"`, `"follow"`) |
| Projectiles | `spawn_projectile` | `source`, `origin`, `direction`, `speed`, `damage`, `radius` (opt), `gravity` (opt) |
| Room & Chat | `set_time_scale` | `scale` (`0.1..3.0`) |
| Room & Chat | `set_room_rule` | `key`, `value` |
| Room & Chat | `reset_interactive_prop` / `apply_prop_impulse` | `prop_id` (, `velocity`) |
| Room & Chat | `broadcast_chat` / `send_chat` / `announce` | `text` (, `entity`) |
| Saved Data | `save_data` | `entity`, `key`, `value` (omit to delete; needs `info.data_id`) |

## Saved Player Data

A mod can keep a few values per player account, such as XP, across matches. The bundled server stores them on the host's disk (see [Where saved data lives](#where-saved-data-lives)). `assets/mods/hero_leveling.lua` uses this to keep a level and talents for every hero each player plays (`!level`, `!heroes`, `!resetlevel yes`).

Opt in with `info.data_id`, matching `[a-z0-9][a-z0-9_.-]{0,47}`. Data belongs to this id, so renaming the file or `info.name` keeps it. An invalid id, or two mods in one stack with the same id, fails the load; a failed reload keeps the old mods. Scripts that must also run on older servers can test `OW.FEATURES and OW.FEATURES.save_data`.

### Where saved data lives

One file per account, in `mod_data` under the server's data directory (`--data-dir`). By default on Windows that is:

```
%LOCALAPPDATA%\ORPHEUS\state\mod_data\<account id, 8 hex digits>.json
```

```json
{
  "version": 1,
  "account": "Bob",
  "mods": {
    "hero-leveling": {
      "hero.02e0000000000003": "1;lvl=7;xp=120;t.damage=2;t.swift=1"
    }
  }
}
```

The `account` line says whose file it is. Names are not case-sensitive.

- An account is read when it logs in to the lobby. A change is written within about two seconds, and the rest when the server stops normally (Enter in the console, or closing the game started by `play`). Ctrl+C, closing the server window or a crash can lose the last couple of seconds.
- **Back up** by copying the `mod_data` folder.
- **Delete or edit** a file only while the server is stopped; a running server keeps its own copy and writes over your change.
- A damaged file is renamed to `<id>.corrupt.<timestamp>.json.bak` and the account starts empty.
- A file that cannot be read, was written by a newer server or names another account is never overwritten. That account has no `player.data`, and the server log says why.

### Reading

`player.data` is a copy of this mod's saved values. Changing it saves nothing. It is present only on:

- the `player` argument of `on_player_join`, `on_player_spawn`, `on_hero_switch` and `on_player_leave`
- each of `ctx.players` in `on_room_start`

Everywhere else it is absent, including `ctx.players` in other hooks and everything returned by `world`. It is `nil` for bots, for players without an account and when there is no store, and an empty table for a new player. It shows what was saved before the hook ran.

`on_player_join` does not fire again after `reload`, so read `ctx.players` in `on_room_start` too. A player who has no body at that moment shows up with data at their next `on_player_spawn`.

### Writing

`{ kind = "save_data", entity = e, key = "xp", value = 120 }` saves one value, and leaving out `value` (or passing `nil`) deletes the key. Without `data_id` it is an invalid action.

| Limit | Value |
|---|---|
| Value types | boolean, integer, finite number, string up to 256 bytes (no tables) |
| Key | 1 to 64 bytes |
| Per mod, per account | 64 keys and 8 KiB of keys and values |

A value of the wrong type or size is an invalid action. A save that would exceed the per-account limits is dropped and logged.

A player's `entity` number changes with every respawn and hero swap. `entity - entity % 256` is the same for all of one player's bodies, so key your own tables by it. `save_data` accepts that number as well as any current or earlier body.

`on_player_leave` fires when a player disconnects, **not when the match ends**. Save values as they change.

### Example

```lua
local xp = {} -- by player, not by body

local function player_of(entity) return entity - entity % 256 end

local function remember(player)
    if player.data then
        xp[player_of(player.entity)] = player.data.xp or 0
    end
end

return {
    abi = 3,
    info = { name = "Kill XP", version = "1.0.0", data_id = "kill_xp" },
    on_room_start = function(ctx)
        for _, player in ipairs(ctx.players) do
            remember(player)
        end
    end,
    on_player_join = function(ctx, player) remember(player) end,
    on_player_leave = function(ctx, player) xp[player_of(player.entity)] = nil end,
    on_kill = function(ctx, event)
        local id = player_of(event.killer)
        if not xp[id] then
            return
        end
        xp[id] = xp[id] + 10
        return {
            { kind = "save_data", entity = event.killer, key = "xp", value = xp[id] },
            { kind = "send_chat", entity = event.killer, text = "XP: " .. xp[id] },
        }
    end,
}
```
