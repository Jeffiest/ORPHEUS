//! Progress per hero, and what gets saved between matches.

use super::*;

/// The key the mod saves a hero under.
fn key(hero: u64) -> String {
    format!("hero.{hero:016x}")
}

fn saves(actions: &[ModAction]) -> Vec<(u32, &str, Option<&ModDataValue>)> {
    actions
        .iter()
        .filter_map(|a| match a {
            ModAction::SaveData {
                entity, key, value, ..
            } => Some((*entity, key.as_str(), value.as_ref())),
            _ => None,
        })
        .collect()
}

/// One server: a store that outlives the matches played on it.
#[derive(Default)]
struct Server {
    store: MemoryModDataStore,
}

impl Server {
    /// Applies saves the way a room does, limits included.
    fn apply(&self, actions: &[ModAction]) {
        for action in actions {
            if let ModAction::SaveData {
                entity,
                mod_id,
                key,
                value,
            } = action
            {
                let name = match entity & !0xff {
                    0xa000_0100 => "Ana",
                    0xa000_0200 => "Bob",
                    other => panic!("saved for an unknown slot {other:#x}"),
                };
                self.store
                    .write(name, mod_id, key, value.clone())
                    .expect("within the limits");
            }
        }
    }

    /// A snapshot of the player carrying whatever is saved for them.
    fn with_data(&self, mut player: ModPlayerSnapshot) -> ModPlayerSnapshot {
        player.data = Some(self.store.snapshot(&player.name).expect("memory store"));
        player
    }

    fn start_match_with(&self, source: &str) -> Game {
        let mut game = Game::with_source(source);
        for entity in [ANA, BOB] {
            game.put(self.with_data(game.snapshot(entity)));
            game.join(entity);
            game.spawn(entity);
        }
        game
    }

    fn start_match(&self) -> Game {
        self.start_match_with(SOURCE)
    }

    fn set(&self, name: &str, hero: u64, value: &str) {
        let value = Some(ModDataValue::String(value.to_owned()));
        self.store
            .write(name, "hero-leveling", &key(hero), value)
            .unwrap();
    }

    fn get(&self, name: &str, hero: u64) -> Option<String> {
        let data = self.store.snapshot(name)?;
        match data.get("hero-leveling")?.get(&key(hero))? {
            ModDataValue::String(text) => Some(text.clone()),
            other => panic!("not a string: {other:?}"),
        }
    }
}

impl Game {
    /// Swaps hero the way the server does: a new body, then the spawn hook.
    fn swap(&mut self, entity: u32, hero: u64) -> (u32, Vec<ModAction>) {
        let old = self.snapshot(entity);
        let new = entity + 1;
        self.world.0.retain(|a| a.entity != entity);
        self.ctx.players.retain(|a| a.entity != entity);
        self.put(ModPlayerSnapshot {
            entity: new,
            hero_guid: hero,
            hero_name: hero_name(hero),
            ..old
        });
        (new, self.spawn(new))
    }
}

fn boss(game: &mut Game, health: f64) -> u32 {
    game.put(actor(BOT + 9, "Boss", 1, health));
    BOT + 9
}

#[test]
fn a_new_match_resumes_progress_and_talents() {
    let server = Server::default();
    let mut game = server.start_match();
    let big = boss(&mut game, 5_000.0);
    server.apply(&game.kill(ANA, big));
    server.apply(&game.chat(ANA, "!talent 1"));
    assert_eq!(
        server.get("Ana", HERO).as_deref(),
        Some("1;lvl=4;xp=75;t.damage=1")
    );

    let mut next = server.start_match();
    assert!(
        next.level(ANA)
            .ends_with("Ana - Alpha: level 4, 75/250 XP, talent points 2")
    );
    close(scale(&next.spawn(ANA), "damage", ANA), 1.08);
}

#[test]
fn reload_keeps_progress() {
    let server = Server::default();
    server.set("Ana", HERO, "1;lvl=5;xp=12;t.damage=2");
    // A reload: a fresh script, with no join or spawn for who is already in.
    let mut game = Game::new();
    game.script = ModScript::from_source("=hero_leveling.lua", SOURCE).unwrap();
    // Until room start has run, nothing is earned that could replace the save.
    assert!(texts(&game.chat(ANA, "!level"))[0].contains("still loading"));
    assert!(saves(&game.kill(ANA, BOT)).is_empty());
    assert!(saves(&game.tick()).is_empty());

    for entity in [ANA, BOB] {
        game.put(server.with_data(game.snapshot(entity)));
    }
    let actions = game
        .script
        .on_room_start_with_world(&game.ctx, &game.world)
        .unwrap();
    close(scale(&actions, "damage", ANA), 1.16);
    assert!(
        game.level(ANA)
            .contains("level 5, 12/300 XP, talent points 2")
    );
}

