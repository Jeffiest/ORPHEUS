use std::{sync::Arc, time::Duration};

use super::*;
use crate::game_combat::RoomSimulation;

const SOON: Duration = Duration::from_millis(30);
const NEVER: Duration = Duration::from_secs(3_600);

fn store(data: &Path, delay: Duration) -> DiskModDataStore {
    DiskModDataStore::start(data, delay).unwrap()
}

fn path_of(data: &Path, name: &str) -> PathBuf {
    file_path(&data.join(DIRECTORY), account_id_for(name))
}

fn int(value: i64) -> Option<ModDataValue> {
    Some(ModDataValue::Integer(value))
}

fn set(store: &DiskModDataStore, name: &str, key: &str, value: Option<ModDataValue>) {
    store.write(name, "keeper", key, value).unwrap();
}

fn get(store: &DiskModDataStore, name: &str, key: &str) -> Option<ModDataValue> {
    let data = store.snapshot(name)?;
    data.get("keeper").and_then(|m| m.get(key)).cloned()
}

/// Waits for the writer thread, failing after a few seconds.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "never: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn seed(data: &Path, name: &str, text: &str) -> PathBuf {
    let path = path_of(data, name);
    fs::create_dir_all(data.join(DIRECTORY)).unwrap();
    fs::write(&path, text).unwrap();
    path
}

fn listing(data: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(data.join(DIRECTORY))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn every_type_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let values = [
        ("flag", ModDataValue::Bool(true)),
        ("whole", ModDataValue::Integer(5)),
        ("big", ModDataValue::Integer(i64::MIN)),
        ("float", ModDataValue::Number(5.0)),
        ("part", ModDataValue::Number(-2.5)),
        ("huge", ModDataValue::Number(1e300)),
        ("text", ModDataValue::String("\u{e9} \"quoted\"\n".into())),
    ];
    let first = store(dir.path(), NEVER);
    first.load("Ann");
    for (key, value) in &values {
        set(&first, "Ann", key, Some(value.clone()));
    }
    first.stop().unwrap();

    let second = store(dir.path(), NEVER);
    second.load("Ann");
    for (key, value) in &values {
        assert_eq!(get(&second, "Ann", key).as_ref(), Some(value), "{key}");
    }
    let text = fs::read_to_string(path_of(dir.path(), "Ann")).unwrap();
    assert!(text.contains("\"version\": 1") && text.contains("\"account\": \"Ann\""));
}

#[test]
fn a_new_account_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), SOON);
    assert_eq!(store.snapshot("Ann"), None, "not loaded yet");
    assert!(store.write("Ann", "keeper", "k", int(1)).is_err());
    store.load("Ann");
    assert_eq!(
        store.snapshot("Ann").as_deref(),
        Some(&ModAccountData::new())
    );
    set(&store, "Ann", "missing", None);
    store.stop().unwrap();
    assert!(!dir.path().join(DIRECTORY).exists());
}

#[test]
fn changes_are_saved_together_after_a_delay() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), Duration::from_millis(500));
    store.load("Ann");
    set(&store, "Ann", "a", int(1));
    let path = path_of(dir.path(), "Ann");
    assert!(!path.exists(), "written on the caller's thread");
    set(&store, "Ann", "b", int(2));
    wait_until("the file appears", || path.exists());
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"a\": 1") && text.contains("\"b\": 2"),
        "{text}"
    );
    assert_eq!(listing(dir.path()).len(), 1, "no temporary files left");
}

#[test]
fn stopping_saves_at_once_and_refuses_later_writes() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), NEVER);
    store.load("Ann");
    set(&store, "Ann", "a", int(1));
    store.stop().unwrap();
    store.stop().unwrap();
    assert!(path_of(dir.path(), "Ann").exists());
    assert!(store.write("Ann", "keeper", "a", int(2)).is_err());
}

#[test]
fn a_damaged_file_is_set_aside() {
    for damage in [
        "not json",
        "{}",
        r#"{"version":1,"account":"Ann","mods":{"keeper":{"k":[1]}}}"#,
        r#"{"version":1,"account":"Ann","mods":{"Bad Id":{"k":1}}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = seed(dir.path(), "Ann", damage);
        let store = store(dir.path(), NEVER);
        store.load("Ann");
        assert_eq!(
            store.snapshot("Ann").as_deref(),
            Some(&ModAccountData::new())
        );
        assert!(!path.exists(), "{damage}");
        let names = listing(dir.path());
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].contains(".corrupt.") && names[0].ends_with(".json.bak"));
        let kept = fs::read_to_string(dir.path().join(DIRECTORY).join(&names[0])).unwrap();
        assert_eq!(kept, damage);
    }
}

