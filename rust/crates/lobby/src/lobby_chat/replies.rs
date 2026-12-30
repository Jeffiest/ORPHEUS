//! Lines a Lua mod or the server says in chat.

use crate::{
    accounts::Profile, collection::Collection, jam_codec::Value, lobby_login::Identity,
    lobby_player_messages as player,
};

use super::member;

/// Longer text has left the retail client's chat channel dead for the rest of the session.
pub const MAX_LINE_BYTES: usize = 200;
/// Saved accounts use the 0x1 prefix and the General chat roster 0x2a, so no player has this id.
const SERVER_ACCOUNT: u32 = 0x2b00_0000;
const SERVER_NAME: &str = "Server";

/// A sender of its own, as the scripted General chat has. Replies posted under the name of the player
/// who typed the command never appeared on that player's screen.
pub fn server_member(collection: &Collection, now: u64) -> Value {
    let profile = Profile {
        player_name: SERVER_NAME.into(),
        ..Profile::default()
    };
    member(player::record(
        &profile,
        Identity::for_account(SERVER_ACCOUNT),
        collection.portrait_frame(&profile),
        now,
    ))
}

/// Split text into chat lines of at most `MAX_LINE_BYTES`, between words where it can.
pub fn lines(text: &str) -> Vec<&str> {
    let mut rest = text.trim();
    let mut lines = Vec::new();
    while rest.len() > MAX_LINE_BYTES {
        let mut end = MAX_LINE_BYTES;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        // The space right after a full line is also a place to break.
        let cut = if rest[end..].starts_with(' ') {
            end
        } else {
            rest[..end].rfind(' ').unwrap_or(end)
        };
        lines.push(rest[..cut].trim_end());
        rest = rest[cut..].trim_start();
    }
    if !rest.is_empty() {
        lines.push(rest);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_stays_one_line_and_blank_text_sends_nothing() {
        assert_eq!(lines(" hello there "), ["hello there"]);
        assert!(lines("  ").is_empty());
        let full = "a".repeat(MAX_LINE_BYTES);
        assert_eq!(lines(&full), [full.as_str()]);
    }

    #[test]
    fn long_text_splits_between_words_without_losing_any() {
        let text = "Damage 0/3 +8% damage ".repeat(30);
        let split = lines(&text);
        assert!(split.len() > 1);
        assert!(split.iter().all(|line| line.len() <= MAX_LINE_BYTES));
        assert_eq!(split.join(" "), text.trim());
    }

    #[test]
    fn long_text_without_spaces_splits_between_characters() {
        let text = "é猫".repeat(100);
        let split = lines(&text);
        assert!(split.iter().all(|line| line.len() <= MAX_LINE_BYTES));
        assert_eq!(split.concat(), text);
    }
}
