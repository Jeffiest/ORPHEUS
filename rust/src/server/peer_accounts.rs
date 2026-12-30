//! Which account each connection gets. The host's own client plays as the
//! host's saved profile; a client on another machine must bring its own name
//! (`orpheus join --name`) or plays as a guest named after its address.

use std::{
    fs,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
};

use orpheus_lobby::accounts::{account_id_for, battle_tag};

use crate::{
    accounts::{Account, Accounts, load_or_create_profile},
    bnet_rpc::Player,
    lobby_presence::PRO_ACCOUNT_BITS,
};

const DEFAULT_ACCOUNT_FILE: &str = "default_account.txt";

fn player(account_lo: u32, battle_tag: String, name: String) -> Player {
    let id = u64::from(account_lo);
    Player {
        account: id,
        game_account: id ^ PRO_ACCOUNT_BITS,
        battle_tag,
        name,
    }
}

/// Every connection is `account`: the listener for the second local client.
pub(super) fn account_player(account: Arc<Account>) -> impl Fn(SocketAddr) -> Player {
    move |_| {
        player(
            account.account_lo,
            account.battle_tag(),
            account.name.clone(),
        )
    }
}

/// The main listener: the host's own client is `host_account`, any other
/// address is a guest. A guest is made from its address alone, so a connection
/// that goes no further leaves nothing on disk.
pub(super) fn peer_player(
    host_account: Arc<Account>,
    host_ip: Ipv4Addr,
) -> impl Fn(SocketAddr) -> Player {
    move |peer| {
        let ip = match peer.ip() {
            IpAddr::V4(ip) => IpAddr::V4(ip),
            IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or(IpAddr::V6(ip), IpAddr::V4),
        };
        match ip {
            IpAddr::V4(ip) if !ip.is_loopback() && ip != host_ip => {
                let [a, b, c, d] = ip.octets();
                let name = format!("guest-{a}-{b}-{c}-{d}");
                let id = account_id_for(&name);
                player(id, battle_tag(&name, id), name)
            }
            _ => account_player(Arc::clone(&host_account))(peer),
        }
    }
}

/// Whether a login asks for the host's account from another machine. A client on
/// the host's own PC connects over loopback, or from the very address it reached.
pub(super) fn takes_host_name(
    login: &Account,
    host_account: &Account,
    reached: Ipv4Addr,
    peer: Ipv4Addr,
) -> bool {
    login.account_lo == host_account.account_lo && !peer.is_loopback() && peer != reached
}

/// The account a local client signs in to. Without `chosen` this is the profile
/// named in `default_account.txt`; the first choice is written there, so a
/// friend's profile saved later cannot become the host's.
pub(super) fn local_account(
    accounts: &Accounts,
    data: &Path,
    template: &Path,
    chosen: Option<&str>,
) -> io::Result<Arc<Account>> {
    let account = if let Some(name) = chosen.map(str::trim) {
        if name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty local account name",
            ));
        }
        accounts.get(name)?
    } else {
        default_account(accounts, data, template)?
    };
    remember_default(data, &account.name)?;
    Ok(account)
}

fn default_account(accounts: &Accounts, data: &Path, template: &Path) -> io::Result<Arc<Account>> {
    let saved = accounts.all_saved()?;
    let default = match fs::read_to_string(data.join(DEFAULT_ACCOUNT_FILE)) {
        Ok(name) => name.trim().to_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    if let Some(name) = saved
        .iter()
        .find(|name| name.eq_ignore_ascii_case(&default))
        .or(saved.first())
    {
        return accounts.get(name);
    }
    accounts.get(&load_or_create_profile(template)?.player_name)
}

fn remember_default(data: &Path, name: &str) -> io::Result<()> {
    let created = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(data.join(DEFAULT_ACCOUNT_FILE));
    match created {
        Ok(mut file) => writeln!(file, "{name}"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST_VPN: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 1);
    const FRIEND_VPN: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 2);

    fn accounts(dir: &tempfile::TempDir) -> Accounts {
        Accounts::new(dir.path().join("profiles"), dir.path().join("seed.json")).unwrap()
    }

    #[test]
    fn only_the_hosts_own_client_gets_the_host_account() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(&dir);
        let host = accounts.get("Host").unwrap();
        let lookup = peer_player(Arc::clone(&host), HOST_VPN);
        for ip in [Ipv4Addr::LOCALHOST, HOST_VPN] {
            let found = lookup(SocketAddr::from((ip, 50000)));
            assert_eq!(found.name, "Host");
            assert_eq!(found.account, u64::from(host.account_lo));
        }

        let guest = lookup(SocketAddr::from((FRIEND_VPN, 50000)));
        assert_eq!(guest.name, "guest-100-64-0-2");
        assert_eq!(guest.account, u64::from(account_id_for(&guest.name)));
        assert_eq!(guest.game_account, guest.account ^ PRO_ACCOUNT_BITS);
        assert!(guest.battle_tag.starts_with("guest-100-64-0-2#"));
        assert_eq!(accounts.all_saved().unwrap(), ["Host"]);
    }

    #[test]
    fn a_remote_login_cannot_use_the_hosts_name() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = accounts(&dir);
        let host = accounts.get("Host").unwrap();
        let shouting = accounts.get("HOST").unwrap();
        let friend = accounts.get("Bob").unwrap();
        let local = Ipv4Addr::LOCALHOST;

        assert!(takes_host_name(&host, &host, HOST_VPN, FRIEND_VPN));
        assert!(takes_host_name(&shouting, &host, HOST_VPN, FRIEND_VPN));
        assert!(!takes_host_name(&host, &host, local, local));
        assert!(!takes_host_name(&host, &host, HOST_VPN, HOST_VPN));
        assert!(!takes_host_name(&friend, &host, HOST_VPN, FRIEND_VPN));
    }

    #[test]
    fn the_default_account_stays_put_when_an_earlier_name_appears() {
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join("profile.json");
        let choose = |chosen| {
            let accounts = accounts(&dir);
            local_account(&accounts, dir.path(), &template, chosen)
                .unwrap()
                .name
                .clone()
        };
        assert_eq!(choose(Some("Zed")), "Zed");
        accounts(&dir).get("Alice").unwrap();
        assert_eq!(choose(None), "Zed");
        // An explicit choice applies to that run and leaves the default alone.
        assert_eq!(choose(Some("Alice")), "Alice");
        assert_eq!(choose(None), "Zed");
    }
}