#[test]
fn a_full_room_start_stays_inside_the_limits() {
    let server = Server::default();
    let mut game = server.start_match();
    for slot in 3..=12u32 {
        let extra = actor(0xa000_0001 + (slot << 8), "Extra", 0, 200.0);
        game.put(ModPlayerSnapshot {
            data: Some(Arc::default()),
            ..extra
        });
    }
    // Unwraps, so going over the action or instruction limit fails.
    game.script
        .on_room_start_with_world(&game.ctx, &game.world)
        .unwrap();
}

#[test]
fn damaged_or_outdated_saves_are_handled() {
    let max_ten = SOURCE.replace("max_level      = 15", "max_level      = 10");
    // (saved text, what !level says, Damage rank)
    let cases = [
        ("", "level 1, 0/100 XP, talent points 0", 0),
        ("rubbish", "level 1, 0/100 XP, talent points 0", 0),
        ("1;", "level 1, 0/100 XP, talent points 0", 0),
        ("1;lvl=x;xp=nan;t.damage=-1", "level 1, 0/100 XP", 0),
        ("1;lvl=2.5;xp=-5;t.damage=1.5", "level 1, 0/100 XP", 0),
        ("1;lvl=1e99;xp=1e999", "level 1, 0/100 XP", 0),
        // Unknown fields and removed talents are ignored and refunded.
        (
            "1;lvl=3;xp=5;new=1;t.gone=3;t.damage=1",
            "level 3, 5/200 XP, talent points 1",
            1,
        ),
        // Lowered max ranks.
        (
            "1;lvl=10;t.damage=99",
            "level 10, max level, talent points 6",
            3,
        ),
        // More ranks than the level pays for.
        (
            "1;lvl=2;t.damage=3;t.tough=3",
            "level 2, 0/150 XP, talent points 1",
            0,
        ),
        // Lowered max_level.
        (
            "1;lvl=15;t.damage=2",
            "level 10, max level, talent points 7",
            2,
        ),
    ];
    for (text, expected, damage) in cases {
        let server = Server::default();
        server.set("Ana", HERO, text);
        server.set("Ana", OTHER, "1;lvl=3;xp=1");
        let mut game = server.start_match_with(&max_ten);
        let said = game.level(ANA);
        assert!(said.contains(expected), "{text:?}: {said}");
        let list = texts(&game.chat(ANA, "!talents")).concat();
        assert!(
            list.contains(&format!("Damage {damage}/3")),
            "{text:?}: {list}"
        );
        server.apply(&game.kill(ANA, BOT));
        game.ctx.elapsed_secs = 10.0;
        server.apply(&game.tick());
        assert_eq!(server.get("Ana", OTHER).as_deref(), Some("1;lvl=3;xp=1"));
    }
}

#[test]
fn a_lowered_max_level_loses_no_levels() {
    let server = Server::default();
    server.set("Ana", HERO, "1;lvl=15;xp=3");
    let max_ten = SOURCE.replace("max_level      = 15", "max_level      = 10");
    let mut game = server.start_match_with(&max_ten);
    server.apply(&game.chat(ANA, "!talent 1"));
    assert_eq!(
        server.get("Ana", HERO).as_deref(),
        Some("1;lvl=15;xp=3;t.damage=1")
    );
}

#[test]
fn saves_that_are_not_text_or_are_from_a_newer_mod_are_safe() {
    let server = Server::default();
    let number = Some(ModDataValue::Integer(7));
    server
        .store
        .write("Ana", "hero-leveling", &key(HERO), number)
        .unwrap();
    assert!(server.start_match().level(ANA).contains("level 1, 0/100"));

    server.set("Ana", HERO, "2;lvl=9;shape=new");
    let mut game = server.start_match();
    assert!(game.level(ANA).ends_with("(progress is not being saved)"));
    let big = boss(&mut game, 5_000.0);
    server.apply(&game.kill(ANA, big));
    server.apply(&game.chat(ANA, "!talent 1"));
    server.apply(&game.chat(ANA, "!resetlevel yes"));
    game.ctx.elapsed_secs = 10.0;
    server.apply(&game.tick());
    assert_eq!(
        server.get("Ana", HERO).as_deref(),
        Some("2;lvl=9;shape=new")
    );
}

