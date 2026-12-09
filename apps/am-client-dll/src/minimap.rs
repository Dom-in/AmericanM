//! The minimap, always on by default (build b99f876b only).
//!
//! The game has its own setting for it (Settings, Interface, Navigation,
//! Minimap): on, dynamic or off. Dynamic is its default, and in the
//! sandbox that mostly means a corner without a map, because the missions
//! that would bring it up are not there. The HUD reads the setting as it
//! draws, so writing it is enough: the map shows at once.
//!
//! Once per start, when the profile's settings are loaded, a setting of
//! "dynamic" becomes "on". A player who turned the minimap off keeps it
//! off, and whatever is picked in the settings menu afterwards stands for
//! that session. `AMERICANM_MINIMAP_AS_GAME=1` leaves the setting alone.

use std::sync::atomic::{AtomicBool, Ordering};

/// The minimap field of the settings block (u32, see [`ON`]). The compass
/// follows it with the same values.
const MINIMAP_FIELD: usize = 0x330;
const ON: u32 = 0;
const DYNAMIC: u32 = 1;
const OFF: u32 = 2;

static DONE: AtomicBool = AtomicBool::new(false);
static NOTE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// What to write over a setting of `now`, if anything.
fn replacement(now: u32) -> Option<u32> {
    (now == DYNAMIC).then_some(ON)
}

fn name(value: u32) -> &'static str {
    match value {
        ON => "on",
        DYNAMIC => "dynamic",
        OFF => "off",
        _ => "unknown",
    }
}

/// Reads `AMERICANM_MINIMAP_AS_GAME` once, at install.
pub fn init() {
    if std::env::var_os("AMERICANM_MINIMAP_AS_GAME").is_some_and(|v| v != "0") {
        DONE.store(true, Ordering::Relaxed);
    }
}

pub fn take_note() -> Option<String> {
    NOTE.lock().ok().and_then(|mut n| n.take())
}

/// Runs on the main thread from the boot tick.
///
/// # Safety
/// `image` is build b99f876b's image; main thread.
pub unsafe fn tick(image: usize, session_state: u32, world_ready: bool) {
    // As for the language: the profile's settings are loaded in session
    // state 6 and would overwrite an earlier value.
    if DONE.load(Ordering::Relaxed) || !world_ready || !matches!(session_state, 0 | 13) {
        return;
    }
    // SAFETY: the caller's promise; the field is a u32 inside the block.
    let now = unsafe {
        let Some(settings) = crate::language::settings_block(image) else {
            return;
        };
        let field = (settings + MINIMAP_FIELD) as *mut u32;
        let now = field.read_volatile();
        if let Some(v) = replacement(now) {
            field.write_volatile(v);
        }
        now
    };
    DONE.store(true, Ordering::Relaxed);
    if let Ok(mut n) = NOTE.lock() {
        *n = Some(match replacement(now) {
            Some(v) => format!("setting {} -> {}", name(now), name(v)),
            None => format!("setting stays {} ({now})", name(now)),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dynamic_is_replaced() {
        assert_eq!(replacement(DYNAMIC), Some(ON));
        assert_eq!(replacement(ON), None);
        assert_eq!(replacement(OFF), None);
        assert_eq!(replacement(0xffff_ffff), None);
    }
}
