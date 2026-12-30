//! Saved per-player data between the room and the mod host's store.
//!
//! Players are identified by `owner`, which is fixed for the match, and saved
//! under their account name. A body's entity number is not: it is
//! `owner | 1..=255` and changes with every new body.

use super::*;
use crate::mod_script::ModDataValue;

/// The bits of a player's entity number that change from body to body.
const BODY_NUMBER_MASK: u32 = 0xff;

impl RoomSimulation {
    /// Fills `snapshot.data`. Only the player lifecycle hooks and
    /// `on_room_start` call this, so hot hooks pay nothing.
    pub(super) fn fill_mod_player_data(&self, snapshot: &mut ModPlayerSnapshot) {
        let state = &self.services().mod_state;
        let Some(store) = state.data_store.as_deref() else {
            return;
        };
        if snapshot.is_bot
            || !state
                .room_scripts
                .iter()
                .any(|script| script.info().data_id.is_some())
        {
            return;
        }
        snapshot.data = self
            .mod_data_owner(snapshot.entity)
            .and_then(|owner| self.actors_index().player_names.get(&owner))
            .and_then(|account| store.snapshot(account));
    }

    /// Accepts a current body, the owner id itself, or a replaced body.
    fn mod_data_owner(&self, entity: u32) -> Option<u32> {
        let index = self.actors_index();
        if let Some(body) = index
            .players_by_wire
            .get(&entity)
            .and_then(|&ecs| self.world.get::<PlayerBodyState>(ecs))
        {
            return Some(body.owner);
        }
        if index.player_names.contains_key(&entity) {
            return Some(entity);
        }
        index
            .retired_entity_ids
            .contains(&entity)
            .then_some(entity & !BODY_NUMBER_MASK)
    }

    pub(super) fn apply_mod_save_data(
        &mut self,
        entity: u32,
        mod_id: &str,
        key: &str,
        value: Option<ModDataValue>,
    ) {
        let Err(reason) = self.save_mod_data(entity, mod_id, key, value) else {
            return;
        };
        let generation = self.services().mod_state.last_generation;
        self.log_mod_fault(
            generation,
            "save_data",
            format!("dropped `{mod_id}.{key}` for entity 0x{entity:08x}: {reason}"),
        );
    }

    fn save_mod_data(
        &self,
        entity: u32,
        mod_id: &str,
        key: &str,
        value: Option<ModDataValue>,
    ) -> Result<(), String> {
        let account = self
            .mod_data_owner(entity)
            .and_then(|owner| self.actors_index().player_names.get(&owner))
            .ok_or("no player account")?;
        let store = self
            .services()
            .mod_state
            .data_store
            .as_deref()
            .ok_or("no data store")?;
        store
            .write(account, mod_id, key, value)
            .map_err(|error| error.to_string())
    }
}
