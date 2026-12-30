-- Hero leveling for co-op (Junkenstein's Revenge): earn XP against enemy
-- bots, level up, pick talents. Progress lasts one match.

----------------------------------------------------------------------------
-- SETTINGS: change these numbers, save, then type "reload" in the server
-- console. Note that "reload" also starts everybody again at level 1.
----------------------------------------------------------------------------
local SETTINGS = {
    kill_xp        = 25,   -- XP for killing an enemy bot
    kill_xp_per_100_health = 10, -- extra XP per 100 max health (bosses pay more)
    team_share     = 0.5,  -- every teammate also gets this much of that XP
    damage_xp      = 0.05, -- XP per point of damage to enemy bots
    healing_xp     = 0.08, -- XP per point of healing to teammates (not yourself)

    level_base     = 100,  -- XP needed to get from level 1 to level 2
    level_step     = 50,   -- each later level needs this much more
    max_level      = 15,
    points_per_level = 1,  -- talent points per level gained
    start_points   = 0,    -- free talent points at level 1

    aid_radius     = 8,    -- metres reached by the Aid talent
    aid_cooldown   = 8,    -- seconds between Aid heals
    picker_pitch   = 70,   -- how steeply to look down to use the button picker
    picker_seconds = 10,   -- how long a shown talent stays ready to buy
}

-- One line per talent. "per" is the strength of each rank, "ranks" the most
-- ranks. "scale" talents multiply a number by 1 + per (negative lowers it).
-- To add one, copy a line. "text" is what players read.
local TALENTS = {
    { name = "Damage", text = "+8% damage",       ranks = 3, per = 0.08,  scale = "set_damage_scale" },
    { name = "Tough",  text = "-8% damage taken", ranks = 3, per = -0.08, scale = "set_damage_taken_scale" },
    { name = "Medic",  text = "+10% healing",     ranks = 3, per = 0.10,  scale = "set_healing_scale" },
    { name = "Swift",  text = "+5% move speed",   ranks = 3, per = 0.05,  scale = "set_speed_scale" },
    { name = "Charge", text = "ult charge on kill", ranks = 3, per = 60,  on_kill_ult = true },
    { name = "Aid",    text = "ability 1 heals allies", ranks = 3, per = 20, on_ability1_heal = true },
}
----------------------------------------------------------------------------

local records = {}   -- progress, one per player slot
local speed_set = {} -- bodies this mod gave a speed to, and which speed

-- A player gets a new entity number on every respawn and hero swap. All of
-- them share everything but the last byte, so that is what progress uses.
local function key_of(entity) return entity - entity % 256 end

local function record(entity)
    local key = key_of(entity)
    local r = records[key]
    if not r then
        r = { level = 1, xp = 0, points = SETTINGS.start_points, ranks = {} }
        records[key] = r
    end
    return r
end

-- The human player behind an entity number, even an old body of theirs.
local function human(ctx, entity)
    for _, p in ipairs(ctx.players) do
        if key_of(p.entity) == key_of(entity) then return p end
    end
end

local function say(text) return { kind = "broadcast_chat", text = "[Hero] " .. text } end

---- Talent effects

-- Sends this player's numbers to the server. A per-player speed REPLACES the
-- room's speed rule, so it is built on top of that rule, and only sent for
-- players who need it. That keeps another mod's "!speed" working for them.
local function apply_speed(actions, ctx, p, bonus)
    if bonus ~= 1 or speed_set[p.entity] then
        local speed = math.clamp(ctx.rules.speed_scale * bonus, 0.1, 10)
        if speed ~= speed_set[p.entity] then
            speed_set[p.entity] = speed
            actions[#actions + 1] = { kind = "set_speed_scale", entity = p.entity, scale = speed }
        end
    end
end

local function multipliers(ranks)
    local m = { set_damage_scale = 1, set_damage_taken_scale = 1,
        set_healing_scale = 1, set_speed_scale = 1 }
    for i, t in ipairs(TALENTS) do
        if t.scale then
            m[t.scale] = math.clamp(m[t.scale] * (1 + t.per * (ranks[i] or 0)), 0.1, 3)
        end
    end
    return m
end

local SCALES = { "set_damage_scale", "set_damage_taken_scale", "set_healing_scale" }

local function apply(actions, ctx, p, ranks)
    local m = multipliers(ranks)
    for _, kind in ipairs(SCALES) do
        actions[#actions + 1] = { kind = kind, entity = p.entity, scale = m[kind] }
    end
    apply_speed(actions, ctx, p, m.set_speed_scale)
end

local function refresh_speed(actions, ctx, p)
    apply_speed(actions, ctx, p, multipliers(record(p.entity).ranks).set_speed_scale)
end
local function talent_total(ranks, flag)
    local total = 0
    for i, t in ipairs(TALENTS) do
        if t[flag] then total = total + t.per * (ranks[i] or 0) end
    end
    return total
end

---- XP and levels

local function needed(level) return SETTINGS.level_base + SETTINGS.level_step * (level - 1) end

-- Adds XP; puts "Name 3" into `ups` if the player gained a level.
local function award(p, xp, ups)
    local r = record(p.entity)
    if r.level >= SETTINGS.max_level then return end
    r.xp = r.xp + xp
    local before = r.level
    while r.level < SETTINGS.max_level and r.xp >= needed(r.level) do
        r.xp = r.xp - needed(r.level)
        r.level = r.level + 1
        r.points = r.points + SETTINGS.points_per_level
    end
    if r.level > before then ups[#ups + 1] = p.name .. " " .. r.level end
end

local function announce(actions, ups)
    if #ups > 0 then
        actions[#actions + 1] = say("Level up! " .. table.concat(ups, ", ") .. ". Pick with !talents")
    end
end

---- Talents: showing and buying

local function line(i, r)
    local t = TALENTS[i]
    return string.format("%d) %s %d/%d %s", i, t.name, r.ranks[i] or 0, t.ranks, t.text)
end

local function buy(ctx, p, i)
    local r, t = record(p.entity), TALENTS[i]
    local rank = r.ranks[i] or 0
    if rank >= t.ranks then return { say(p.name .. ": " .. t.name .. " is already at max rank.") } end
    if r.points < 1 then return { say(p.name .. ": no talent points. Level up first.") } end
    r.points = r.points - 1
    r.ranks[i] = rank + 1
    local actions = { say(string.format("%s took %s %d/%d. Points left: %d",
        p.name, t.name, rank + 1, t.ranks, r.points)) }
    apply(actions, ctx, p, r.ranks)
    return actions
end

---- Chat commands

local commands = {}

commands["!levelhelp"] = function()
    return { say("!level, !talents, !talent <number>, !respec. No chat: crouch, look at your feet, "
        .. "tap reload to browse and melee to buy.") }
end

commands["!level"] = function(_, p)
    local r = record(p.entity)
    local progress = r.level >= SETTINGS.max_level and "max level"
        or string.format("%d/%d XP", math.floor(r.xp), needed(r.level))
    return { say(string.format("%s: level %d, %s, talent points %d", p.name, r.level, progress, r.points)) }
end

commands["!talents"] = function(_, p)
    local r = record(p.entity)
    local actions, text = {}, p.name .. " (points " .. r.points .. "):"
    for i = 1, #TALENTS do
        if #text + #line(i, r) > 220 then
            actions[#actions + 1] = say(text)
            text = ""
        end
        text = text .. " " .. line(i, r)
    end
    actions[#actions + 1] = say(text)
    return actions
end

commands["!talent"] = function(ctx, p, args)
    local i = #args == 1 and tonumber(args[1])
    if not i or not TALENTS[i] then
        return { say("Usage: !talent <1-" .. #TALENTS .. ">. See !talents") }
    end
    return buy(ctx, p, math.floor(i))
end

commands["!respec"] = function(ctx, p)
    local r = record(p.entity)
    for i = 1, #TALENTS do
        r.points = r.points + (r.ranks[i] or 0)
        r.ranks[i] = nil
    end
    local actions = { say(p.name .. " reset talents. Points: " .. r.points) }
    apply(actions, ctx, p, r.ranks)
    return actions
end

local function on_chat(ctx, sender, text)
    local args = {}
    for word in string.gmatch(text, "%S+") do args[#args + 1] = word end
    local name = string.lower(table.remove(args, 1) or "")
    local run = commands[name]
    if not run then return {} end
    if name == "!levelhelp" then return run() end
    if not ctx.sender_entity then return { say("Join a match first, then use " .. name .. ".") } end
    -- The server guesses when it cannot find the sender, so match the name too.
    for _, p in ipairs(ctx.players) do
        if p.entity == ctx.sender_entity and string.lower(p.name) == string.lower(sender) then
            return run(ctx, p, args)
        end
    end
    return { say("Sorry " .. sender .. ", I can't tell which player you are. Use the button picker: "
        .. "crouch, look at your feet, reload.") }
end

---- Buttons: the chat-free picker and the Aid talent

-- Reload shows the next talent that can still be bought, melee buys it.
local function picker(ctx, p, button)
    local r, now = record(p.entity), ctx.elapsed_secs
    if r.points < 1 then return {} end
    local fresh = r.shown_at and now >= r.shown_at and now - r.shown_at <= SETTINGS.picker_seconds
    if button == "melee" then
        if not fresh then return {} end
        r.shown_at = nil
        return buy(ctx, p, r.shown)
    end
    local i = fresh and r.shown or (r.shown or 1) - 1
    for _ = 1, #TALENTS do
        i = i % #TALENTS + 1
        if (r.ranks[i] or 0) < TALENTS[i].ranks then
            r.shown, r.shown_at = i, now
            return { say(p.name .. ": " .. line(i, r) .. " - melee to buy (points " .. r.points .. ")") }
        end
    end
    return {}
end

-- This fires on the button press, so it has its own cooldown.
local function aid(ctx, p, world)
    local r, now = record(p.entity), ctx.elapsed_secs
    local amount = talent_total(r.ranks, "on_ability1_heal")
    local ready = not r.aid_at or now < r.aid_at or now - r.aid_at >= SETTINGS.aid_cooldown
    local actions = {}
    if amount <= 0 or not ready then return actions end
    for _, mate in ipairs(ctx.players) do
        if key_of(mate.entity) ~= key_of(p.entity) and mate.team == p.team and mate.alive
            and mate.health < mate.max_health
            and world.distance(p.position, mate.position) <= SETTINGS.aid_radius then
            actions[#actions + 1] = { kind = "heal", entity = mate.entity, amount = amount }
        end
    end
    if #actions > 0 then r.aid_at = now end
    return actions
end

---- Server events

-- A slot can be reused, so both joining and leaving start from nothing.
local function reset(ctx, player)
    records[key_of(player.entity)] = nil
    local actions = {}
    apply(actions, ctx, player, {})
    return actions
end

return {
    abi = 2,
    info = { name = "Hero Leveling", version = "1.0.0", author = "ORPHEUS",
        description = "Co-op XP, levels and talents. Type !levelhelp in a match." },

    on_player_join = reset,
    on_player_leave = reset,

    on_player_spawn = function(ctx, player)
        local actions = {}
        apply(actions, ctx, player, record(player.entity).ranks)
        return actions
    end,

    on_chat = on_chat,

    on_button = function(ctx, player, button, pressed, world)
        if not pressed or player.is_bot then return end
        local actions = {}
        if (button == "reload" or button == "melee") and player.crouching
            and math.abs(player.pitch) >= SETTINGS.picker_pitch then
            actions = picker(ctx, player, button)
        elseif button == "ability1" then
            actions = aid(ctx, player, world)
        end
        refresh_speed(actions, ctx, player)
        return actions
    end,

    -- Returns only actions, so the damage itself is left as it was.
    on_damage = function(ctx, event, world)
        local victim = world.get_entity(event.victim)
        if not victim or not victim.is_bot then return end
        local p = human(ctx, event.attacker)
        if not p or p.team == victim.team then return end
        local ups = {}
        award(p, SETTINGS.damage_xp * math.min(event.damage, victim.health), ups)
        if #ups == 0 then return end
        local actions = {}
        announce(actions, ups)
        return { actions = actions }
    end,

    -- The amount is health really restored, so overhealing earns nothing.
    on_heal = function(ctx, event, world)
        if key_of(event.healer) == key_of(event.target) then return end
        local p = human(ctx, event.healer)
        local target = p and world.get_entity(event.target)
        if not target or target.team ~= p.team then return end
        local ups, actions = {}, {}
        award(p, SETTINGS.healing_xp * event.amount, ups)
        announce(actions, ups)
        return actions
    end,

    on_kill = function(ctx, event, world)
        local victim = world.get_entity(event.victim)
        if not victim or not victim.is_bot then return end
        local killer = human(ctx, event.killer)
        local side = killer or world.get_entity(event.killer)
        if side and side.team == victim.team then return end
        local xp = SETTINGS.kill_xp + SETTINGS.kill_xp_per_100_health * victim.max_health / 100
        local ups, actions = {}, {}
        for _, p in ipairs(ctx.players) do
            if p.team ~= victim.team then
                local mine = killer and killer.entity == p.entity
                award(p, mine and xp or xp * SETTINGS.team_share, ups)
            end
        end
        if killer then
            local charge = talent_total(record(killer.entity).ranks, "on_kill_ult")
            if charge > 0 then
                actions[#actions + 1] = { kind = "add_ult_charge", entity = killer.entity, amount = charge }
            end
            refresh_speed(actions, ctx, killer)
        end
        announce(actions, ups)
        return actions
    end,
}
