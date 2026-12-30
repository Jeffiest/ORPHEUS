//! Saved mod data on disk: `<data dir>/mod_data/<account id>.json`, one file
//! per account.
//!
//! Memory is the authority while the server runs. Rooms read and write it on
//! their tick thread and never wait for a disk. An account is read from disk at
//! lobby login, and a writer thread saves changed accounts shortly afterwards.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::Value;

use crate::{
    accounts::account_id_for,
    mod_script::{
        ModAccountData, ModDataError, ModDataValue, ModHost, ModPlayerDataStore,
        apply_mod_data_write,
    },
    runtime::format::trim_python_whitespace,
};

const DIRECTORY: &str = "mod_data";
const FORMAT_VERSION: u64 = 1;
/// How long after its first unsaved change an account is written.
const SAVE_DELAY: Duration = Duration::from_millis(1_500);
const WARN_EVERY: Duration = Duration::from_secs(30);
const STOP_RETRIES: u32 = 3;
const STOP_RETRY_DELAY: Duration = Duration::from_millis(200);

/// The bundled [`ModPlayerDataStore`].
pub(super) struct DiskModDataStore {
    shared: Arc<Shared>,
    /// Serialises loads, so disk reads never happen under the memory lock.
    loading: Mutex<()>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    directory: PathBuf,
    delay: Duration,
    memory: Mutex<Memory>,
    wake: Condvar,
}

#[derive(Default)]
struct Memory {
    accounts: HashMap<u32, Account>,
    stopping: bool,
}

struct Account {
    /// The login name as first seen.
    name: String,
    /// `None` when the saved file must not be touched.
    data: Option<Arc<ModAccountData>>,
    /// When the unsaved changes are to be written.
    save_at: Option<Instant>,
}

/// One account copied out of memory for the writer.
struct Pending {
    account_lo: u32,
    name: String,
    data: Arc<ModAccountData>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing here leaves the data half updated, so a poisoned lock is safe to reuse.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Login names are case-insensitive, like the lobby's accounts.
fn name_key(name: &str) -> String {
    trim_python_whitespace(name).to_lowercase()
}

fn file_path(directory: &Path, account_lo: u32) -> PathBuf {
    directory.join(format!("{account_lo:08x}.json"))
}

impl DiskModDataStore {
    /// Starts a store under `data` and hands it to `host`.
    pub(super) fn attach(host: &mut ModHost, data: &Path) -> io::Result<Arc<Self>> {
        let store = Arc::new(Self::start(data, SAVE_DELAY)?);
        let shared: Arc<dyn ModPlayerDataStore> = store.clone();
        host.set_data_store(shared);
        Ok(store)
    }

    fn start(data: &Path, delay: Duration) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            directory: data.join(DIRECTORY),
            delay,
            memory: Mutex::default(),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let writer = thread::Builder::new()
            .name("orpheus-mod-data".into())
            .spawn(move || worker.run())?;
        Ok(Self {
            shared,
            loading: Mutex::new(()),
            writer: Mutex::new(Some(writer)),
        })
    }

    /// Reads an account's file into memory. Call at login, never from a room.
    /// An account already in memory is left as it is.
    pub(super) fn load(&self, name: &str) {
        let account_lo = account_id_for(name);
        let _one_at_a_time = lock(&self.loading);
        if let Some(account) = lock(&self.shared.memory).accounts.get(&account_lo) {
            if account.data.is_some() {
                if name_key(&account.name) != name_key(name) {
                    orpheus_core::log_warn!(
                        "mod",
                        "{name} has the same account id as {}; nothing is saved for {name}",
                        account.name
                    );
                }
                return;
            }
        }
        let path = file_path(&self.shared.directory, account_lo);
        let data = match read_account(&path, name) {
            Ok(data) => Some(Arc::new(data)),
            Err(reason) => {
                orpheus_core::log_warn!(
                    "mod",
                    "saved mod data for {name} is unavailable, {} is left alone: {reason}",
                    path.display()
                );
                None
            }
        };
        let account = Account {
            name: trim_python_whitespace(name).to_owned(),
            data,
            save_at: None,
        };
        lock(&self.shared.memory)
            .accounts
            .insert(account_lo, account);
    }

