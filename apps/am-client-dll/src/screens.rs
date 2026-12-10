//! Which of the game's UI screens are up (build b99f876b): every panel's id
//! has its screen's name hash in the low 32 bits, and the game calls a
//! screen's panels every frame while it is up. [`crate::pmhook`] reports
//! each call; a screen whose panels were called in the last
//! [`OPEN_WITHIN_MS`] is open.
//!
//! The table is lock-free: the hook runs for every call on every panel.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

/// A screen seen this recently (ms) is open.
pub const OPEN_WITHIN_MS: u64 = 250;

/// The screens scripts can ask about, by the names they use.
pub const NAMED: [(&str, u32); 3] = [
    ("Map", 0x8646_b488),
    ("Settings", SETTINGS),
    ("Pause", 0x770f_1a11),
];

/// The settings screen's hash.
pub const SETTINGS: u32 = 0x2e95_ba1e;

/// The HUD's own screen: up whenever the world is, not a menu.
pub const HUD: u32 = 0x99de_b9c4;

const SLOTS: usize = 64;

struct Slot {
    hash: AtomicU32,
    /// Ms since [`start`] at the last call, plus one (0: never).
    at: AtomicU64,
}

static TABLE: [Slot; SLOTS] = [const {
    Slot {
        hash: AtomicU32::new(0),
        at: AtomicU64::new(0),
    }
}; SLOTS];

fn start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Ms since the table started.
pub fn now_ms() -> u64 {
    start().elapsed().as_millis() as u64
}

/// A call on a panel whose id is `id`.
pub fn seen(id: u64) {
    seen_at(id as u32, now_ms());
}

fn seen_at(hash: u32, now: u64) {
    if hash == 0 {
        return;
    }
    let first = (hash as usize).wrapping_mul(0x9e37_79b9) % SLOTS;
    for i in 0..SLOTS {
        let slot = &TABLE[(first + i) % SLOTS];
        let h = slot.hash.load(Ordering::Relaxed);
        if h == hash
            || (h == 0
                && slot
                    .hash
                    .compare_exchange(0, hash, Ordering::Relaxed, Ordering::Relaxed)
                    .map_or_else(|other| other == hash, |_| true))
        {
            slot.at.store(now + 1, Ordering::Relaxed);
            return;
        }
    }
}

/// The screens up at `now` (hashes), the HUD left out.
fn open_at(now: u64) -> Vec<u32> {
    let mut out: Vec<u32> = TABLE
        .iter()
        .filter(|s| {
            let at = s.at.load(Ordering::Relaxed);
            at != 0 && now + 1 - at.min(now + 1) <= OPEN_WITHIN_MS
        })
        .map(|s| s.hash.load(Ordering::Relaxed))
        .filter(|h| *h != 0 && *h != HUD)
        .collect();
    out.sort_unstable();
    out
}

/// The screens up now (hashes), the HUD left out.
pub fn open() -> Vec<u32> {
    open_at(now_ms())
}

/// The names (of [`NAMED`]) of the menus up among `hashes`, in [`NAMED`]
/// order. Other screens (the HUD, the hidden death screen, the frame
/// around menus) are not menus of their own.
pub fn names(hashes: &[u32]) -> Vec<String> {
    NAMED
        .iter()
        .filter(|(_, h)| hashes.contains(h))
        .map(|(name, _)| (*name).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_is_open_while_its_panels_are_called() {
        seen_at(0x8646_b488, 1000);
        seen_at(HUD, 1000);
        seen_at(0x1234_5678, 1000);
        seen_at(0x8646_b488, 1100);
        let open = open_at(1200);
        assert!(open.contains(&0x8646_b488) && open.contains(&0x1234_5678));
        assert!(!open.contains(&HUD));
        assert!(!open_at(1400).contains(&0x1234_5678));
        assert!(open_at(1340).contains(&0x8646_b488));
        assert_eq!(names(&[0x770f_1a11, 0x8646_b488, 0xabc]), ["Map", "Pause"]);
    }
}
