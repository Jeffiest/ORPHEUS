//! Delivery of a Lua mod's chat lines to everyone in a channel.

use std::time::{SystemTime, UNIX_EPOCH};

use orpheus_lobby::lobby_chat::{self, replies};
use orpheus_wire::jam_codec::Fields;

use super::{Lobby, queue_chat};

impl Lobby {
    pub(super) fn queue_mod_replies(&self, channel: &Fields, texts: &[String]) {
        if texts.is_empty() {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let sender = replies::server_member(&self.collection, now);
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        for line in texts.iter().flat_map(|text| replies::lines(text)) {
            queue_chat(
                active.values().filter(|peer| &peer.channel == channel),
                lobby_chat::post(channel.clone(), sender.clone(), line, 0),
            );
        }
    }
}