    /// Saves every unsaved change and ends the writer. Safe to call twice.
    pub(super) fn stop(&self) -> io::Result<()> {
        let Some(writer) = lock(&self.writer).take() else {
            return Ok(());
        };
        lock(&self.shared.memory).stopping = true;
        self.shared.wake.notify_all();
        writer
            .join()
            .map_err(|_| io::Error::other("mod data writer panicked"))?;
        let unsaved: Vec<String> = lock(&self.shared.memory)
            .accounts
            .values()
            .filter(|account| account.save_at.is_some())
            .map(|account| account.name.clone())
            .collect();
        if unsaved.is_empty() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "mod data was not saved for {}",
                unsaved.join(", ")
            )))
        }
    }
}

impl Drop for DiskModDataStore {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            orpheus_core::log_warn!("mod", "{error}");
        }
    }
}

impl ModPlayerDataStore for DiskModDataStore {
    fn snapshot(&self, account: &str) -> Option<Arc<ModAccountData>> {
        let memory = lock(&self.shared.memory);
        let found = memory.accounts.get(&account_id_for(account))?;
        if name_key(&found.name) != name_key(account) {
            return None;
        }
        found.data.clone()
    }

    fn write(
        &self,
        account: &str,
        mod_id: &str,
        key: &str,
        value: Option<ModDataValue>,
    ) -> Result<(), ModDataError> {
        let unavailable = |reason: &str| ModDataError::Unavailable(reason.to_owned());
        let mut memory = lock(&self.shared.memory);
        if memory.stopping {
            return Err(unavailable("the server is stopping"));
        }
        let found = memory
            .accounts
            .get_mut(&account_id_for(account))
            .filter(|found| name_key(&found.name) == name_key(account))
            .ok_or_else(|| unavailable("the account is not loaded"))?;
        let data = found
            .data
            .as_mut()
            .ok_or_else(|| unavailable("its saved file could not be used"))?;
        let saved = |data: &ModAccountData| data.get(mod_id).and_then(|m| m.get(key)).cloned();
        let before = saved(data);
        apply_mod_data_write(Arc::make_mut(data), mod_id, key, value)?;
        if saved(data) != before && found.save_at.is_none() {
            found.save_at = Some(Instant::now() + self.shared.delay);
            self.shared.wake.notify_all();
        }
        Ok(())
    }
}

impl Shared {
    fn run(&self) {
        let mut warned = None;
        loop {
            let (batch, stopping) = self.wait_for_work();
            self.save(batch, &mut warned);
            if stopping {
                break;
            }
        }
        for _ in 0..STOP_RETRIES {
            let batch = take_due(&mut lock(&self.memory), None);
            if batch.is_empty() {
                break;
            }
            thread::sleep(STOP_RETRY_DELAY);
            warned = None;
            self.save(batch, &mut warned);
        }
    }

