//! Behaviour of `assets/mods/friends_starter.lua`, through the public host API.

use orpheus_lua_mod::{ModAction, ModPlayerSnapshot, ModRoomContext, ModRules, ModScript};

const SOURCE: &str = include_str!("../../../../assets/mods/friends_starter.lua");

fn load(source: &str) -> ModScript {
    ModScript::from_source("=friends_starter.lua", source).unwrap()
}

fn player(entity: u32, name: &str) -> ModPlayerSnapshot {
    ModPlayerSnapshot {
        entity,
        name: name.to_owned(),
        health: 50.0,
        max_health: 200.0,
        alive: true,
        ..ModPlayerSnapshot::default()
    }
}

fn match_ctx(script: &ModScript) -> ModRoomContext {
    ModRoomContext {
        rules: script.rules(),
        sender_entity: Some(7),
        players: vec![player(3, "Other"), player(7, "Ana")],
        player_count: 2,
        ..ModRoomContext::default()
    }
}

fn chat(script: &ModScript, ctx: &ModRoomContext, text: &str) -> Vec<ModAction> {
    script.on_chat(ctx, "Ana", text).unwrap()
}

fn say(text: &str) -> ModAction {
    ModAction::BroadcastChat {
        text: format!("[Friends] {text}"),
    }
}

fn rule(key: &str, value: f64) -> ModAction {
    ModAction::SetRoomRule {
        key: key.to_owned(),
        value,
    }
}

fn only_reply(actions: &[ModAction]) -> &str {
    match actions {
        [ModAction::BroadcastChat { text }] => text,
        other => panic!("expected one chat reply, got {other:?}"),
    }
}

#[test]
fn loads_with_starting_rules() {
    let script = load(SOURCE);
    assert_eq!(script.abi_version(), 2);
    assert_eq!(script.info().name, "Friends Starter");
    assert_eq!(
        script.rules(),
        ModRules {
            gravity_scale: 0.7,
            speed_scale: 1.2,
            cooldown_scale: 0.5,
            ..ModRules::default()
        }
    );
}

#[test]
fn help_and_settings_reply_with_current_values() {
    let script = load(SOURCE);
    let mut ctx = match_ctx(&script);

    let help = chat(&script, &ctx, "!help");
    for name in [
        "!help",
        "!settings",
        "!grav",
        "!speed",
        "!cd",
        "!reset",
        "!heal",
        "!ult",
    ] {
        assert!(only_reply(&help).contains(name), "help lacks {name}");
    }

    ctx.rules.gravity_scale = 2.0;
    ctx.rules.friendly_fire = true;
    assert_eq!(
        chat(&script, &ctx, "!settings"),
        [say(
            "Now: gravity 2, speed 1.2, cooldowns 0.5, damage 1, healing 1, \
             ult charge 1, time 1, friendly fire on"
        )]
    );
}

#[test]
fn number_commands_set_and_clamp() {
    let script = load(SOURCE);
    let ctx = match_ctx(&script);
    for (text, key, value) in [
        ("!grav 0.4", "gravity_scale", 0.4),
        ("!GRAV 0", "gravity_scale", 0.1),
        ("!grav 99", "gravity_scale", 5.0),
        ("!speed 2", "speed_scale", 2.0),
        ("!speed -4", "speed_scale", 0.2),
        ("!speed 100", "speed_scale", 3.0),
        ("!cd 1", "cooldown_scale", 1.0),
        ("!cd 0", "cooldown_scale", 0.1),
        ("  !cd   50  ", "cooldown_scale", 5.0),
    ] {
        let actions = chat(&script, &ctx, text);
        assert_eq!(actions.len(), 2, "{text}");
        assert_eq!(actions[0], rule(key, value), "{text}");
    }
}

#[test]
fn bad_numbers_reply_with_usage() {
    let script = load(SOURCE);
    let ctx = match_ctx(&script);
    for name in ["!grav", "!speed", "!cd"] {
        for tail in [
            "", " fast", " nan", " inf", " -inf", " 1e999", " -1e999", " 1 2",
        ] {
            let text = format!("{name}{tail}");
            let actions = chat(&script, &ctx, &text);
            assert!(
                only_reply(&actions).starts_with(&format!("[Friends] Usage: {name} <")),
                "{text}"
            );
        }
    }
}

