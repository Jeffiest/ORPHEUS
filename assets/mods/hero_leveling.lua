-- Hero leveling for co-op (Junkenstein's Revenge): earn XP against enemy
-- bots, level up, pick talents. Every hero has its own level and talents,
-- and the server keeps them from match to match.

----------------------------------------------------------------------------
-- SETTINGS: change these numbers, save, then type "reload" in the server
-- console. Levels are kept. Changing the numbers never creates or loses
-- talent points: they are worked out from each level and the talents taken.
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
    save_seconds   = 5,    -- how often new XP is saved (level-ups save at once)
}

-- One line per talent. "per" is the strength of each rank, "ranks" the most
-- ranks. "scale" talents multiply a number by 1 + per (negative lowers it).
-- To add one, copy a line and give it a new "id". "text" is what players read.
-- "id" is what saved progress remembers: never change it once used (the name,
-- text and order are free to change). Keep ids short.
local TALENTS = {
    { id = "damage", name = "Damage", text = "+8% damage",       ranks = 3, per = 0.08,  scale = "set_damage_scale" },
    { id = "tough",  name = "Tough",  text = "-8% damage taken", ranks = 3, per = -0.08, scale = "set_damage_taken_scale" },
    { id = "medic",  name = "Medic",  text = "+10% healing",     ranks = 3, per = 0.10,  scale = "set_healing_scale" },
    { id = "swift",  name = "Swift",  text = "+5% move speed",   ranks = 3, per = 0.05,  scale = "set_speed_scale" },
    { id = "charge", name = "Charge", text = "ult charge on kill", ranks = 3, per = 60,  on_kill_ult = true },
    { id = "aid",    name = "Aid",    text = "ability 1 heals allies", ranks = 3, per = 20, on_ability1_heal = true },
}
----------------------------------------------------------------------------

local books = {}     -- one per player slot, filled when the player is seen
local speed_set = {} -- bodies this mod gave a speed to, and which speed

-- A player gets a new entity number on every respawn and hero swap. All of
-- them share everything but the last byte, so that is what a slot is.
local function key_of(entity) return entity - entity % 256 end

-- The human player behind an entity number, even an old body of theirs.
local function human(ctx, entity)
    for _, p in ipairs(ctx.players) do
        if key_of(p.entity) == key_of(entity) then return p end
    end
end

local function say(text) return { kind = "broadcast_chat", text = "[Hero] " .. text } end

local function hero_title(p)
    return p.name .. " - " .. (p.hero_name ~= "" and p.hero_name or "hero")
end

---- Levels and points

local function needed(level) return SETTINGS.level_base + SETTINGS.level_step * (level - 1) end

-- A saved level above max_level is kept, but only counts up to max_level.
local function level_of(r) return math.min(r.level, SETTINGS.max_level) end

local function earned(r) return SETTINGS.start_points + SETTINGS.points_per_level * (level_of(r) - 1) end

local function spent(r)
    local total = 0
    for i = 1, #TALENTS do total = total + (r.ranks[i] or 0) end
    return total
end

local function points(r) return earned(r) - spent(r) end

---- Saving
-- One saved text per hero, under "hero.<hero id>", for example
-- "1;lvl=7;xp=120;t.damage=2;t.swift=1". The "1" is the format version.
-- (The server allows 256 characters per text.)

local function hero_key(guid) return string.format("hero.%016x", guid) end

