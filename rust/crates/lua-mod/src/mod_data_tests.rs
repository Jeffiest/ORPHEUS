use super::*;

const SAVE: &str = r#"
return {
    abi = 3,
    info = { name = "Saver", data_id = "saver" },
    on_player_join = function(ctx, player)
        return {
            { kind = "save_data", entity = player.entity, key = "flag", value = true },
            { kind = "save_data", entity = player.entity, key = "xp", value = 120 },
            { kind = "save_data", entity = player.entity, key = "ratio", value = 0.5 },
            { kind = "save_data", entity = player.entity, key = "title", value = "hero", mod_id = "other" },
            { kind = "save_data", entity = player.entity, key = "gone" },
        }
    end,
    on_damage = function(ctx, event)
        return { actions = { { kind = "save_data", entity = event.attacker, key = "hits", value = 1 } } }
    end,
}
"#;

/// Reports `player.data` through a chat action so tests can read it back.
const PROBE: &str = r#"
return {
    abi = 3,
    info = { name = "Probe", data_id = "probe" },
    on_player_join = function(ctx, player)
        if player.data == nil then
            return { { kind = "announce", text = "nil" } }
        end
        local seen = {}
        for key, value in pairs(player.data) do
            seen[#seen + 1] = key .. "=" .. tostring(value)
        end
        table.sort(seen)
        player.data.xp = 999
        local first = ctx.players[1]
        local again = first and first.data and first.data.xp
        return { { kind = "announce", text = table.concat(seen, ",") .. "|" .. tostring(again) } }
    end,
}
"#;

fn player(data: Option<ModAccountData>) -> ModPlayerSnapshot {
    ModPlayerSnapshot {
        entity: 7,
        data: data.map(Arc::new),
        ..ModPlayerSnapshot::default()
    }
}

fn join(script: &ModScript, player: &ModPlayerSnapshot) -> Result<Vec<ModAction>, ModScriptError> {
    let ctx = ModRoomContext {
        players: vec![player.clone()],
        ..ModRoomContext::default()
    };
    script.on_player_join_with_world(&ctx, player, &EmptyModWorldView)
}

fn announced(actions: Vec<ModAction>) -> String {
    match actions.as_slice() {
        [ModAction::Announce { text }] => text.clone(),
        other => panic!("expected one announcement, got {other:?}"),
    }
}

fn script_with_id(id: &str) -> String {
    format!("return {{ abi = 3, info = {{ data_id = {id} }} }}")
}

#[test]
fn saved_values_keep_their_types_and_the_host_stamps_the_mod_id() {
    let script = ModScript::from_source("save.lua", SAVE).expect("load");
    let actions = join(&script, &player(None)).expect("join");
    let saved: Vec<(&str, &str, Option<ModDataValue>)> = actions
        .iter()
        .map(|action| match action {
            ModAction::SaveData {
                entity: 7,
                mod_id,
                key,
                value,
            } => (mod_id.as_str(), key.as_str(), value.clone()),
            other => panic!("unexpected action {other:?}"),
        })
        .collect();
    assert_eq!(
        saved,
        vec![
            ("saver", "flag", Some(ModDataValue::Bool(true))),
            ("saver", "xp", Some(ModDataValue::Integer(120))),
            ("saver", "ratio", Some(ModDataValue::Number(0.5))),
            ("saver", "title", Some(ModDataValue::String("hero".into()))),
            ("saver", "gone", None),
        ]
    );
}

#[test]
fn on_damage_actions_are_stamped_too() {
    let script = ModScript::from_source("save.lua", SAVE).expect("load");
    let event = ModDamageEvent {
        attacker: 7,
        victim: 8,
        damage: 10.0,
        headshot: false,
        melee: false,
        ability_slot: 0,
    };
    let outcome = script
        .on_damage(&ModRoomContext::default(), &event)
        .expect("damage");
    assert!(matches!(
        outcome.actions.as_slice(),
        [ModAction::SaveData { mod_id, .. }] if mod_id == "saver"
    ));
}

#[test]
fn saving_without_a_data_id_is_an_invalid_action() {
    let source = SAVE.replace(r#", data_id = "saver""#, "");
    let script = ModScript::from_source("save.lua", &source).expect("load");
    assert!(matches!(
        join(&script, &player(None)),
        Err(ModScriptError::InvalidAction(_))
    ));
}

#[test]
fn malformed_saves_are_invalid_actions() {
    for body in [
        "entity = 1, value = 1",
        r#"entity = 1, key = "", value = 1"#,
        r#"entity = 1, key = string.rep("k", 65), value = 1"#,
        r#"entity = 1, key = "k", value = {}"#,
        r#"entity = 1, key = "k", value = 1 / 0"#,
        r#"entity = 1, key = "k", value = string.rep("v", 257)"#,
        r#"key = "k", value = 1"#,
    ] {
        let source = format!(
            r#"return {{ abi = 3, info = {{ data_id = "a" }},
                on_tick = function() return {{ {{ kind = "save_data", {body} }} }} end }}"#
        );
        let script = ModScript::from_source("bad.lua", &source).expect("load");
        let result = script.on_tick(&ModRoomContext::default(), 0.016);
        assert!(
            matches!(result, Err(ModScriptError::InvalidAction(_))),
            "{body}: {result:?}"
        );
    }
}

