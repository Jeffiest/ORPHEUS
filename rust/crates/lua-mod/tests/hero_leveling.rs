//! Behaviour of `assets/mods/hero_leveling.lua`, through the public host API.

use std::sync::Arc;

use orpheus_lua_mod::{
    MemoryModDataStore, ModAction, ModDamageEvent, ModDataValue, ModHealEvent, ModHeroInfo,
    ModHost, ModKillEvent, ModPlayerDataStore, ModPlayerSnapshot, ModRoomContext, ModScript,
    ModWorldView,
};

#[path = "hero_leveling/progress.rs"]
mod progress;

const SOURCE: &str = include_str!("../../../../assets/mods/hero_leveling.lua");
const FRIENDS: &str = include_str!("../../../../assets/mods/friends_starter.lua");

const ANA: u32 = 0xa000_0101;
const BOB: u32 = 0xa000_0201;
const BOT: u32 = 0xc000_0001;
/// Made-up hero ids: the mod must not know any real one.
const HERO: u64 = 0x02e0_0000_0000_0101;
const OTHER: u64 = 0x02e0_0000_0000_0102;

fn hero_name(guid: u64) -> String {
    match guid {
        HERO => "Alpha".to_owned(),
        OTHER => "Beta".to_owned(),
        _ => format!("Hero{}", guid & 0xff),
    }
}

struct World(Vec<ModPlayerSnapshot>);

impl ModWorldView for World {
    fn get_entity(&self, entity: u32) -> Option<ModPlayerSnapshot> {
        self.0.iter().find(|a| a.entity == entity).cloned()
    }

    fn find_hero(&self, query: &str) -> Option<ModHeroInfo> {
        let guid = u64::from_str_radix(query.strip_prefix("0x")?, 16).ok()?;
        Some(ModHeroInfo {
            guid,
            name: hero_name(guid),
            role: String::new(),
        })
    }
}

fn actor(entity: u32, name: &str, team: u8, health: f64) -> ModPlayerSnapshot {
    ModPlayerSnapshot {
        entity,
        name: name.to_owned(),
        team,
        health,
        max_health: health,
        alive: true,
        is_bot: entity >= BOT,
        hero_guid: HERO,
        hero_name: hero_name(HERO),
        ..ModPlayerSnapshot::default()
    }
}

struct Game {
    script: ModScript,
    ctx: ModRoomContext,
    world: World,
}

impl Game {
    fn new() -> Self {
        Self::with_source(SOURCE)
    }

    fn with_source(source: &str) -> Self {
        let script = ModScript::from_source("=hero_leveling.lua", source).unwrap();
        let players = vec![actor(ANA, "Ana", 0, 200.0), actor(BOB, "Bob", 0, 200.0)];
        let mut world = players.clone();
        world.push(actor(BOT, "Zomnic", 1, 200.0));
        let ctx = ModRoomContext {
            rules: script.rules(),
            players,
            player_count: 2,
            ..ModRoomContext::default()
        };
        let game = Self {
            script,
            ctx,
            world: World(world),
        };
        // No saved data, as on a server without a store.
        game.join(ANA);
        game.join(BOB);
        game
    }

    /// Adds or replaces an actor in the world (and in `ctx.players` if human).
    fn put(&mut self, new: ModPlayerSnapshot) {
        self.world.0.retain(|a| a.entity != new.entity);
        self.ctx.players.retain(|a| a.entity != new.entity);
        if !new.is_bot {
            self.ctx.players.push(new.clone());
        }
        self.world.0.push(new);
    }

    fn snapshot(&self, entity: u32) -> ModPlayerSnapshot {
        self.world.get_entity(entity).unwrap()
    }

    fn kill(&self, killer: u32, victim: u32) -> Vec<ModAction> {
        let event = ModKillEvent {
            killer,
            victim,
            headshot: false,
        };
        self.script
            .on_kill_with_world(&self.ctx, &event, &self.world)
            .unwrap()
    }

