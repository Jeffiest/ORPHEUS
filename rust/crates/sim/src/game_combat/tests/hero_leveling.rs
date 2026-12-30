//! `assets/mods/hero_leveling.lua` in a live room, without game files.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    contact_world::ContactWorld,
    game_combat::{PlayerBodyState, RoomSimulation},
    game_heroes::{SOLDIER, TRACER},
    game_replication::BodyId,
    mod_script::{MemoryModDataStore, ModHost, ModPlayerDataStore},
    mover::Mover,
    mover_settings::MoverSettings,
    vitals::{Death, Vitals},
};

const SOURCE: &str = include_str!("../../../../../../assets/mods/hero_leveling.lua");
const ANA_SLOT: u32 = 0xa000_0100;
const BOB_SLOT: u32 = 0xa000_0200;

fn spawn(room: &mut RoomSimulation, slot: u32, team: u8, life: u32) -> BodyId {
    spawn_as(room, SOLDIER, slot, team, life)
}

fn spawn_as(room: &mut RoomSimulation, hero: u64, slot: u32, team: u8, life: u32) -> BodyId {
    let id = BodyId {
        entity: slot + life,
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
    let mut state = PlayerBodyState::new(id, slot, 0, team, hero, mover, None, 1, None);
    state.set_test_halted_vitals(Vitals::new(1_000.0, 0.0, 0.0));
    room.spawn_player_body(state).unwrap();
    id
}

/// Health Bob loses to a 100 damage hit from `attacker`.
fn hit(room: &mut RoomSimulation, attacker: BodyId, bob: BodyId) -> f64 {
    let health = |room: &RoomSimulation| room.player_body(bob).unwrap().vitals().unwrap().total();
    let before = health(room);
    let source = Death {
        time: 1.0,
        frame: 62,
        killer: attacker.entity,
    };
    room.apply_test_damage(bob.entity, 100.0, source, Duration::from_secs(1))
        .unwrap();
    before - health(room)
}

#[test]
fn damage_talent_changes_real_damage_and_survives_respawn() {
    let source = SOURCE.replace("start_points   = 0", "start_points   = 3");
    let host = ModHost::from_source("=hero_leveling.lua", &source).unwrap();
    let mut room = RoomSimulation::new(Vec::new()).unwrap();
    room.set_player_names(HashMap::from([(ANA_SLOT, String::from("Ana"))]));
    room.attach_mod_host(Arc::new(Mutex::new(host)), 1, 2);
    let ana = spawn(&mut room, ANA_SLOT, 0, 1);
    let bob = spawn(&mut room, BOB_SLOT, 1, 1);
    assert_eq!(hit(&mut room, ana, bob), 100.0);

    let replies = room.mod_dispatch_chat_from(
        Some(ANA_SLOT),
        "Ana",
        "!talent 1",
        62,
        Duration::from_secs(1),
    );
    assert!(replies[0].contains("Damage 1/3"), "{replies:?}");
    assert!((hit(&mut room, ana, bob) - 108.0).abs() < 1e-6);

    let reborn = spawn(&mut room, ANA_SLOT, 0, 2);
    assert!((hit(&mut room, reborn, bob) - 108.0).abs() < 1e-6);
}

#[test]
fn talents_are_per_hero_and_survive_into_the_next_match() {
    let store: Arc<dyn ModPlayerDataStore> = Arc::new(MemoryModDataStore::new());
    let source = SOURCE.replace("start_points   = 0", "start_points   = 3");
    let start = || {
        let mut host = ModHost::from_source("=hero_leveling.lua", &source).unwrap();
        host.set_data_store(Arc::clone(&store));
        let mut room = RoomSimulation::new(Vec::new()).unwrap();
        room.set_player_names(HashMap::from([(ANA_SLOT, String::from("Ana"))]));
        room.attach_mod_host(Arc::new(Mutex::new(host)), 1, 2);
        let ana = spawn(&mut room, ANA_SLOT, 0, 1);
        let bob = spawn(&mut room, BOB_SLOT, 1, 1);
        (room, ana, bob)
    };

    let (mut room, ana, bob) = start();
    room.mod_dispatch_chat_from(
        Some(ANA_SLOT),
        "Ana",
        "!talent 1",
        62,
        Duration::from_secs(1),
    );
    assert!((hit(&mut room, ana, bob) - 108.0).abs() < 1e-6);
    let swapped = spawn_as(&mut room, TRACER, ANA_SLOT, 0, 2);
    assert_eq!(hit(&mut room, swapped, bob), 100.0);
    let back = spawn(&mut room, ANA_SLOT, 0, 3);
    assert!((hit(&mut room, back, bob) - 108.0).abs() < 1e-6);

    let (mut room, ana, bob) = start();
    assert!((hit(&mut room, ana, bob) - 108.0).abs() < 1e-6);
}