#[test]
fn heavy_damage_saves_only_every_few_seconds() {
    let server = Server::default();
    let mut game = server.start_match();
    let mut count = 0;
    // Ten seconds of hits on every tick.
    for tick in 0..=600 {
        game.ctx.elapsed_secs = f64::from(tick) / 60.0;
        assert!(saves(&game.damage(ANA, BOT, 1.0)).is_empty());
        let actions = game.tick();
        count += saves(&actions).len();
        server.apply(&actions);
    }
    assert!((2..=3).contains(&count), "{count} saves");
    // Nothing new, nothing saved.
    game.ctx.elapsed_secs = 100.0;
    server.apply(&game.tick());
    game.ctx.elapsed_secs = 200.0;
    assert!(saves(&game.tick()).is_empty());
}

#[test]
fn level_ups_are_saved_at_once() {
    let server = Server::default();
    let mut game = server.start_match();
    let big = boss(&mut game, 5_000.0);
    let actions = game.kill(ANA, big);
    assert_eq!(saves(&actions).len(), 2, "both players levelled");
}

#[test]
fn leaving_forgets_the_slot_and_keeps_the_save() {
    let server = Server::default();
    server.set("Ana", HERO, "1;lvl=5;xp=12");
    let mut game = server.start_match();
    game.kill(ANA, BOT);
    game.ctx.elapsed_secs = 10.0;
    assert!(saves(&game.leave(ANA)).is_empty());
    assert!(
        saves(&game.tick())
            .iter()
            .all(|save| save.0 & !0xff != ANA & !0xff)
    );
    assert_eq!(server.get("Ana", HERO).as_deref(), Some("1;lvl=5;xp=12"));
}

#[test]
fn heroes_level_separately_and_a_swap_leaves_nothing_behind() {
    let server = Server::default();
    server.set(
        "Ana",
        HERO,
        "1;lvl=7;t.damage=2;t.swift=1;t.charge=1;t.aid=1",
    );
    server.set("Ana", OTHER, "1;lvl=3;xp=20;t.tough=1");
    let mut game = server.start_match();
    close(scale(&game.spawn(ANA), "damage", ANA), 1.16);

    let (body, actions) = game.swap(ANA, OTHER);
    close(scale(&actions, "damage", body), 1.0);
    close(scale(&actions, "taken", body), 0.92);
    close(scale(&actions, "healing", body), 1.0);
    assert_eq!(scale(&actions, "speed", body), None);
    assert!(
        game.level(body)
            .ends_with("Ana - Beta: level 3, 20/200 XP, talent points 1")
    );
    // XP goes to the hero played now, also for a hit by the old body.
    server.apply(&game.kill(ANA, BOT));
    game.ctx.elapsed_secs = 10.0;
    server.apply(&game.tick());
    assert_eq!(
        server.get("Ana", OTHER).as_deref(),
        Some("1;lvl=3;xp=65;t.tough=1")
    );
    assert_eq!(
        server.get("Ana", HERO).as_deref(),
        Some("1;lvl=7;t.damage=2;t.swift=1;t.charge=1;t.aid=1")
    );

    let (body, actions) = game.swap(body, HERO);
    close(scale(&actions, "damage", body), 1.16);
    close(scale(&actions, "taken", body), 1.0);
    close(scale(&actions, "speed", body), 1.05);
}

#[test]
fn charge_and_aid_follow_the_hero() {
    let server = Server::default();
    server.set("Ana", HERO, "1;lvl=7;t.charge=1;t.aid=1");
    let mut game = server.start_match();
    game.put(ModPlayerSnapshot {
        health: 50.0,
        ..actor(BOB, "Bob", 0, 200.0)
    });
    let charged = |actions: &[ModAction]| {
        actions
            .iter()
            .any(|a| matches!(a, ModAction::AddUltCharge { .. }))
    };
    let healed =
        |actions: &[ModAction]| actions.iter().any(|a| matches!(a, ModAction::Heal { .. }));
    assert!(charged(&game.kill(ANA, BOT)));
    let ana = game.snapshot(ANA);
    assert!(healed(&game.press(&ana, "ability1")));

    let (body, _) = game.swap(ANA, OTHER);
    game.ctx.elapsed_secs = 100.0;
    assert!(!charged(&game.kill(body, BOT)));
    let ana = game.snapshot(body);
    assert!(!healed(&game.press(&ana, "ability1")));
}