#[test]
fn reset_restores_every_setting() {
    let script = load(SOURCE);
    let mut ctx = match_ctx(&script);
    ctx.rules.gravity_scale = 3.0;
    let actions = chat(&script, &ctx, "!reset");
    assert_eq!(
        actions[..actions.len() - 1],
        [
            rule("gravity_scale", 0.7),
            rule("speed_scale", 1.2),
            rule("cooldown_scale", 0.5),
            rule("damage_scale", 1.0),
            rule("healing_scale", 1.0),
            rule("ult_charge_scale", 1.0),
            rule("time_scale", 1.0),
            rule("friendly_fire", 0.0),
        ]
    );
}

#[test]
fn editing_the_settings_block_drives_rules_and_reset() {
    let edited = SOURCE
        .replace("gravity       = 0.7", "gravity       = 0.3")
        .replace("friendly_fire = false", "friendly_fire = true")
        .replace("speed         = 1.2", "speed         = 50")
        .replace("cooldowns     = 0.5", "cooldowns     = 0");
    let script = load(&edited);
    let rules = script.rules();
    assert_eq!(rules.gravity_scale, 0.3);
    assert_eq!(rules.speed_scale, 3.0);
    assert_eq!(rules.cooldown_scale, 0.1);
    assert!(rules.friendly_fire);

    let actions = chat(&script, &match_ctx(&script), "!reset");
    assert!(actions.contains(&rule("gravity_scale", 0.3)));
    assert!(actions.contains(&rule("friendly_fire", 1.0)));
}

#[test]
fn heal_and_ult_target_only_the_sender() {
    let script = load(SOURCE);
    let ctx = match_ctx(&script);
    assert_eq!(
        chat(&script, &ctx, "!heal"),
        [
            ModAction::SetHealth {
                entity: 7,
                health: 200.0
            },
            say("Ana healed.")
        ]
    );
    assert_eq!(
        chat(&script, &ctx, "!ult"),
        [
            ModAction::SetUltCharge {
                entity: 7,
                percent: 100.0
            },
            say("Ana's ultimate is ready.")
        ]
    );
}

#[test]
fn heal_never_lowers_health_and_needs_a_living_player() {
    let script = load(SOURCE);
    let mut ctx = match_ctx(&script);
    ctx.players[1].health = 250.0;
    only_reply(&chat(&script, &ctx, "!heal"));
    ctx.players[1].alive = false;
    only_reply(&chat(&script, &ctx, "!heal"));
    only_reply(&chat(&script, &ctx, "!ult"));
}

#[test]
fn unknown_sender_never_falls_back_to_another_player() {
    let script = load(SOURCE);
    let mut ctx = match_ctx(&script);
    // The server's last-resort guess: somebody else's entity.
    ctx.sender_entity = Some(3);
    for text in ["!heal", "!ult"] {
        assert!(only_reply(&chat(&script, &ctx, text)).contains("can't tell"));
    }
}

#[test]
fn lobby_chat_changes_nothing() {
    let script = load(SOURCE);
    let ctx = ModRoomContext::default();
    for text in [
        "!settings",
        "!grav 2",
        "!speed 2",
        "!cd 2",
        "!reset",
        "!heal",
        "!ult",
    ] {
        assert!(only_reply(&chat(&script, &ctx, text)).contains("Join a match"));
    }
    assert!(only_reply(&chat(&script, &ctx, "!help")).contains("Commands"));
}

#[test]
fn ordinary_chat_does_nothing() {
    let script = load(SOURCE);
    let ctx = match_ctx(&script);
    for text in ["", "   ", "hello", "gg !grav 2", "!nope", "!gravity 2"] {
        assert!(chat(&script, &ctx, text).is_empty(), "{text:?}");
    }
}