    fn damage(&self, attacker: u32, victim: u32, damage: f64) -> Vec<ModAction> {
        let event = ModDamageEvent {
            attacker,
            victim,
            damage,
            headshot: false,
            melee: false,
            ability_slot: 0,
        };
        let outcome = self
            .script
            .on_damage_with_world(&self.ctx, &event, &self.world)
            .unwrap();
        assert_eq!(outcome.damage, damage, "the mod must not change damage");
        outcome.actions
    }

    fn heal(&self, healer: u32, target: u32, amount: f64) -> Vec<ModAction> {
        let event = ModHealEvent {
            healer,
            target,
            amount,
        };
        self.script
            .on_heal_with_world(&self.ctx, &event, &self.world)
            .unwrap()
    }

    fn chat(&mut self, entity: u32, text: &str) -> Vec<ModAction> {
        self.ctx.sender_entity = Some(entity);
        let name = self.snapshot(entity).name;
        self.script
            .on_chat_with_world(&self.ctx, &name, text, &self.world)
            .unwrap()
    }

    fn press(&self, player: &ModPlayerSnapshot, button: &str) -> Vec<ModAction> {
        self.script
            .on_button_edge_with_world(&self.ctx, player, button, true, &self.world)
            .unwrap()
    }

    fn join(&self, entity: u32) -> Vec<ModAction> {
        self.script
            .on_player_join_with_world(&self.ctx, &self.snapshot(entity), &self.world)
            .unwrap()
    }

    fn leave(&self, entity: u32) -> Vec<ModAction> {
        self.script
            .on_player_leave_with_world(&self.ctx, &self.snapshot(entity), &self.world)
            .unwrap()
    }

    fn spawn(&self, entity: u32) -> Vec<ModAction> {
        self.script
            .on_player_spawn_with_world(&self.ctx, &self.snapshot(entity), &self.world)
            .unwrap()
    }

    fn tick(&self) -> Vec<ModAction> {
        self.script
            .on_tick_with_world(&self.ctx, 1.0 / 60.0, &self.world)
            .unwrap()
    }

    /// The `!level` reply for a player.
    fn level(&mut self, entity: u32) -> String {
        let actions = self.chat(entity, "!level");
        texts(&actions).concat()
    }
}