local function encode(r)
    local parts = { "1", "lvl=" .. r.level, "xp=" .. string.format("%.14g", r.xp) }
    for i, t in ipairs(TALENTS) do
        local rank = r.ranks[i] or 0
        if rank > 0 then parts[#parts + 1] = "t." .. t.id .. "=" .. rank end
    end
    return table.concat(parts, ";")
end

local function whole(text, low, high)
    local n = tonumber(text)
    if n and n >= low and n <= high and n == math.floor(n) then return math.floor(n) end
end

-- Never fails: anything missing or damaged starts from the beginning.
local function decode(text)
    local r = { level = 1, xp = 0, ranks = {} }
    if type(text) ~= "string" then return r end
    local version = string.match(text, "^(%d+);")
    if version ~= "1" then
        r.locked = version ~= nil -- written by a newer mod: do not overwrite it
        return r
    end
    local fields = {}
    for name, value in string.gmatch(text, ";([^;=]+)=([^;]*)") do fields[name] = value end
    r.level = whole(fields.lvl, 1, 1000) or 1
    local xp = tonumber(fields.xp)
    if xp and xp >= 0 and xp < 1e9 then r.xp = xp end
    for i, t in ipairs(TALENTS) do
        local rank = whole(fields["t." .. t.id], 1, 1000)
        if rank then r.ranks[i] = math.min(rank, t.ranks) end
    end
    -- More talents than the level pays for: give all the points back.
    if spent(r) > earned(r) then r.ranks = {} end
    return r
end

-- Only call this from a hook whose player carries saved data (join, spawn,
-- room start). Without data the progress lasts one match.
local function load_book(p)
    local key = key_of(p.entity)
    local book = books[key]
    if not book then
        book = { saved = p.data, heroes = {}, dirty = {}, saved_at = 0 }
        books[key] = book
    end
    return book
end

local function record(book, guid)
    local r = book.heroes[guid]
    if not r then
        r = decode(book.saved and book.saved[hero_key(guid)])
        book.heroes[guid] = r
    end
    return r
end

-- The progress of the hero this player is on, or nil.
local function current(p)
    local book = books[key_of(p.entity)]
    if book and p.hero_guid ~= 0 then return record(book, p.hero_guid), book end
end

local function ranks_of(p)
    local r = current(p)
    return r and r.ranks or {}
end

local function can_save(book, r) return book.saved ~= nil and not r.locked end

local function save(actions, slot, book, guid)
    book.dirty[guid] = nil
    local r = book.heroes[guid]
    if r and can_save(book, r) then
        actions[#actions + 1] = { kind = "save_data", entity = slot, key = hero_key(guid), value = encode(r) }
    end
end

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
    apply_speed(actions, ctx, p, multipliers(ranks_of(p)).set_speed_scale)
end

local function talent_total(ranks, flag)
    local total = 0
    for i, t in ipairs(TALENTS) do
        if t[flag] then total = total + t.per * (ranks[i] or 0) end
    end
    return total
end

---- XP

-- Adds XP to the hero being played. A level-up is saved at once and puts
-- "Name - Hero 3" into `ups`; other XP is saved later by on_tick.
local function award(actions, p, xp, ups)
    local r, book = current(p)
    if not r or r.level >= SETTINGS.max_level then return end
    r.xp = r.xp + xp
    local before = r.level
    while r.level < SETTINGS.max_level and r.xp >= needed(r.level) do
        r.xp = r.xp - needed(r.level)
        r.level = r.level + 1
    end
    if r.level > before then
        ups[#ups + 1] = hero_title(p) .. " " .. r.level
        save(actions, key_of(p.entity), book, p.hero_guid)
    elseif can_save(book, r) then
        book.dirty[p.hero_guid] = true
    end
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
    local r, book = current(p)
    local t = TALENTS[i]
    local rank = r.ranks[i] or 0
    if rank >= t.ranks then return { say(p.name .. ": " .. t.name .. " is already at max rank.") } end
    if points(r) < 1 then return { say(p.name .. ": no talent points. Level up first.") } end
    r.ranks[i] = rank + 1
    local actions = { say(string.format("%s took %s %d/%d. Points left: %d",
        hero_title(p), t.name, rank + 1, t.ranks, points(r))) }
    apply(actions, ctx, p, r.ranks)
    save(actions, key_of(p.entity), book, p.hero_guid)
    return actions
end

---- Chat commands

-- These work on the hero being played; current() is checked before they run.
local commands = {}

commands["!levelhelp"] = function()
    return {
        say("!level, !talents, !talent <number>, !respec, !heroes, !resetlevel. Each hero levels separately."),
        say("No chat: crouch, look at your feet, tap reload to browse and melee to buy."),
    }
end

commands["!level"] = function(_, p)
    local r, book = current(p)
    local progress = r.level >= SETTINGS.max_level and "max level"
        or string.format("%d/%d XP", math.floor(r.xp), needed(r.level))
    local note = can_save(book, r) and "" or " (progress is not being saved)"
    return { say(string.format("%s: level %d, %s, talent points %d%s",
        hero_title(p), level_of(r), progress, points(r), note)) }
end

commands["!levels"] = commands["!level"]

commands["!talents"] = function(_, p)
    local r = current(p)
    local actions, text = {}, hero_title(p) .. " (points " .. points(r) .. "):"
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
    local r, book = current(p)
    r.ranks = {}
    local actions = { say(hero_title(p) .. " reset talents. Points: " .. points(r)) }
    apply(actions, ctx, p, r.ranks)
    save(actions, key_of(p.entity), book, p.hero_guid)
    return actions
end

commands["!resetlevel"] = function(ctx, p, args)
    local r, book = current(p)
    if string.lower(args[1] or "") ~= "yes" then
        return { say(hero_title(p) .. ": this erases this hero's level and talents. "
            .. "Type !resetlevel yes to do it.") }
    end
    book.heroes[p.hero_guid] = { level = 1, xp = 0, ranks = {}, locked = r.locked }
    book.dirty[p.hero_guid] = nil
    local actions = { say(hero_title(p) .. " is back to level 1.") }
    apply(actions, ctx, p, {})
    if can_save(book, r) then
        -- No value deletes the saved entry.
        actions[#actions + 1] = { kind = "save_data", entity = key_of(p.entity), key = hero_key(p.hero_guid) }
    end
    return actions
end

-- Every hero this player has taken past level 1, best first.
local function leveled_heroes(book, world)
    local levels = {}
    for key, value in pairs(book.saved or {}) do
        local hex = string.match(key, "^hero%.(%x+)$")
        if hex and type(value) == "string" then
            levels[tonumber(hex, 16)] = whole(string.match(value, "^1;lvl=(%d+)"), 1, 1000)
        end
    end
    for guid, r in pairs(book.heroes) do levels[guid] = r.level end
    local list = {}
    for guid, level in pairs(levels) do
        if level > 1 then
            local hero = world.find_hero(string.format("0x%016X", guid))
            list[#list + 1] = { name = hero and hero.name or "unknown hero",
                level = math.min(level, SETTINGS.max_level) }
        end
    end
    table.sort(list, function(a, b)
        if a.level ~= b.level then return a.level > b.level end
        return a.name < b.name
    end)
    return list
end

commands["!heroes"] = function(_, p, _, world)
    local list = leveled_heroes(books[key_of(p.entity)], world)
    if #list == 0 then return { say(p.name .. ": no hero above level 1 yet.") } end
    local actions, text = {}, p.name .. ":"
    for i, hero in ipairs(list) do
        local entry = " " .. hero.name .. " " .. hero.level .. (i < #list and "," or "")
        if #text + #entry > 210 then
            if #actions == 1 then
                text = text .. " +" .. (#list - i + 1) .. " more"
                break
            end
            actions[1] = say(text)
            text = ""
        end
        text = text .. entry
    end
    actions[#actions + 1] = say(text)
    return actions
end

local function on_chat(ctx, sender, text, world)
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
            if not books[key_of(p.entity)] then
                return { say(p.name .. ": still loading your progress, try again in a moment.") }
            end
            if p.hero_guid == 0 then return { say(p.name .. ": pick a hero first.") } end
            return run(ctx, p, args, world)
        end
    end
    return { say("Sorry " .. sender .. ", I can't tell which player you are. Use the button picker: "
        .. "crouch, look at your feet, reload.") }
end

---- Buttons: the chat-free picker and the Aid talent

-- Reload shows the next talent that can still be bought, melee buys it.
local function picker(ctx, p, button)
    local r, now = current(p), ctx.elapsed_secs
    if not r or points(r) < 1 then return {} end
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
            return { say(p.name .. ": " .. line(i, r) .. " - melee to buy (points " .. points(r) .. ")") }
        end
    end
    return {}
end

-- This fires on the button press, so it has its own cooldown.
local function aid(ctx, p, world)
    local book, now = books[key_of(p.entity)], ctx.elapsed_secs
    local amount = talent_total(ranks_of(p), "on_ability1_heal")
    local ready = book and (not book.aid_at or now < book.aid_at or now - book.aid_at >= SETTINGS.aid_cooldown)
    local actions = {}
    if amount <= 0 or not ready then return actions end
    for _, mate in ipairs(ctx.players) do
        if key_of(mate.entity) ~= key_of(p.entity) and mate.team == p.team and mate.alive
            and mate.health < mate.max_health
            and world.distance(p.position, mate.position) <= SETTINGS.aid_radius then
            actions[#actions + 1] = { kind = "heal", entity = mate.entity, amount = amount }
        end
    end
    if #actions > 0 then book.aid_at = now end
    return actions
end

---- Server events

-- Gives a player's body the talents of the hero it is. Every scale is sent,
-- so nothing is left over from the hero played before.
local function equip(ctx, player)
    local actions = {}
    load_book(player)
    apply(actions, ctx, player, ranks_of(player))
    return actions
end

return {
    abi = 2,
    info = { name = "Hero Leveling", version = "2.0.0", author = "ORPHEUS",
        description = "Co-op XP, levels and talents for every hero. Type !levelhelp in a match.",
        data_id = "hero-leveling" },

    -- Also runs after "reload", which starts this script afresh.
    on_room_start = function(ctx)
        local actions = {}
        for _, p in ipairs(ctx.players) do
            load_book(p)
            apply(actions, ctx, p, ranks_of(p))
        end
        return actions
    end,

    -- A slot can be reused, so joining and leaving forget what was in it.
    -- Leaving does not change anything saved.
    on_player_join = function(ctx, player)
        books[key_of(player.entity)] = nil
        return equip(ctx, player)
    end,

    on_player_leave = function(ctx, player)
        books[key_of(player.entity)] = nil
        local actions = {}
        apply(actions, ctx, player, {})
        return actions
    end,

    -- Runs for every new body, so also after a hero swap.
    on_player_spawn = equip,

    -- Saves new XP: one player per tick, each at most every save_seconds.
    on_tick = function(ctx)
        local now = ctx.elapsed_secs
        for slot, book in pairs(books) do
            if next(book.dirty) and (now < book.saved_at or now - book.saved_at >= SETTINGS.save_seconds) then
                local actions = {}
                for guid in pairs(book.dirty) do save(actions, slot, book, guid) end
                book.saved_at = now
                return actions
            end
        end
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
        local ups, actions = {}, {}
        award(actions, p, SETTINGS.damage_xp * math.min(event.damage, victim.health), ups)
        if #actions == 0 and #ups == 0 then return end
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
        award(actions, p, SETTINGS.healing_xp * event.amount, ups)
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
                award(actions, p, mine and xp or xp * SETTINGS.team_share, ups)
            end
        end
        if killer then
            local charge = talent_total(ranks_of(killer), "on_kill_ult")
            if charge > 0 then
                actions[#actions + 1] = { kind = "add_ult_charge", entity = killer.entity, amount = charge }
            end
            refresh_speed(actions, ctx, killer)
        end
        announce(actions, ups)
        return actions
    end,
}
