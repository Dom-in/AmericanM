//! The game's language as the launcher passes it to the in-game client.
//!
//! The value is the language the game's own language setting should hold:
//! a language tag such as `en`, `de` or `pl` (the game names its languages
//! by their codes), or `system` to follow the system language. The client
//! puts it into that setting once the profile is loaded; the game checks
//! the code against the languages it has.

/// The variable that carries the choice into the game's environment.
pub const ENV: &str = "AMERICANM_LANGUAGE";

/// The value that makes the game follow the system language again.
pub const SYSTEM: &str = "system";

/// A language tag: a 2-3 letter code, then optional `-` parts of 2-8
/// letters or digits (`en`, `pt-BR`, `zh-Hant`).
pub fn is_tag(s: &str) -> bool {
    let mut parts = s.split('-');
    let Some(first) = parts.next() else {
        return false;
    };
    (2..=3).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// What the launcher accepts and stores: a tag or `system`, normalised
/// (`system` lower-case, a tag as given otherwise).
pub fn normalise(s: &str) -> Option<String> {
    let s = s.trim();
    if s.eq_ignore_ascii_case(SYSTEM) {
        Some(SYSTEM.to_owned())
    } else if is_tag(s) {
        Some(s.to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        for ok in ["en", "pl", "de", "pt-BR", "zh-Hant", "es-419"] {
            assert!(is_tag(ok), "{ok}");
        }
        for bad in [
            "", "e", "english", "en-", "en_US", "-en", "en-x", "1n", "en us",
        ] {
            assert!(!is_tag(bad), "{bad}");
        }
    }

    #[test]
    fn normalises() {
        assert_eq!(normalise(" System ").as_deref(), Some("system"));
        assert_eq!(normalise("en").as_deref(), Some("en"));
        assert_eq!(normalise("Polish"), None);
    }
}
