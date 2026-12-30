//! Saved per-player data for mods that declare `info.data_id`.
//!
//! The host only defines the values, their limits and the [`ModPlayerDataStore`]
//! trait. Where the data lives between server runs is up to whoever implements it.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use mlua::{Lua, Table, Value};
use thiserror::Error;

use crate::{ModAction, ModHost, ModPlayerSnapshot, ModScript, ModScriptError};

/// Longest `info.data_id` in bytes.
pub const MOD_DATA_MAX_ID_BYTES: usize = 48;
/// Keys one mod may keep for one account.
pub const MOD_DATA_MAX_KEYS: usize = 64;
/// Key and value bytes one mod may keep for one account.
pub const MOD_DATA_MAX_BYTES: usize = 8 * 1024;
/// Longest key in bytes; keys may not be empty.
pub const MOD_DATA_MAX_KEY_BYTES: usize = 64;
/// Longest string value in bytes.
pub const MOD_DATA_MAX_STRING_BYTES: usize = 256;

/// One saved value. Tables are deliberately not supported.
#[derive(Clone, Debug, PartialEq)]
pub enum ModDataValue {
    Bool(bool),
    Integer(i64),
    Number(f64),
    String(String),
}

impl ModDataValue {
    /// Bytes this value counts towards [`MOD_DATA_MAX_BYTES`].
    pub fn size(&self) -> usize {
        match self {
            Self::Bool(_) => 1,
            Self::Integer(_) | Self::Number(_) => 8,
            Self::String(text) => text.len(),
        }
    }

    pub fn validate(&self) -> Result<(), ModDataError> {
        match self {
            Self::Number(number) if !number.is_finite() => Err(ModDataError::NonFiniteNumber),
            Self::String(text) if text.len() > MOD_DATA_MAX_STRING_BYTES => {
                Err(ModDataError::StringTooLong(text.len()))
            }
            _ => Ok(()),
        }
    }
}

/// Everything saved for one account: mod id, then key.
pub type ModAccountData = BTreeMap<String, BTreeMap<String, ModDataValue>>;

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum ModDataError {
    #[error("invalid mod data id `{0}`")]
    InvalidModId(String),
    #[error("mod data key must be 1..={MOD_DATA_MAX_KEY_BYTES} bytes, got {0}")]
    InvalidKey(usize),
    #[error("mod data number must be finite")]
    NonFiniteNumber,
    #[error("mod data string is {0} bytes (max {MOD_DATA_MAX_STRING_BYTES})")]
    StringTooLong(usize),
    #[error("mod data is limited to {MOD_DATA_MAX_KEYS} keys per account")]
    TooManyKeys,
    #[error("mod data is limited to {MOD_DATA_MAX_BYTES} bytes per account")]
    TooLarge,
    #[error("mod data storage is unavailable: {0}")]
    Unavailable(String),
}

/// Storage for saved mod data, shared by every room.
///
/// Both methods are called on the room tick thread. They are **memory-only by
/// contract**: an implementation must not touch disk or the network, or block on
/// anything that does. Persist from another thread.
pub trait ModPlayerDataStore: Send + Sync {
    /// Everything saved for `account`. A new account gets an empty map; `None`
    /// means storage is unavailable for it, and scripts then see no `data`.
    fn snapshot(&self, account: &str) -> Option<Arc<ModAccountData>>;

    /// Saves one value, or deletes the key when `value` is `None`.
    fn write(
        &self,
        account: &str,
        mod_id: &str,
        key: &str,
        value: Option<ModDataValue>,
    ) -> Result<(), ModDataError>;
}

/// `[a-z0-9][a-z0-9_.-]{0,47}`
pub fn is_valid_mod_data_id(id: &str) -> bool {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    id.len() <= MOD_DATA_MAX_ID_BYTES
        && id.bytes().next().is_some_and(plain)
        && id
            .bytes()
            .all(|b| plain(b) || matches!(b, b'_' | b'.' | b'-'))
}

