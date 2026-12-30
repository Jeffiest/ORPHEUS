use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, atomic::AtomicBool, mpsc},
    time::Instant,
};

use orpheus_lobby::{accounts::Accounts, lobby_login::Identity, lobby_player_messages::record};

use super::*;
use crate::jam_codec::Schemas;

fn peer(
    accounts: &Accounts,
    name: &str,
    reached_ip: Ipv4Addr,
    peer_ip: Ipv4Addr,
) -> (RoomPeer, mpsc::Receiver<RoomEvent>) {
    let account = accounts.get(name).unwrap();
    let identity = Identity::for_account(account.account_lo);
    let card = record(&account.profile(), identity, 0, 0);
    let (outgoing, incoming) = mpsc::sync_channel(16);
    let peer = RoomPeer {
        login: PreparedLogin {
            account,
            identity,
            tournament: false,
        },
        card,
        can_transfer: true,
        reached_ip,
        peer_ip,
        outgoing,
        replaced: Arc::new(AtomicBool::new(false)),
    };
    (peer, incoming)
}

fn accounts(dir: &tempfile::TempDir) -> Accounts {
    Accounts::new(dir.path().join("profiles"), dir.path().join("seed.json")).unwrap()
}

/// The messages a game worker resolves at startup, with synthetic layouts.
fn game_schemas() -> Schemas {
    Schemas::from_json(
        r#"{
            "C77F6403": {
                "20300": [{"type":8,"off":1192,"size":8,"count":0,"array":false}],
                "20301": [], "20302": [], "20304": [],
                "20306": [
                    {"type":6,"off":120,"size":4,"count":0,"array":false},
                    {"type":8,"off":128,"size":8,"count":-1,"array":true}
                ]
            },
            "A7FBBD0C": {
                "21601": [], "21602": [],
                "21610": [
                    {"type":6,"off":120,"size":4,"count":0,"array":false},
                    {"type":8,"off":128,"size":8,"count":-1,"array":true}
                ]
            }
        }"#,
    )
    .unwrap()
}

#[test]
fn each_member_is_referred_to_the_address_it_reached() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = accounts(&dir);
    let local = Ipv4Addr::LOCALHOST;
    let host_vpn = Ipv4Addr::new(100, 64, 0, 1);
    let friend_vpn = Ipv4Addr::new(100, 64, 0, 2);
    let mut rooms = CustomRooms::default();
    let (host, _host_events) = peer(&accounts, "Host", local, local);
    let (friend, _friend_events) = peer(&accounts, "Friend", host_vpn, friend_vpn);
    let host_id = host.login.account.account_lo;
    let friend_id = friend.login.account.account_lo;
    let replaced = Arc::clone(&friend.replaced);
    rooms.register(host);
    rooms.register(friend);

    let referral = |id| {
        let (reached, peer) = rooms.peer_addresses(id).unwrap();
        crate::match_handoff::game_host("", reached, peer)
    };
    assert_eq!(referral(host_id), "127.0.0.1");
    assert_eq!(referral(friend_id), "100.64.0.1");

    replaced.store(true, Ordering::Release);
    assert_eq!(rooms.peer_addresses(friend_id), None);
}

#[test]
fn a_started_match_cannot_be_joined_midway() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = accounts(&dir);
    let local = Ipv4Addr::LOCALHOST;
    let mut game =
        GameService::bind(SocketAddr::from((local, 0)), Arc::new(game_schemas())).unwrap();
    let mut rooms = CustomRooms::default();
    let (owner, _owner_events) = peer(&accounts, "Owner", local, local);
    let (late, _late_events) = peer(&accounts, "Late", local, local);
    let owner_session = owner.login.identity.session[0];
    let late_session = late.login.identity.session[0];
    rooms.register(owner);
    rooms.register(late);
    rooms.create(owner_session, "Friends", &game).unwrap();
    let id = rooms.room_of(owner_session).unwrap();

    rooms.rooms.get_mut(&id).unwrap().game = Some(RoomGame {
        seats: BTreeMap::new(),
        spectator_capacity: 0,
        exit: None,
        next_check: Instant::now(),
    });
    rooms.join(late_session, id, &game).unwrap();
    assert_eq!(rooms.room_of(late_session), None);
    assert!(!rooms.join_first_open(late_session, &game).unwrap());

    // The same request succeeds once the match is over.
    rooms.rooms.get_mut(&id).unwrap().game = None;
    assert!(rooms.join_first_open(late_session, &game).unwrap());
    game.stop().unwrap();
}