#[test]
fn player_data_is_a_private_copy_of_the_scripts_own_namespace() {
    let script = ModScript::from_source("probe.lua", PROBE).expect("load");
    let mut data = ModAccountData::new();
    apply_mod_data_write(&mut data, "probe", "xp", Some(ModDataValue::Integer(5))).expect("xp");
    apply_mod_data_write(&mut data, "other", "xp", Some(ModDataValue::Integer(50))).expect("other");
    let holder = player(Some(data));

    // Writing to `player.data` does not reach `ctx.players`, let alone the snapshot.
    assert_eq!(announced(join(&script, &holder).expect("join")), "xp=5|5");
    assert_eq!(
        announced(join(&script, &player(Some(ModAccountData::new()))).expect("new")),
        "|nil"
    );
    assert_eq!(announced(join(&script, &player(None)).expect("bot")), "nil");
}

#[test]
fn scripts_without_a_data_id_never_see_data() {
    let source = PROBE.replace(r#", data_id = "probe""#, "");
    let script = ModScript::from_source("probe.lua", &source).expect("load");
    let holder = player(Some(ModAccountData::new()));
    assert_eq!(announced(join(&script, &holder).expect("join")), "nil");
}

#[test]
fn the_save_feature_is_advertised_without_an_abi_bump() {
    let script = ModScript::from_source(
        "feature.lua",
        r#"return { abi = 3, on_tick = function()
            return { { kind = "announce", text = tostring(OW.FEATURES.save_data) } }
        end }"#,
    )
    .expect("load");
    let actions = script
        .on_tick(&ModRoomContext::default(), 0.016)
        .expect("tick");
    assert_eq!(announced(actions), "true");
    assert_eq!(MOD_ABI_VERSION, 3);
}

#[test]
fn data_ids_are_validated_at_load() {
    for good in ["a", "7", "hero_leveling.v2-x", &"a".repeat(48)] {
        let script = ModScript::from_source("id.lua", &script_with_id(&format!("\"{good}\"")))
            .unwrap_or_else(|error| panic!("{good}: {error}"));
        assert_eq!(script.info().data_id.as_deref(), Some(good));
    }
    let long = format!("\"{}\"", "a".repeat(49));
    for bad in [
        "\"\"", "\"A\"", "\"_a\"", "\".a\"", "\"a b\"", "\" a\"", "\"a/b\"", "12", "true", &long,
    ] {
        let result = ModScript::from_source("id.lua", &script_with_id(bad));
        assert!(
            matches!(result, Err(ModScriptError::InvalidAbi(_))),
            "{bad} must not load"
        );
    }
}

#[test]
fn two_mods_may_not_share_a_data_id() {
    let a = script_with_id("\"same\"");
    let b = format!("{a} -- second");
    assert!(ModHost::from_sources(&[("a.lua", &a), ("b.lua", &b)]).is_err());
    let other = script_with_id("\"other\"");
    assert!(ModHost::from_sources(&[("a.lua", &a), ("b.lua", &other)]).is_ok());
}