fn validate_key(key: &str) -> Result<(), ModDataError> {
    if key.is_empty() || key.len() > MOD_DATA_MAX_KEY_BYTES {
        return Err(ModDataError::InvalidKey(key.len()));
    }
    Ok(())
}

/// Applies one write to an account while enforcing every limit. The account is
/// left untouched on error. Stores should save and load through this.
pub fn apply_mod_data_write(
    data: &mut ModAccountData,
    mod_id: &str,
    key: &str,
    value: Option<ModDataValue>,
) -> Result<(), ModDataError> {
    if !is_valid_mod_data_id(mod_id) {
        return Err(ModDataError::InvalidModId(mod_id.to_owned()));
    }
    validate_key(key)?;
    let Some(value) = value else {
        if let Some(entries) = data.get_mut(mod_id) {
            entries.remove(key);
            if entries.is_empty() {
                data.remove(mod_id);
            }
        }
        return Ok(());
    };
    value.validate()?;
    let entries = data.get(mod_id);
    let old = entries.and_then(|e| e.get(key));
    if old.is_none() && entries.is_some_and(|e| e.len() >= MOD_DATA_MAX_KEYS) {
        return Err(ModDataError::TooManyKeys);
    }
    let used: usize = entries.map_or(0, |e| e.iter().map(|(k, v)| k.len() + v.size()).sum());
    let freed = old.map_or(0, |v| key.len() + v.size());
    if used - freed + key.len() + value.size() > MOD_DATA_MAX_BYTES {
        return Err(ModDataError::TooLarge);
    }
    data.entry(mod_id.to_owned())
        .or_default()
        .insert(key.to_owned(), value);
    Ok(())
}

/// Keeps saved data in memory only. Account names are compared exactly.
#[derive(Debug, Default)]
pub struct MemoryModDataStore {
    accounts: Mutex<HashMap<String, Arc<ModAccountData>>>,
}

impl MemoryModDataStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces one account's data, for seeding from somewhere durable.
    pub fn load(&self, account: &str, data: ModAccountData) {
        self.accounts().insert(account.to_owned(), Arc::new(data));
    }

    fn accounts(&self) -> MutexGuard<'_, HashMap<String, Arc<ModAccountData>>> {
        // A write never leaves the map half updated, so a poisoned lock is safe to reuse.
        self.accounts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ModPlayerDataStore for MemoryModDataStore {
    fn snapshot(&self, account: &str) -> Option<Arc<ModAccountData>> {
        Some(self.accounts().get(account).cloned().unwrap_or_default())
    }

    fn write(
        &self,
        account: &str,
        mod_id: &str,
        key: &str,
        value: Option<ModDataValue>,
    ) -> Result<(), ModDataError> {
        let mut accounts = self.accounts();
        let data = accounts.entry(account.to_owned()).or_default();
        apply_mod_data_write(Arc::make_mut(data), mod_id, key, value)
    }
}

impl ModHost {
    /// Sets the store rooms save to. It survives reloads; rooms pick it up when
    /// the host is attached to them, so set it before that.
    pub fn set_data_store(&mut self, store: Arc<dyn ModPlayerDataStore>) {
        self.data_store = Some(store);
    }

    pub fn data_store(&self) -> Option<Arc<dyn ModPlayerDataStore>> {
        self.data_store.clone()
    }
}

/// The running script's `info.data_id`, kept with its VM.
pub(crate) struct ScriptDataId(pub(crate) String);

pub(crate) fn parse_data_id(info: &Table) -> Result<Option<String>, ModScriptError> {
    let invalid = || {
        ModScriptError::InvalidAbi(String::from(
            "info.data_id must match [a-z0-9][a-z0-9_.-]{0,47}",
        ))
    };
    match info.raw_get::<Value>("data_id") {
        Ok(Value::Nil) => Ok(None),
        Ok(Value::String(text)) => match text.to_str() {
            Ok(id) if is_valid_mod_data_id(&id) => Ok(Some(id.to_owned())),
            _ => Err(invalid()),
        },
        _ => Err(invalid()),
    }
}