#[test]
fn frequent_swaps_do_not_add_saves() {
    let server = Server::default();
    let mut game = server.start_match();
    let mut body = ANA;
    let mut count = 0;
    for tick in 0..600 {
        game.ctx.elapsed_secs = f64::from(tick) / 60.0;
        if tick % 30 == 0 {
            let hero = if tick % 60 == 0 { HERO } else { OTHER };
            let (new, actions) = game.swap(body, hero);
            assert!(saves(&actions).is_empty());
            body = new;
        }
        game.damage(body, BOT, 1.0);
        count += saves(&game.tick()).len();
    }
    // Two heroes, at most once each per five seconds.
    assert!(count <= 6, "{count} saves");
}

#[test]
fn no_hero_earns_nothing() {
    let server = Server::default();
    let mut game = server.start_match();
    let (body, _) = game.swap(ANA, 0);
    game.kill(body, BOT);
    assert!(texts(&game.chat(body, "!level"))[0].contains("pick a hero"));
    assert!(game.tick().iter().all(|a| {
        !matches!(a, ModAction::SaveData { entity, .. } if entity & !0xff == ANA & !0xff)
    }));
}

#[test]
fn reset_needs_yes_and_only_touches_your_current_hero() {
    let server = Server::default();
    for name in ["Ana", "Bob"] {
        server.set(name, HERO, "1;lvl=5;t.damage=1");
        server.set(name, OTHER, "1;lvl=3");
    }
    let mut game = server.start_match();
    let ask = game.chat(ANA, "!resetlevel");
    assert!(texts(&ask)[0].contains("!resetlevel yes"));
    assert!(saves(&ask).is_empty());

    let actions = game.chat(ANA, "!resetlevel yes");
    close(scale(&actions, "damage", ANA), 1.0);
    server.apply(&actions);
    assert_eq!(server.get("Ana", HERO), None);
    assert_eq!(server.get("Ana", OTHER).as_deref(), Some("1;lvl=3"));
    assert_eq!(
        server.get("Bob", HERO).as_deref(),
        Some("1;lvl=5;t.damage=1")
    );
    assert!(game.level(ANA).contains("level 1, 0/100"));
    assert!(game.level(BOB).contains("level 5"));
    let heroes = texts(&game.chat(ANA, "!heroes")).concat();
    assert_eq!(heroes, "[Hero] Ana: Beta 3");
}

#[test]
fn without_storage_nothing_is_saved() {
    let mut game = rich(5);
    let big = boss(&mut game, 5_000.0);
    assert!(saves(&game.kill(ANA, big)).is_empty());
    assert!(saves(&game.chat(ANA, "!talent 1")).is_empty());
    assert!(saves(&game.chat(ANA, "!respec")).is_empty());
    assert!(saves(&game.chat(ANA, "!resetlevel yes")).is_empty());
    game.kill(ANA, BOT);
    game.ctx.elapsed_secs = 10.0;
    assert!(saves(&game.tick()).is_empty());
    assert!(game.level(ANA).ends_with("(progress is not being saved)"));
    assert!(texts(&game.chat(ANA, "!heroes"))[0].contains("no hero above level 1"));
}

#[test]
fn every_hero_at_max_fits_in_the_saved_data() {
    let server = Server::default();
    let mut game = server.start_match();
    let big = boss(&mut game, 1_000_000.0);
    let heroes: Vec<u64> = (1..=40).map(|n| 0x02e0_0000_0000_0200 + n).collect();
    let mut body = ANA;
    for &hero in &heroes {
        body = game.swap(body, hero).0;
        server.apply(&game.kill(body, big));
        for talent in [1, 2, 3, 4, 5, 6].repeat(3) {
            server.apply(&game.chat(body, &format!("!talent {talent}")));
        }
    }
    for &hero in &heroes {
        let text = server.get("Ana", hero).expect("saved");
        assert!(text.starts_with("1;lvl=15;") && text.len() <= 256, "{text}");
    }

    let mut next = server.start_match();
    let said = texts(&next.chat(ANA, "!heroes"));
    assert!(said.len() <= 2, "{said:?}");
    assert!(
        said.iter().all(|line| line.chars().count() < 240),
        "{said:?}"
    );
    assert!(said[said.len() - 1].contains("more"), "{said:?}");
}