fn texts(actions: &[ModAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            ModAction::BroadcastChat { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn rich(points: u32) -> Game {
    Game::with_source(&SOURCE.replace("start_points   = 0", &format!("start_points   = {points}")))
}

fn scale(actions: &[ModAction], kind: &str, who: u32) -> Option<f64> {
    actions.iter().find_map(|a| match (kind, a) {
        ("damage", ModAction::SetDamageScale { entity, scale })
        | ("taken", ModAction::SetDamageTakenScale { entity, scale })
        | ("healing", ModAction::SetHealingScale { entity, scale })
        | ("speed", ModAction::SetSpeedScale { entity, scale })
            if *entity == who =>
        {
            Some(*scale)
        }
        _ => None,
    })
}

fn close(value: Option<f64>, expected: f64) {
    let value = value.expect("scale action");
    assert!((value - expected).abs() < 1e-9, "{value} != {expected}");
}

#[test]
fn kill_xp_gives_boss_bonus_and_shares_with_the_team() {
    let mut game = Game::new();
    // 25 + 10 per 100 health: 200 health is 45 XP, half for the teammate.
    assert!(game.kill(ANA, BOT).is_empty());
    assert_eq!(
        game.level(ANA),
        "[Hero] Ana - Alpha: level 1, 45/100 XP, talent points 0 (progress is not being saved)"
    );
    assert!(game.level(BOB).contains("22/100 XP"));

    game.put(actor(BOT + 1, "Boss", 1, 400.0));
    game.kill(ANA, BOT + 1); // 65 XP
    assert!(
        game.level(ANA)
            .contains("level 2, 10/150 XP, talent points 1")
    );
}

#[test]
fn damage_and_healing_earn_xp() {
    let mut game = Game::new();
    for _ in 0..4 {
        game.damage(ANA, BOT, 50.0); // 2.5 XP each
    }
    assert!(game.level(ANA).contains("10/100 XP"));
    // Overkill counts only the health the bot had.
    game.damage(ANA, BOT, 100_000.0);
    assert!(game.level(ANA).contains("20/100 XP"));
    game.heal(ANA, BOB, 100.0);
    assert!(game.level(ANA).contains("28/100 XP"));
}

#[test]
fn excluded_cases_earn_nothing() {
    let mut game = Game::new();
    game.put(actor(BOB, "Bob", 0, 200.0));
    game.put(actor(0xa000_0301, "Rival", 1, 200.0));
    game.put(actor(BOT + 1, "Friendly", 0, 200.0));
    // Self, friendly fire, player versus player, allied bot.
    for victim in [ANA, BOB, 0xa000_0301, BOT + 1] {
        game.damage(ANA, victim, 100.0);
        game.kill(ANA, victim);
    }
    // Self-healing (also from a previous body), healing an enemy, unknowns.
    game.heal(ANA, ANA, 100.0);
    game.heal(ANA + 1, ANA, 100.0);
    game.heal(ANA, BOT, 100.0);
    game.damage(ANA, 999, 100.0);
    game.kill(ANA, 999);
    // An enemy bot that kills its own side.
    game.put(actor(BOT + 2, "Exploder", 1, 200.0));
    game.kill(BOT + 2, BOT);
    game.kill(BOT, BOT);
    for who in [ANA, BOB] {
        assert!(game.level(who).contains("level 1, 0/100 XP"));
    }
}

#[test]
fn a_kill_with_no_known_killer_still_shares() {
    let mut game = Game::new();
    game.kill(0, BOT);
    assert!(game.level(ANA).contains("22/100"));
    assert!(game.level(BOB).contains("22/100"));
}

#[test]
fn several_levels_at_once_batch_into_one_message_and_stop_at_the_cap() {
    let mut game = Game::new();
    game.put(actor(BOT + 1, "Boss", 1, 5_000.0)); // 525 XP, 262 shared
    let said = texts(&game.kill(ANA, BOT + 1));
    assert_eq!(
        said,
        ["[Hero] Level up! Ana - Alpha 4, Bob - Alpha 3. Pick with !talents"]
    );
    assert!(
        game.level(ANA)
            .contains("level 4, 75/250 XP, talent points 3")
    );

    game.put(actor(BOT + 2, "Huge", 1, 100_000.0));
    game.kill(ANA, BOT + 2);
    assert!(
        game.level(ANA)
            .contains("level 15, max level, talent points 14")
    );
    // Bob, on a half share, gets there one kill later; then silence.
    assert!(texts(&game.kill(ANA, BOT + 2))[0].contains("Bob - Alpha 15"));
    assert!(texts(&game.kill(ANA, BOT + 2)).is_empty());
}

#[test]
fn damage_and_heal_level_ups_are_announced() {
    let mut game = Game::new();
    game.put(actor(BOT + 1, "Big", 1, 100_000.0));
    let said = texts(&game.damage(ANA, BOT + 1, 2_000.0));
    assert!(said[0].contains("Ana - Alpha 2"));
    let said = texts(&game.heal(BOB, ANA, 1_250.0));
    assert!(said[0].contains("Bob - Alpha 2"));
}

#[test]
fn buying_applies_effects_until_max_rank() {
    let mut game = rich(10);
    let actions = game.chat(ANA, "!talent 1");
    close(scale(&actions, "damage", ANA), 1.08);
    close(scale(&actions, "taken", ANA), 1.0);
    assert!(texts(&actions)[0].contains("Damage 1/3. Points left: 9"));
    close(scale(&game.chat(ANA, "!talent 2"), "taken", ANA), 0.92);
    close(scale(&game.chat(ANA, "!talent 3"), "healing", ANA), 1.1);
    close(scale(&game.chat(ANA, "!talent 4"), "speed", ANA), 1.05);
    game.chat(ANA, "!talent 1");
    close(scale(&game.chat(ANA, "!talent 1"), "damage", ANA), 1.24);
    let refused = game.chat(ANA, "!talent 1");
    assert!(texts(&refused)[0].contains("max rank"));
    assert_eq!(scale(&refused, "damage", ANA), None);
    assert!(game.level(ANA).contains("talent points 4"));
}

#[test]
fn no_points_and_bad_input() {
    let mut game = Game::new();
    assert!(texts(&game.chat(ANA, "!talent 1"))[0].contains("no talent points"));
    for text in [
        "!talent",
        "!talent x",
        "!talent 0",
        "!talent 7",
        "!talent 1.5",
        "!talent nan",
        "!talent 1 2",
    ] {
        assert!(texts(&game.chat(ANA, text))[0].contains("Usage: !talent <1-6>"));
    }
    for text in ["", "hello", "gg !talent 1", "!help", "!speed 2"] {
        assert!(game.chat(ANA, text).is_empty(), "{text:?}");
    }
}

#[test]
fn levels_is_another_name_for_level() {
    let mut game = rich(5);
    assert_eq!(
        texts(&game.chat(ANA, "!levels")),
        texts(&game.chat(ANA, "!level"))
    );
}

#[test]
fn talent_list_and_help_fit_in_chat() {
    let mut game = Game::new();
    let list = texts(&game.chat(ANA, "!talents")).concat();
    for name in ["Damage", "Tough", "Medic", "Swift", "Charge", "Aid"] {
        assert!(list.contains(name), "{name}");
    }
    for text in ["!talents", "!levelhelp"] {
        for line in texts(&game.chat(ANA, text)) {
            assert!(line.chars().count() < 240, "{line}");
        }
    }
}

#[test]
fn respec_refunds_and_resets_scales() {
    let mut game = rich(5);
    game.chat(ANA, "!talent 1");
    game.chat(ANA, "!talent 4");
    let actions = game.chat(ANA, "!respec");
    close(scale(&actions, "damage", ANA), 1.0);
    close(scale(&actions, "speed", ANA), 1.0);
    assert!(game.level(ANA).contains("talent points 5"));
}

#[test]
fn talents_follow_the_player_to_a_new_body() {
    let mut game = rich(5);
    game.chat(ANA, "!talent 1");
    game.chat(ANA, "!talent 4");
    // Respawn: same slot, new entity number.
    game.ctx.players.retain(|p| p.entity != ANA);
    game.put(actor(ANA + 1, "Ana", 0, 200.0));
    let actions = game.spawn(ANA + 1);
    close(scale(&actions, "damage", ANA + 1), 1.08);
    close(scale(&actions, "speed", ANA + 1), 1.05);
    assert!(game.level(ANA + 1).contains("talent points 3"));
    // A projectile fired by the old body still counts for the player.
    game.kill(ANA, BOT);
    assert!(game.level(ANA + 1).contains("45/100"));
}

#[test]
fn speed_builds_on_the_room_rule_and_follows_changes() {
    let mut game = rich(5);
    game.ctx.rules.speed_scale = 1.2;
    // No speed talent: the room rule is left alone.
    assert_eq!(scale(&game.spawn(ANA), "speed", ANA), None);
    close(
        scale(&game.chat(ANA, "!talent 4"), "speed", ANA),
        1.2 * 1.05,
    );
    game.ctx.rules.speed_scale = 2.0;
    let ana = game.snapshot(ANA);
    close(scale(&game.press(&ana, "jump"), "speed", ANA), 2.0 * 1.05);
    assert!(game.press(&ana, "jump").is_empty());
}

#[test]
fn join_and_leave_clear_the_slot() {
    let mut game = rich(5);
    game.chat(ANA, "!talent 1");
    game.chat(ANA, "!talent 4");
    let actions = game.leave(ANA);
    close(scale(&actions, "damage", ANA), 1.0);
    close(scale(&actions, "speed", ANA), 1.0);

    game.put(actor(ANA, "Cy", 0, 200.0));
    let actions = game.join(ANA);
    close(scale(&actions, "damage", ANA), 1.0);
    close(scale(&actions, "taken", ANA), 1.0);
    close(scale(&actions, "healing", ANA), 1.0);
    assert!(game.level(ANA).contains("talent points 5"));
    assert!(texts(&game.chat(ANA, "!talents"))[0].contains("Damage 0/3"));
}

#[test]
fn unknown_sender_and_lobby_change_nothing() {
    let mut game = rich(5);
    // The server's last-resort guess: somebody else's entity.
    game.ctx.sender_entity = Some(BOB);
    for text in ["!level", "!talents", "!talent 1", "!respec"] {
        let actions = game.script.on_chat(&game.ctx, "Ana", text).unwrap();
        assert_eq!(actions.len(), 1);
        assert!(texts(&actions)[0].contains("can't tell"));
    }
    let lobby = ModRoomContext::default();
    for text in ["!level", "!talents", "!talent 1", "!respec"] {
        let actions = game.script.on_chat(&lobby, "Ana", text).unwrap();
        assert!(texts(&actions)[0].contains("Join a match"));
    }
    let actions = game.script.on_chat(&lobby, "Ana", "!levelhelp").unwrap();
    assert!(texts(&actions)[0].contains("!talents"));
}

fn looking_down(game: &Game) -> ModPlayerSnapshot {
    ModPlayerSnapshot {
        crouching: true,
        pitch: -85.0,
        ..game.snapshot(ANA)
    }
}

#[test]
fn button_picker_browses_and_buys() {
    let mut game = rich(2);
    let ana = looking_down(&game);
    // Melee alone buys nothing.
    assert!(game.press(&ana, "melee").is_empty());
    assert!(texts(&game.press(&ana, "reload"))[0].contains("1) Damage"));
    assert!(texts(&game.press(&ana, "reload"))[0].contains("2) Tough"));
    close(scale(&game.press(&ana, "melee"), "taken", ANA), 0.92);
    assert!(game.press(&ana, "melee").is_empty(), "one buy per browse");

    // After the window, reload shows the same talent again, melee does nothing.
    game.ctx.elapsed_secs = 100.0;
    assert!(texts(&game.press(&ana, "reload"))[0].contains("2) Tough"));
    game.ctx.elapsed_secs = 120.0;
    assert!(game.press(&ana, "melee").is_empty());
    assert!(game.level(ANA).contains("talent points 1"));
}

#[test]
fn button_picker_skips_maxed_and_ignores_normal_play() {
    let mut game = rich(5);
    for _ in 0..3 {
        game.chat(ANA, "!talent 1");
    }
    let ana = looking_down(&game);
    assert!(texts(&game.press(&ana, "reload"))[0].contains("2) Tough"));

    let standing = ModPlayerSnapshot {
        crouching: false,
        ..ana.clone()
    };
    let level_aim = ModPlayerSnapshot {
        pitch: 10.0,
        ..ana.clone()
    };
    for player in [&standing, &level_aim] {
        assert!(game.press(player, "reload").is_empty());
        assert!(game.press(player, "melee").is_empty());
    }
    // No points: silent.
    let broke = Game::new();
    assert!(broke.press(&looking_down(&broke), "reload").is_empty());
}

#[test]
fn charge_talent_adds_ultimate_on_own_kills_only() {
    let mut game = rich(5);
    game.chat(ANA, "!talent 5");
    game.chat(ANA, "!talent 5");
    assert!(game.kill(ANA, BOT).contains(&ModAction::AddUltCharge {
        entity: ANA,
        amount: 120.0
    }));
    let other = game.kill(BOB, BOT);
    assert!(
        !other
            .iter()
            .any(|a| matches!(a, ModAction::AddUltCharge { .. }))
    );
}

#[test]
fn aid_heals_hurt_teammates_on_a_cooldown() {
    let mut game = rich(5);
    game.chat(ANA, "!talent 6");
    let ana = game.snapshot(ANA);
    // Nobody is hurt: nothing happens and no cooldown starts.
    assert!(game.press(&ana, "ability1").is_empty());

    game.put(ModPlayerSnapshot {
        health: 50.0,
        ..actor(BOB, "Bob", 0, 200.0)
    });
    let heal = ModAction::Heal {
        entity: BOB,
        amount: 20.0,
    };
    assert_eq!(game.press(&ana, "ability1"), std::slice::from_ref(&heal));
    game.ctx.elapsed_secs = 7.0;
    assert!(game.press(&ana, "ability1").is_empty());
    game.ctx.elapsed_secs = 8.0;
    assert_eq!(game.press(&ana, "ability1"), [heal]);

    // Out of reach.
    game.ctx.elapsed_secs = 100.0;
    game.put(ModPlayerSnapshot {
        health: 50.0,
        position: [30.0, 0.0, 0.0],
        ..actor(BOB, "Bob", 0, 200.0)
    });
    assert!(game.press(&ana, "ability1").is_empty());
}

#[test]
fn a_busy_fight_stays_inside_the_limits() {
    let mut game = rich(14);
    let players: Vec<u32> = (1..=6).map(|slot| 0xa000_0001 + (slot << 8)).collect();
    for &entity in &players {
        game.put(ModPlayerSnapshot {
            data: Some(Arc::default()),
            ..actor(entity, &format!("P{entity}"), 0, 200.0)
        });
        game.join(entity);
        for talent in 1..=6 {
            game.chat(entity, &format!("!talent {talent}"));
        }
    }
    for n in 0..24 {
        game.put(actor(BOT + n, "Zomnic", 1, 300.0));
    }
    // Every call unwraps, so a budget or action-limit error fails the test.
    for round in 0..200 {
        game.ctx.elapsed_secs = f64::from(round);
        for (i, &entity) in players.iter().enumerate() {
            let bot = BOT + (round % 24);
            game.damage(entity, bot, 20.0);
            game.heal(entity, players[(i + 1) % 6], 10.0);
            let p = game.snapshot(entity);
            game.press(&p, "ability1");
            game.press(&p, "jump");
            game.kill(entity, bot);
        }
        game.tick();
    }
    assert!(game.level(players[5]).contains("max level"));
}

#[test]
fn loads_beside_friends_starter_without_command_clashes() {
    let host = ModHost::from_sources(&[
        ("=friends_starter.lua", FRIENDS),
        ("=hero_leveling.lua", SOURCE),
    ])
    .unwrap();
    let (_, scripts) = host.instantiate_stack_for_room().unwrap();
    let game = Game::new();
    let ctx = ModRoomContext {
        sender_entity: Some(ANA),
        ..game.ctx.clone()
    };
    for text in [
        "!help",
        "!settings",
        "!grav 1",
        "!speed 1",
        "!cd 1",
        "!reset",
        "!heal",
        "!ult",
        "!levelhelp",
        "!level",
        "!talents",
        "!talent 1",
        "!respec",
        "!heroes",
        "!resetlevel yes",
    ] {
        let answered = scripts
            .iter()
            .filter(|s| !s.on_chat(&ctx, "Ana", text).unwrap().is_empty())
            .count();
        assert_eq!(answered, 1, "{text}");
    }
}