/// Two mods sharing an id would silently share saved data.
pub(crate) fn check_data_ids<'a>(
    scripts: impl Iterator<Item = &'a ModScript>,
) -> Result<(), ModScriptError> {
    let mut seen = HashSet::new();
    for id in scripts.filter_map(|script| script.info().data_id.as_deref()) {
        if !seen.insert(id) {
            return Err(ModScriptError::InvalidAbi(format!(
                "two mods in one stack declare info.data_id `{id}`"
            )));
        }
    }
    Ok(())
}

pub(crate) fn features_table(lua: &Lua) -> mlua::Result<Table> {
    let features = lua.create_table()?;
    features.raw_set("save_data", true)?;
    Ok(features)
}

/// Adds `player.data`: a fresh copy of the running script's own saved values.
pub(crate) fn marshal_data(
    lua: &Lua,
    player_tbl: &Table,
    player: &ModPlayerSnapshot,
) -> mlua::Result<()> {
    let (Some(data), Some(id)) = (player.data.as_deref(), lua.app_data_ref::<ScriptDataId>())
    else {
        return Ok(());
    };
    let tbl = lua.create_table()?;
    for (key, value) in data.get(&id.0).into_iter().flatten() {
        match value {
            ModDataValue::Bool(flag) => tbl.raw_set(key.as_str(), *flag)?,
            ModDataValue::Integer(number) => tbl.raw_set(key.as_str(), *number)?,
            ModDataValue::Number(number) => tbl.raw_set(key.as_str(), *number)?,
            ModDataValue::String(text) => tbl.raw_set(key.as_str(), text.as_str())?,
        }
    }
    player_tbl.raw_set("data", tbl)
}

pub(crate) fn parse_save_data(table: &Table) -> Result<ModAction, ModScriptError> {
    let invalid = |message: String| ModScriptError::InvalidAction(message);
    let field = |name: &str| {
        table
            .raw_get::<Value>(name)
            .map_err(|err| ModScriptError::InvalidAction(err.to_string()))
    };
    let utf8 = |text: mlua::String, name: &str| {
        text.to_str()
            .map(|s| s.to_owned())
            .map_err(|_| invalid(format!("save_data `{name}` must be valid UTF-8")))
    };
    let entity = crate::host::parse_u32_field(table, "entity")?;
    let Value::String(key) = field("key")? else {
        return Err(invalid(String::from("save_data `key` must be a string")));
    };
    let key = utf8(key, "key")?;
    validate_key(&key).map_err(|err| invalid(err.to_string()))?;
    let value = match field("value")? {
        Value::Nil => None,
        Value::Boolean(flag) => Some(ModDataValue::Bool(flag)),
        Value::Integer(number) => Some(ModDataValue::Integer(number)),
        Value::Number(number) => Some(ModDataValue::Number(number)),
        Value::String(text) => Some(ModDataValue::String(utf8(text, "value")?)),
        _ => {
            return Err(invalid(String::from(
                "save_data `value` must be nil, a boolean, a number or a string",
            )));
        }
    };
    if let Some(value) = &value {
        value.validate().map_err(|err| invalid(err.to_string()))?;
    }
    Ok(ModAction::SaveData {
        entity,
        mod_id: String::new(),
        key,
        value,
    })
}

/// Stamps the script's own id on its `save_data` actions, so a script can never
/// write into another mod's data.
pub(crate) fn stamp_data_actions(
    lua: &Lua,
    actions: &mut [ModAction],
) -> Result<(), ModScriptError> {
    for action in actions {
        if let ModAction::SaveData { mod_id, .. } = action {
            let Some(id) = lua.app_data_ref::<ScriptDataId>() else {
                return Err(ModScriptError::InvalidAction(String::from(
                    "save_data requires info.data_id",
                )));
            };
            mod_id.clone_from(&id.0);
        }
    }
    Ok(())
}