    /// Blocks until an account is due, or until the store stops, when every
    /// unsaved account is due.
    fn wait_for_work(&self) -> (Vec<Pending>, bool) {
        let mut memory = lock(&self.memory);
        loop {
            if memory.stopping {
                return (take_due(&mut memory, None), true);
            }
            let now = Instant::now();
            let next = memory.accounts.values().filter_map(|a| a.save_at).min();
            memory = match next {
                Some(at) if at <= now => return (take_due(&mut memory, Some(now)), false),
                Some(at) => {
                    self.wake
                        .wait_timeout(memory, at - now)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self
                    .wake
                    .wait(memory)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    /// Writes without holding the lock. A failed account is queued again.
    fn save(&self, batch: Vec<Pending>, warned: &mut Option<Instant>) {
        for pending in batch {
            let Err(error) = write_account(&self.directory, &pending) else {
                continue;
            };
            if let Some(account) = lock(&self.memory).accounts.get_mut(&pending.account_lo) {
                account
                    .save_at
                    .get_or_insert_with(|| Instant::now() + self.delay);
            }
            if warned.is_none_or(|at| at.elapsed() >= WARN_EVERY) {
                *warned = Some(Instant::now());
                orpheus_core::log_warn!(
                    "mod",
                    "could not save mod data for {}, will retry: {error}",
                    pending.name
                );
            }
        }
    }
}

/// Copies out the accounts due by `now` (`None`: every unsaved one) and marks
/// them saved.
fn take_due(memory: &mut Memory, now: Option<Instant>) -> Vec<Pending> {
    let mut batch = Vec::new();
    for (&account_lo, account) in &mut memory.accounts {
        let due = account
            .save_at
            .is_some_and(|at| now.is_none_or(|now| at <= now));
        if let (true, Some(data)) = (due, &account.data) {
            account.save_at = None;
            batch.push(Pending {
                account_lo,
                name: account.name.clone(),
                data: Arc::clone(data),
            });
        }
    }
    batch
}

#[derive(Serialize)]
struct SavedFile<'a> {
    version: u64,
    account: &'a str,
    mods: BTreeMap<&'a str, BTreeMap<&'a str, Value>>,
}

fn to_json(value: &ModDataValue) -> Value {
    match value {
        ModDataValue::Bool(flag) => Value::from(*flag),
        ModDataValue::Integer(number) => Value::from(*number),
        // Writes refuse non-finite numbers, so this stays a number.
        ModDataValue::Number(number) => Value::from(*number),
        ModDataValue::String(text) => Value::from(text.as_str()),
    }
}

fn from_json(value: &Value) -> Option<ModDataValue> {
    match value {
        Value::Bool(flag) => Some(ModDataValue::Bool(*flag)),
        Value::Number(number) if number.is_f64() => number.as_f64().map(ModDataValue::Number),
        Value::Number(number) => number.as_i64().map(ModDataValue::Integer),
        Value::String(text) => Some(ModDataValue::String(text.clone())),
        _ => None,
    }
}

/// Replaces the account's file in one step, so it is never left half written.
fn write_account(directory: &Path, pending: &Pending) -> io::Result<()> {
    let mods = pending
        .data
        .iter()
        .map(|(id, entries)| {
            let entries = entries.iter().map(|(k, v)| (k.as_str(), to_json(v)));
            (id.as_str(), entries.collect())
        })
        .collect();
    let bytes = serde_json::to_vec_pretty(&SavedFile {
        version: FORMAT_VERSION,
        account: &pending.name,
        mods,
    })?;
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(file_path(directory, pending.account_lo))
        .map(|_| ())
        .map_err(|error| error.error)
}

enum Unusable {
    /// Damaged: safe to set aside and start again.
    Corrupt(String),
    /// Somebody's good data: leave it where it is.
    Keep(String),
}

fn parse_account(bytes: &[u8], name: &str) -> Result<ModAccountData, Unusable> {
    let corrupt = |reason: &str| Unusable::Corrupt(reason.to_owned());
    let file: Value =
        serde_json::from_slice(bytes).map_err(|error| Unusable::Corrupt(error.to_string()))?;
    let version = file
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| corrupt("no version number"))?;
    if version > FORMAT_VERSION {
        return Err(Unusable::Keep(format!(
            "it has version {version}, from a newer server"
        )));
    }
    let owner = file
        .get("account")
        .and_then(Value::as_str)
        .ok_or_else(|| corrupt("no account name"))?;
    if name_key(owner) != name_key(name) {
        return Err(Unusable::Keep(format!("it belongs to {owner}")));
    }
    let mods = file
        .get("mods")
        .and_then(Value::as_object)
        .ok_or_else(|| corrupt("no mods table"))?;
    let mut data = ModAccountData::new();
    for (mod_id, entries) in mods {
        let entries = entries
            .as_object()
            .ok_or_else(|| corrupt("a mod's entry is not a table"))?;
        for (key, value) in entries {
            let value = from_json(value).ok_or_else(|| corrupt("a value of the wrong type"))?;
            apply_mod_data_write(&mut data, mod_id, key, Some(value))
                .map_err(|error| Unusable::Corrupt(error.to_string()))?;
        }
    }
    Ok(data)
}

/// An account with no file yet has no data. `Err` means "do not touch".
fn read_account(path: &Path, name: &str) -> Result<ModAccountData, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ModAccountData::new()),
        Err(error) => return Err(error.to_string()),
    };
    match parse_account(&bytes, name) {
        Ok(data) => Ok(data),
        Err(Unusable::Keep(reason)) => Err(reason),
        Err(Unusable::Corrupt(reason)) => {
            let backup = set_aside(path)
                .map_err(|error| format!("{reason}; it could not be renamed: {error}"))?;
            orpheus_core::log_warn!(
                "mod",
                "damaged mod data for {name} ({reason}) moved to {}; starting empty",
                backup.display()
            );
            Ok(ModAccountData::new())
        }
    }
}

/// Renames a damaged file to `<name>.corrupt.<timestamp>.json.bak`.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("mod_data");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut backup = path.with_file_name(format!("{stem}.corrupt.{stamp}.json.bak"));
    let mut attempt = 0u32;
    while backup.try_exists()? {
        attempt += 1;
        backup = path.with_file_name(format!("{stem}.corrupt.{stamp}-{attempt}.json.bak"));
    }
    fs::rename(path, &backup)?;
    Ok(backup)
}

#[cfg(test)]
mod tests;
