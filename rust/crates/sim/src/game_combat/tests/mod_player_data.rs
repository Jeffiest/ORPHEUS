//! `save_data` and `player.data` through a live room, without game files.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use super::fixture_bots;
use crate::{
    contact_world::ContactWorld,
    game_combat::{PlayerBodyState, RoomSimulation},
    game_heroes::SOLDIER,
    game_replication::BodyId,
    mod_script::{MemoryModDataStore, ModDataValue, ModHost, ModPlayerDataStore},
    mover::Mover,
    mover_settings::MoverSettings,
    vitals::Vitals,
};

const ANN: u32 = 0xa000_0100;

const SOURCE: &str = r#"
local function say(text) return { kind = "announce", text = text } end
return {
    abi = 3,
    info = { name = "Keeper", data_id = "keeper" },
    on_room_start = function(ctx)
        local out = {}
        for _, p in ipairs(ctx.players) do
            out[#out + 1] = say("start:" .. p.name .. ":" .. tostring(p.data and p.data.lives))
        end
        for _, b in ipairs(ctx.bots) do
            out[#out + 1] = say("bot:" .. tostring(b.data))
            out[#out + 1] = { kind = "save_data", entity = b.entity, key = "bot", value = true }
        end
        return out
    end,
    on_player_join = function(ctx, p)
        if p.data then
            local joins = (p.data.joins or 0) + 1
            return { { kind = "save_data", entity = p.entity, key = "joins", value = joins } }
        end
    end,
    on_player_spawn = function(ctx, p)
        if not p.data then
            return { say("spawn:nil") }
        end
        return {
            say("spawn:" .. tostring(p.data.joins) .. ":" .. tostring(p.data.lives)),
            { kind = "save_data", entity = p.entity, key = "lives", value = (p.data.lives or 0) + 1 },
        }
    end,
    on_player_leave = function(ctx, p)
        return { { kind = "save_data", entity = p.entity, key = "left", value = p.data.lives } }
    end,
    on_chat = function(ctx, sender, text)
        return { { kind = "save_data", entity = tonumber(text), key = "chat", value = sender } }
    end,
}
"#;

fn attach(
    room: &mut RoomSimulation,
    store: Option<&Arc<MemoryModDataStore>>,
) -> Arc<Mutex<ModHost>> {
    let mut host = ModHost::from_source("=keeper.lua", SOURCE).expect("load");
    if let Some(store) = store {
        let shared: Arc<dyn ModPlayerDataStore> = store.clone();
        host.set_data_store(shared);
    }
    let host = Arc::new(Mutex::new(host));
    room.set_player_names(HashMap::from([(ANN, String::from("Ann"))]));
    room.attach_mod_host(Arc::clone(&host), 1, 2);
    host
}

/// Gives the player at `owner` a new body, the way a respawn or hero swap does.
fn spawn(room: &mut RoomSimulation, owner: u32, life: u32) -> u32 {
    let id = BodyId {
        entity: owner + life,
        generation: u64::from(life),
    };
    let mover = Mover::new(
        MoverSettings::default(),
        Arc::new(ContactWorld::new(Vec::new()).unwrap()),
        [0.0, 0.0, 0.0],
        0,
        0x08,
    )
    .unwrap();
    let mut state = PlayerBodyState::new(id, owner, 0, 0, SOLDIER, mover, None, 1, None);
    state.set_test_halted_vitals(Vitals::new(200.0, 0.0, 0.0));
    room.spawn_player_body(state).unwrap();
    id.entity
}

fn saved(store: &MemoryModDataStore, key: &str) -> Option<ModDataValue> {
    let data = store.snapshot("Ann").expect("memory store");
    data.get("keeper")
        .and_then(|mod_data| mod_data.get(key))
        .cloned()
}

fn int(value: i64) -> Option<ModDataValue> {
    Some(ModDataValue::Integer(value))
}

#[test]
fn data_follows_the_player_across_bodies() {
    let store = Arc::new(MemoryModDataStore::new());
    let mut room = RoomSimulation::new(Vec::new()).unwrap();
    attach(&mut room, Some(&store));

    spawn(&mut room, ANN, 1);
    // The spawn hook already sees what the join hook saved.
    assert_eq!(room.drain_mod_chat_replies(), ["spawn:1:nil"]);
    spawn(&mut room, ANN, 2);
    assert_eq!(room.drain_mod_chat_replies(), ["spawn:1:1"]);
    assert_eq!(saved(&store, "joins"), int(1));
    assert_eq!(saved(&store, "lives"), int(2));

    room.retire_player_owner(ANN);
    assert_eq!(saved(&store, "left"), int(2));
}

#[test]
fn saves_reach_the_account_from_any_id_the_player_has_held() {
    let store = Arc::new(MemoryModDataStore::new());
    let mut room = RoomSimulation::new(Vec::new()).unwrap();
    attach(&mut room, Some(&store));
    let old = spawn(&mut room, ANN, 1);
    let current = spawn(&mut room, ANN, 2);
    let save = |room: &mut RoomSimulation, label: &str, entity: u32| {
        room.mod_dispatch_chat_from(
            Some(ANN),
            label,
            &entity.to_string(),
            5,
            Duration::from_secs(1),
        );
        saved(&store, "chat")
    };
    let text = |label: &str| Some(ModDataValue::String(label.to_owned()));

    assert_eq!(save(&mut room, "current", current), text("current"));
    assert_eq!(save(&mut room, "owner", ANN), text("owner"));
    assert_eq!(save(&mut room, "old", old), text("old"));
    // A body this player never had, and an empty seat, are dropped.
    assert_eq!(save(&mut room, "never", ANN + 9), text("old"));
    assert_eq!(save(&mut room, "stranger", 0xa000_0201), text("old"));
}

#[test]
fn a_reload_hands_on_room_start_the_saved_data_and_bots_have_none() {
    let store = Arc::new(MemoryModDataStore::new());
    let mut room = RoomSimulation::new(fixture_bots()).unwrap();
    let host = attach(&mut room, Some(&store));
    spawn(&mut room, ANN, 1);
    room.drain_mod_chat_replies();
    room.step_mod_host(&[], 1, Duration::from_millis(16));
    let first = room.drain_mod_chat_replies();
    assert_eq!(first, ["start:Ann:1", "bot:nil", "bot:nil"]);

    host.lock()
        .unwrap()
        .reload_source("=keeper.lua", &format!("{SOURCE} -- edited"))
        .expect("reload");
    store
        .write("Ann", "keeper", "lives", int(7))
        .expect("outside write");
    room.step_mod_host(&[], 2, Duration::from_millis(32));
    assert_eq!(
        room.drain_mod_chat_replies(),
        ["start:Ann:7", "bot:nil", "bot:nil"]
    );
    assert_eq!(saved(&store, "bot"), None);
}

#[test]
fn without_a_store_or_an_account_there_is_no_data() {
    let mut room = RoomSimulation::new(Vec::new()).unwrap();
    attach(&mut room, None);
    spawn(&mut room, ANN, 1);
    assert_eq!(room.drain_mod_chat_replies(), ["spawn:nil"]);

    let store = Arc::new(MemoryModDataStore::new());
    let mut room = RoomSimulation::new(Vec::new()).unwrap();
    attach(&mut room, Some(&store));
    spawn(&mut room, 0xa000_0200, 1);
    assert_eq!(room.drain_mod_chat_replies(), ["spawn:nil"]);
}
