-- Friends starter mod: mild rule changes plus a few chat commands.

----------------------------------------------------------------------------
-- SETTINGS: change these numbers, save, then type "reload" in the server
-- console. 1.0 means normal game. This block is the only place to edit.
----------------------------------------------------------------------------
local SETTINGS = {
    gravity       = 0.7,   -- lower = floatier jumps          (0.1 to 5)
    speed         = 1.2,   -- higher = faster movement        (0.2 to 3)
    cooldowns     = 0.5,   -- 0.5 = abilities return 2x faster (0.1 to 5)
    damage        = 1.0,   -- damage dealt                    (0 to 10)
    healing       = 1.0,   -- healing done                    (0 to 10)
    ult_charge    = 1.0,   -- how fast ultimates charge       (0 to 10)
    time_scale    = 1.0,   -- below 1 = slow motion           (0.1 to 3)
    friendly_fire = false, -- true = you can hurt your own team
}
----------------------------------------------------------------------------

-- name shown in chat, name in SETTINGS, game rule, lowest, highest
local NUMBERS = {
    { "gravity",    "gravity",    "gravity_scale",    0.1, 5 },
    { "speed",      "speed",      "speed_scale",      0.2, 3 },
    { "cooldowns",  "cooldowns",  "cooldown_scale",   0.1, 5 },
    { "damage",     "damage",     "damage_scale",     0,   10 },
    { "healing",    "healing",    "healing_scale",    0,   10 },
    { "ult charge", "ult_charge", "ult_charge_scale", 0,   10 },
    { "time",       "time_scale", "time_scale",       0.1, 3 },
}

local function is_number(v)
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

-- A typo in SETTINGS is pulled back into range so the mod still loads.
local RULES = { friendly_fire = SETTINGS.friendly_fire == true }
for _, n in ipairs(NUMBERS) do
    local v = SETTINGS[n[2]]
    RULES[n[3]] = is_number(v) and math.clamp(v, n[4], n[5]) or 1.0
end

local function say(text) return { kind = "broadcast_chat", text = "[Friends] " .. text } end
local function set_rule(key, value) return { kind = "set_room_rule", key = key, value = value } end

local function describe(rules)
    local parts = {}
    for _, n in ipairs(NUMBERS) do
        parts[#parts + 1] = string.format("%s %g", n[1], rules[n[3]])
    end
    parts[#parts + 1] = "friendly fire " .. (rules.friendly_fire and "on" or "off")
    return table.concat(parts, ", ")
end

-- The player who typed, or nil. The server can guess wrong when it cannot
-- find the sender, so the name has to match too.
local function find_me(ctx, sender)
    for _, p in ipairs(ctx.players) do
        if p.entity == ctx.sender_entity and string.lower(p.name) == string.lower(sender) then
            return p
        end
    end
end

local commands, help = {}, {}

local function command(name, usage, run)
    commands[name] = run
    help[#help + 1] = usage
end

-- Add your own command by copying this below the others:
--   command("!moon", "!moon", function(ctx, sender, args)
--       return { set_rule("gravity_scale", 0.2), say("Moon mode!") }
--   end)

command("!help", "!help", function() return { say("Commands: " .. table.concat(help, ", ")) } end)
command("!settings", "!settings", function(ctx) return { say("Now: " .. describe(ctx.rules)) } end)

local function number_command(name, n)
    local usage = string.format("%s <%g-%g>", name, n[4], n[5])
    command(name, usage, function(_, _, args)
        local v = #args == 1 and tonumber(args[1])
        if not v or not is_number(v) then
            return { say("Usage: " .. usage) }
        end
        v = math.clamp(v, n[4], n[5])
        return { set_rule(n[3], v), say(string.format("%s set to %g", n[1], v)) }
    end)
end
number_command("!grav", NUMBERS[1])
number_command("!speed", NUMBERS[2])
number_command("!cd", NUMBERS[3])

command("!reset", "!reset", function()
    local actions = {}
    for _, n in ipairs(NUMBERS) do
        actions[#actions + 1] = set_rule(n[3], RULES[n[3]])
    end
    actions[#actions + 1] = set_rule("friendly_fire", RULES.friendly_fire and 1 or 0)
    actions[#actions + 1] = say("Back to: " .. describe(RULES))
    return actions
end)

local function self_command(name, run)
    command(name, name, function(ctx, sender)
        local me = find_me(ctx, sender)
        if not me then
            return { say("Sorry " .. sender .. ", I can't tell which player you are.") }
        end
        if not me.alive then
            return { say(me.name .. ", you need to be alive for that.") }
        end
        return run(me)
    end)
end

self_command("!heal", function(me)
    if me.health >= me.max_health then
        return { say(me.name .. " is already at full health.") }
    end
    return { { kind = "set_health", entity = me.entity, health = me.max_health },
        say(me.name .. " healed.") }
end)

self_command("!ult", function(me)
    return { { kind = "set_ult_charge", entity = me.entity, percent = 100 },
        say(me.name .. "'s ultimate is ready.") }
end)

return {
    abi = 2,
    info = { name = "Friends Starter", version = "1.0.0", author = "ORPHEUS",
        description = "Mild rule changes and chat commands. Type !help in a match." },
    rules = RULES,
    on_chat = function(ctx, sender, text)
        local args = {}
        for word in string.gmatch(text, "%S+") do args[#args + 1] = word end
        local name = string.lower(table.remove(args, 1) or "")
        local run = commands[name]
        if not run then return {} end
        -- Lobby chat has no match to change.
        if name ~= "!help" and not ctx.sender_entity then
            return { say("Join a match first, then use " .. name .. ".") }
        end
        return run(ctx, sender, args)
    end,
}