#[test]
fn files_that_are_not_ours_to_change_are_left_alone() {
    let newer = r#"{"version":2,"account":"Ann","shape":"unknown"}"#;
    let other = r#"{"version":1,"account":"Zed","mods":{}}"#;
    for text in [newer, other] {
        let dir = tempfile::tempdir().unwrap();
        let path = seed(dir.path(), "Ann", text);
        let store = store(dir.path(), SOON);
        store.load("Ann");
        assert_eq!(store.snapshot("Ann"), None);
        assert!(store.write("Ann", "keeper", "k", int(1)).is_err());
        store.stop().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(listing(dir.path()).len(), 1);
    }
}

#[test]
fn a_file_that_cannot_be_read_is_unavailable_until_the_next_login() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_of(dir.path(), "Ann");
    fs::create_dir_all(&path).unwrap();
    let store = store(dir.path(), NEVER);
    store.load("Ann");
    assert_eq!(store.snapshot("Ann"), None);
    fs::remove_dir(&path).unwrap();
    store.load("Ann");
    assert!(store.snapshot("Ann").is_some());
}

#[test]
fn a_failed_save_is_retried_and_memory_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), SOON);
    store.load("Ann");
    let blocker = dir.path().join(DIRECTORY);
    fs::write(&blocker, "a file where the folder should be").unwrap();
    set(&store, "Ann", "a", int(1));
    thread::sleep(SOON * 4);
    assert_eq!(get(&store, "Ann", "a"), int(1));
    store.load("Ann");
    assert_eq!(get(&store, "Ann", "a"), int(1), "a new login keeps memory");
    fs::remove_file(&blocker).unwrap();
    wait_until("the retry succeeds", || path_of(dir.path(), "Ann").exists());
    store.stop().unwrap();
}

#[test]
fn stopping_reports_what_could_not_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), NEVER);
    store.load("Ann");
    fs::write(dir.path().join(DIRECTORY), "in the way").unwrap();
    set(&store, "Ann", "a", int(1));
    let error = store.stop().unwrap_err();
    assert!(error.to_string().contains("Ann"), "{error}");
}

#[test]
fn two_rooms_share_one_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(store(dir.path(), Duration::from_millis(1)));
    store.load("Ann");
    let rooms: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|room| {
            let store = Arc::clone(&store);
            thread::spawn(move || {
                for n in 0..200 {
                    set(&store, "Ann", &format!("{room}{}", n % 20), int(n));
                    set(&store, "Ann", "both", int(n));
                }
            })
        })
        .collect();
    for room in rooms {
        room.join().unwrap();
    }
    set(&store, "Ann", "both", int(-1));
    store.stop().unwrap();

    let reread = self::store(dir.path(), NEVER);
    reread.load("Ann");
    assert_eq!(get(&reread, "Ann", "both"), int(-1));
    assert_eq!(get(&reread, "Ann", "a19"), int(199));
    assert_eq!(get(&reread, "Ann", "b19"), int(199));
}

#[test]
fn names_ignore_case_like_accounts_do() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), NEVER);
    store.load("Bob");
    set(&store, "bob", "a", int(1));
    store.load("BOB");
    assert_eq!(get(&store, " BOB ", "a"), int(1));
    store.stop().unwrap();

    let again = self::store(dir.path(), NEVER);
    again.load("bOb");
    assert_eq!(get(&again, "bOb", "a"), int(1));
}

#[test]
fn a_room_saves_to_disk_and_a_reload_keeps_the_store() {
    const ANN: u32 = 0xa000_0100;
    const SOURCE: &str = r#"
return {
    abi = 3,
    info = { name = "Keeper", data_id = "keeper" },
    on_chat = function(ctx, sender, text)
        return { { kind = "save_data", entity = 0xa0000100, key = "said", value = text } }
    end,
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let mut host = ModHost::from_source("=keeper.lua", SOURCE).unwrap();
    let store = DiskModDataStore::attach(&mut host, dir.path()).unwrap();
    store.load("Ann");
    host.reload_source("=keeper.lua", &format!("{SOURCE} -- edited"))
        .unwrap();
    assert!(host.data_store().is_some());

    let mut room = RoomSimulation::new(Vec::new()).unwrap();
    room.set_player_names(HashMap::from([(ANN, String::from("Ann"))]));
    room.attach_mod_host(Arc::new(Mutex::new(host)), 1, 2);
    room.mod_dispatch_chat_from(Some(ANN), "Ann", "hello", 5, Duration::from_secs(1));
    store.stop().unwrap();

    let text = fs::read_to_string(path_of(dir.path(), "Ann")).unwrap();
    assert!(text.contains("\"said\": \"hello\""), "{text}");
}
