//! `orpheus join --name`: a small Battle.net stub on the friend's own PC. The
//! client logs in to it, is given the session key `ow174:<name>`, and carries
//! that to the remote lobby, which signs it in under the name.

use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::Arc,
};

use orpheus_lobby::{
    accounts::{account_id_for, battle_tag},
    battle_tag_query,
};

use super::player_name::validate_player_name;
use crate::{
    bnet_protocol::Protocol,
    bnet_rpc::Player,
    bnet_service::{BnetService, RPC_PORT, STALL_PORT},
    lobby_presence::PRO_ACCOUNT_BITS,
};

/// Start the stub for a client that is about to join `lobby` as `name`. It
/// listens on 127.0.0.1 only, on the usual Battle.net ports when they are free.
/// Keep the returned service until the client has exited.
///
/// # Errors
/// An invalid name, a client program without Battle.net descriptors, an
/// unreachable lobby, or no loopback port to listen on.
pub fn start(exe: &Path, lobby: SocketAddrV4, name: &str) -> io::Result<BnetService> {
    validate_player_name(name)?;
    let descriptors = orpheus_assets::client::bnet_descriptors(exe)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    let protocol = Protocol::from_bytes(&descriptors)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let tag = host_battle_tag(lobby, name)?;
    listen(
        Arc::new(protocol),
        lobby,
        name,
        &tag,
        [STALL_PORT, RPC_PORT],
    )
}

/// The BattleTag the host shows for `name`, which may differ if the host has
/// renamed that profile. Asking also shows that the lobby can be reached.
fn host_battle_tag(lobby: SocketAddrV4, name: &str) -> io::Result<String> {
    let tag = battle_tag_query::ask(lobby, name).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "host unreachable at {lobby}, check TCP {}: {error}",
                lobby.port()
            ),
        )
    })?;
    if tag.is_empty() {
        return Ok(battle_tag(name, account_id_for(name)));
    }
    Ok(tag)
}

fn listen(
    protocol: Arc<Protocol>,
    lobby: SocketAddrV4,
    name: &str,
    tag: &str,
    [stall, rpc]: [u16; 2],
) -> io::Result<BnetService> {
    let bind = |stall, rpc| {
        let (name, tag) = (name.to_owned(), tag.to_owned());
        let account = u64::from(account_id_for(&name));
        BnetService::start(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, stall),
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, rpc),
            lobby,
            Arc::clone(&protocol),
            move |_| Player {
                account,
                game_account: account ^ PRO_ACCOUNT_BITS,
                battle_tag: tag.clone(),
                name: name.clone(),
            },
        )
    };
    match bind(stall, rpc) {
        // Windows reports a port reserved by another service as denied.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
            ) =>
        {
            bind(0, 0)
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::{IpAddr, SocketAddr, TcpListener, TcpStream},
        thread,
    };

    use super::*;

    // Synthetic FileDescriptorSet with only the Battle.net Header message.
    const DESCRIPTORS: &[u8] =
        b"\x0a\x99\x01\x0a\x0dfixture.proto\x12\x0cbgs.protocol\x22r\x0a\x06Header\
        \x12\x12\x0a\x0aservice_id\x18\x01\x20\x02\x28\x0d\
        \x12\x11\x0a\x09method_id\x18\x02\x20\x01\x28\x0d\
        \x12\x0d\x0a\x05token\x18\x03\x20\x02\x28\x0d\
        \x12\x0e\x0a\x06status\x18\x04\x20\x01\x28\x0d\
        \x12\x0c\x0a\x04size\x18\x05\x20\x01\x28\x0d\
        \x12\x14\x0a\x0cservice_hash\x18\x0b\x20\x01\x28\x07\x62\x06proto2";

    fn loopback() -> (TcpListener, SocketAddrV4) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            unreachable!("bound to IPv4 loopback")
        };
        (listener, address)
    }

    /// A lobby that reads one BattleTag query and sends `reply`.
    fn lobby(reply: &'static str) -> (SocketAddrV4, thread::JoinHandle<String>) {
        let (listener, address) = loopback();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut query = String::new();
            BufReader::new(&stream).read_line(&mut query).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            query
        });
        (address, worker)
    }

    #[test]
    fn takes_the_hosts_battle_tag_or_makes_the_default_one() {
        let (address, worker) = lobby("Nickname#4321\n");
        assert_eq!(host_battle_tag(address, "Bob").unwrap(), "Nickname#4321");
        assert_eq!(worker.join().unwrap(), "OW174 BATTLETAG Bob\n");

        let (address, worker) = lobby("");
        assert_eq!(
            host_battle_tag(address, "Bob").unwrap(),
            battle_tag("Bob", account_id_for("Bob"))
        );
        worker.join().unwrap();
    }

    #[test]
    fn says_which_port_to_check_when_the_host_is_unreachable() {
        let (listener, address) = loopback();
        drop(listener);
        let error = host_battle_tag(address, "Bob").unwrap_err().to_string();
        assert!(error.contains("host unreachable"), "{error}");
        assert!(
            error.contains(&format!("check TCP {}", address.port())),
            "{error}"
        );
    }

    #[test]
    fn listens_on_loopback_and_moves_off_a_taken_port() {
        let protocol = Arc::new(Protocol::from_bytes(DESCRIPTORS).unwrap());
        let (_taken, address) = loopback();
        let remote = SocketAddrV4::new(Ipv4Addr::new(100, 64, 0, 1), 3724);
        let mut stub = listen(protocol, remote, "Bob", "Bob#1234", [address.port(), 0]).unwrap();
        for listener in [stub.stall_addr(), stub.rpc_addr()] {
            assert_eq!(listener.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
            assert_ne!(listener.port(), address.port());
            TcpStream::connect(listener).unwrap();
        }
        stub.stop().unwrap();
    }

    #[test]
    fn rejects_a_bad_name_before_reading_the_client_program() {
        let remote = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 3724);
        let error = start(Path::new("no-such-program"), remote, "bot")
            .err()
            .expect("reserved name");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
