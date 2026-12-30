//! The names a friend may join under. A name becomes a profile file name and a
//! BattleTag on the host's PC, so it is kept to a small, safe set.

use std::io;

const MIN_LENGTH: usize = 2;
const MAX_LENGTH: usize = 16;

/// ASCII letters, digits, `_` and `-`, starting with a letter, 2 to 16 long.
///
/// # Errors
/// `InvalidInput`, saying why, for any other name and for reserved ones.
pub fn validate_player_name(name: &str) -> io::Result<()> {
    let refuse = |why: &str| {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("player name {name:?} {why}"),
        ))
    };
    if !(MIN_LENGTH..=MAX_LENGTH).contains(&name.len()) {
        return refuse("must be 2 to 16 characters");
    }
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return refuse("must start with a letter");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return refuse("may only use letters, digits, _ and -");
    }
    let lower = name.to_ascii_lowercase();
    if lower == "bot" || lower.starts_with("guest-") || is_windows_device(&lower) {
        return refuse("is reserved");
    }
    Ok(())
}

/// Windows opens a device, not a file, for these names with any extension.
fn is_windows_device(lower: &str) -> bool {
    matches!(lower, "con" | "prn" | "aux" | "nul")
        || lower
            .strip_prefix("com")
            .or_else(|| lower.strip_prefix("lpt"))
            .is_some_and(|digit| digit.len() == 1 && digit.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_names() {
        for name in [
            "Bo",
            "Bob",
            "x_X-9",
            "Sixteen_Letters1",
            "Botan",
            "Guest",
            "Com",
        ] {
            assert!(validate_player_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn refuses_malformed_and_reserved_names() {
        for name in [
            "",
            "B",
            "Seventeen_Letters",
            "9Lives",
            "_Bob",
            "Bob Smith",
            "Bob#1234",
            "../Bob",
            "Zoë",
            "bot",
            "BOT",
            "guest-10-0-0-1",
            "Guest-Bob",
            "con",
            "PRN",
            "Aux",
            "nul",
            "COM1",
            "lpt9",
        ] {
            let error = validate_player_name(name).expect_err(name);
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }
}