#[test]
fn a_reload_with_a_duplicate_id_keeps_the_old_mods_and_the_store() {
    let dir = std::env::temp_dir().join(format!("orpheus-mod-data-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let paths = [dir.join("a.lua"), dir.join("b.lua")];
    std::fs::write(&paths[0], script_with_id("\"a\"")).expect("write a");
    std::fs::write(&paths[1], script_with_id("\"b\"")).expect("write b");
    let mut host = ModHost::from_files(&paths).expect("load");
    host.set_data_store(Arc::new(MemoryModDataStore::new()));
    let before = host.status(false);

    std::fs::write(&paths[1], script_with_id("\"a\"")).expect("rewrite b");
    assert!(ModHost::from_files(&paths).is_err());
    assert!(host.reload_file().is_err());
    assert_eq!(host.status(false), before);

    std::fs::write(&paths[1], script_with_id("\"c\"")).expect("rewrite b");
    assert!(host.reload_file().expect("reload").changed);
    assert!(host.data_store().is_some());
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn the_store_isolates_accounts_and_mods_and_deletes_keys() {
    let store = MemoryModDataStore::new();
    let one = Some(ModDataValue::Integer(1));
    store.write("ann", "a", "xp", one.clone()).expect("a");
    let held = store.snapshot("ann").expect("snapshot");
    store.write("ann", "b", "xp", one.clone()).expect("b");
    store.write("ann", "a", "xp", None).expect("delete");

    assert_eq!(held.len(), 1, "a snapshot does not change under its holder");
    let now = store.snapshot("ann").expect("snapshot");
    assert!(!now.contains_key("a") && now.contains_key("b"));
    assert!(store.snapshot("bob").expect("new account").is_empty());
    assert_eq!(
        store.write("ann", "Bad Id", "xp", one),
        Err(ModDataError::InvalidModId("Bad Id".into()))
    );
}

#[test]
fn the_store_enforces_key_value_and_size_limits() {
    let store = MemoryModDataStore::new();
    let int = |n| Some(ModDataValue::Integer(n));
    let text = |len| Some(ModDataValue::String("v".repeat(len)));
    let write = |id: &str, key: &str, value| store.write("ann", id, key, value);

    assert_eq!(write("a", "", int(1)), Err(ModDataError::InvalidKey(0)));
    assert_eq!(
        write("a", &"k".repeat(65), int(1)),
        Err(ModDataError::InvalidKey(65))
    );
    assert_eq!(
        write("a", "s", text(257)),
        Err(ModDataError::StringTooLong(257))
    );
    assert_eq!(
        write("a", "n", Some(ModDataValue::Number(f64::NAN))),
        Err(ModDataError::NonFiniteNumber)
    );

    for n in 0..64 {
        write("a", &format!("k{n}"), int(n)).expect("within the key limit");
    }
    assert_eq!(write("a", "extra", int(1)), Err(ModDataError::TooManyKeys));
    write("a", "k0", int(2)).expect("overwriting is not a new key");
    write("a", "k1", None).expect("delete");
    write("a", "extra", int(1)).expect("room again");

    // 31 entries of 2 + 256 bytes leave 194 of the 8192.
    for n in 0..31 {
        write("b", &format!("{n:02}"), text(256)).expect("within the size limit");
    }
    assert_eq!(write("b", "xx", text(193)), Err(ModDataError::TooLarge));
    write("b", "xx", text(192)).expect("exactly 8 KiB");
    write("b", "00", text(256)).expect("replacing frees the old value first");
    assert_eq!(write("b", "y", int(1)), Err(ModDataError::TooLarge));
    assert_eq!(store.snapshot("ann").expect("data")["b"].len(), 32);
}

#[test]
fn the_documented_example_saves_kill_xp() {
    let doc = include_str!("../../../../docs/LUA_MOD_API.md").replace("\r\n", "\n");
    let section = doc.split("## Saved Player Data").nth(1).expect("section");
    let source = section
        .split("```lua\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("example");
    let script = ModScript::from_source("kill_xp.lua", source).expect("load");

    let mut data = ModAccountData::new();
    apply_mod_data_write(&mut data, "kill_xp", "xp", Some(ModDataValue::Integer(30))).expect("xp");
    let body = ModPlayerSnapshot {
        entity: 0xa000_0101,
        ..player(Some(data))
    };
    join(&script, &body).expect("join");
    let kill = ModKillEvent {
        killer: 0xa000_0102,
        victim: 0xc000_1000,
        headshot: false,
    };
    let actions = script
        .on_kill(&ModRoomContext::default(), &kill)
        .expect("kill");
    assert!(matches!(
        actions.first(),
        Some(ModAction::SaveData {
            value: Some(ModDataValue::Integer(40)),
            ..
        })
    ));
}
