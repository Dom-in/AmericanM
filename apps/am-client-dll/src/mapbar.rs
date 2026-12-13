//! The pause map's category bar with the personal category only (build
//! b99f876b only, #98). `AMERICANM_MAP_PERSONAL=0` keeps the whole bar
//! hidden, as before.
//!
//! The bar is a list (id [`LIST`]) of category rows, each a panel with the
//! list at +0x70. The list holds the selected category's key at +0x28c and
//! its index at +0x370. With a read-only logger ([`crate::mapcat`]) the
//! game's own run showed three rows and their keys: index 0
//! [`PERSONAL_KEY`] (the player's arrow), index 1 [`STORY_KEY`] (the story;
//! selected when the map opens) and index 2 [`CARS_KEY`]. The list's key is
//! a copy: the game keeps the selection in four places of its own, at
//! addresses that change from run to run, so they are not written here.
//!
//! Instead the game moves the selection itself: when the map opens the bar
//! shows as the game builds it, and one Up (a pad tap) moves the selection
//! from the story to the personal category, as a player would. Once the
//! list shows the personal key, every other row is hidden (their "shown"
//! bytes, as for the pause menu's entries), so the personal row is the only
//! one and Up and Down have nowhere to go.
//!
//! Every step checks what it reads: the list's id, a known key, an index
//! below the row count. Anything else, or no personal key within
//! [`GIVE_UP_MS`], and the whole bar is hidden for that opening, as it was
//! before.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The bar's list and the personal row (same ids in every run).
pub const LIST: u64 = 0xad38_d3cb_8646_b488;
pub const PERSONAL: u64 = 0xe791_3dff_8646_b488;

/// The categories' keys, as the list shows them.
pub const PERSONAL_KEY: u32 = 0x65f0_0fcc;
pub const STORY_KEY: u32 = 0x7862_34b0;
pub const CARS_KEY: u32 = 0x83b5_4b56;
const KNOWN: [u32; 3] = [PERSONAL_KEY, STORY_KEY, CARS_KEY];

/// Where a panel's id and parent are; the list's key and index.
const PANEL_ID: usize = 0x80;
const PANEL_PARENT: usize = 0x70;
const LIST_KEY: usize = 0x28c;
const LIST_INDEX: usize = 0x370;

/// No call on the list for this long: the map was closed.
const CLOSED_AFTER_MS: u64 = 400;
/// Wait this long after the map opens before the first tap.
const SETTLE_MS: u64 = 150;
/// And this long for a tap to show before the next.
const TAP_EVERY_MS: u64 = 350;
/// At most this many taps.
const MAX_TAPS: u32 = 3;
/// No personal key by then: the bar is hidden for this opening.
const GIVE_UP_MS: u64 = 2000;

/// Where the bar is in this opening of the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Shown as the game builds it, while the selection moves.
    Moving,
    /// The personal category only.
    Personal,
    /// Something did not match: the whole bar is hidden.
    Hidden,
}

/// What to do after a look at the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Tap Up once.
    TapUp,
}

#[derive(Debug)]
pub struct Bar {
    state: State,
    /// The list's address in this opening (0: not seen yet).
    list: usize,
    opened: u64,
    last_seen: u64,
    taps: u32,
    tapped: u64,
}

impl Bar {
    pub const fn new() -> Self {
        Self {
            state: State::Hidden,
            list: 0,
            opened: 0,
            last_seen: 0,
            taps: 0,
            tapped: 0,
        }
    }

    /// A new opening of the map if nothing was seen for a while.
    fn reopen_if_closed(&mut self, now: u64) {
        if self.last_seen == 0 || now.saturating_sub(self.last_seen) > CLOSED_AFTER_MS {
            *self = Self {
                state: State::Moving,
                opened: now,
                ..Self::new()
            };
        }
        self.last_seen = now;
    }

    /// The state at `now`, for a call on the bar or a row.
    pub fn state(&mut self, now: u64) -> State {
        self.reopen_if_closed(now);
        // Also when the list was never found.
        if self.state == State::Moving && now.saturating_sub(self.opened) > GIVE_UP_MS {
            self.state = State::Hidden;
        }
        self.state
    }

    /// Taps so far in this opening.
    pub fn taps(&self) -> u32 {
        self.taps
    }

    /// The list (at `list`) shows `key` at `index`, at `now`.
    pub fn look(&mut self, now: u64, list: usize, key: u32, index: u32) -> Step {
        self.reopen_if_closed(now);
        if self.state != State::Moving {
            return Step::Nothing;
        }
        if self.list == 0 {
            self.list = list;
        }
        let age = now.saturating_sub(self.opened);
        let known = KNOWN.contains(&key) && (index as usize) < KNOWN.len();
        if list != self.list
            || (known
                && key != PERSONAL_KEY
                && self.taps >= MAX_TAPS
                && now.saturating_sub(self.tapped) >= TAP_EVERY_MS)
        {
            self.state = State::Hidden;
        } else if known && key == PERSONAL_KEY {
            self.state = State::Personal;
        } else if age > GIVE_UP_MS {
            self.state = State::Hidden;
        } else if known
            && age >= SETTLE_MS
            && (self.taps == 0 || now.saturating_sub(self.tapped) >= TAP_EVERY_MS)
        {
            self.taps += 1;
            self.tapped = now;
            return Step::TapUp;
        }
        Step::Nothing
    }

    pub fn list(&self) -> usize {
        self.list
    }
}

static ON: AtomicBool = AtomicBool::new(false);
static BAR: Mutex<Bar> = Mutex::new(Bar::new());

/// From now on shows the personal category (`on`) or keeps the bar hidden.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether the panel `id` (at `this`, a live panel the game is calling) is
/// to be hidden. Only called while the map is trimmed; `heap` says what
/// can be an object of the game's heap.
///
/// # Safety
/// `this` is a live panel of 0x1c8 bytes or more.
pub unsafe fn hide(id: u64, this: usize, now: u64, heap: impl Fn(usize) -> bool) -> bool {
    if !on() {
        return false;
    }
    let mut bar = BAR.lock().unwrap_or_else(|e| e.into_inner());
    let before = (bar.state, bar.opened);
    // SAFETY: the caller's promise.
    let hidden = unsafe { hide_locked(&mut bar, id, this, now, heap) };
    if (bar.state, bar.opened) != before && bar.state != State::Moving {
        note(match bar.state {
            State::Personal => format!("personal category selected ({} taps)", bar.taps()),
            _ => format!(
                "category bar hidden: personal category not reached ({} taps, list {})",
                bar.taps(),
                if bar.list() == 0 {
                    "not found"
                } else {
                    "found"
                }
            ),
        });
    }
    hidden
}

static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(s: String) {
    if let Ok(mut n) = NOTES.lock()
        && n.len() < 32
    {
        n.push(s);
    }
}

/// What the bar did since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// [`hide`], with the bar's state at hand.
///
/// # Safety
/// As for [`hide`].
unsafe fn hide_locked(
    bar: &mut Bar,
    id: u64,
    this: usize,
    now: u64,
    heap: impl Fn(usize) -> bool,
) -> bool {
    if id == crate::pmhook::BAR {
        return bar.state(now) == State::Hidden;
    }
    // SAFETY: inside the panel (the caller's promise).
    let parent = unsafe { ((this + PANEL_PARENT) as *const usize).read() };
    if id == PERSONAL {
        // SAFETY: the parent is checked to be a heap object with the
        // list's id before its fields are read.
        let list = unsafe {
            (heap(parent) && ((parent + PANEL_ID) as *const u64).read() == LIST).then(|| {
                (
                    ((parent + LIST_KEY) as *const u32).read(),
                    ((parent + LIST_INDEX) as *const u32).read(),
                )
            })
        };
        let step = match list {
            Some((key, index)) => bar.look(now, parent, key, index),
            None => {
                bar.state(now);
                Step::Nothing
            }
        };
        if step == Step::TapUp {
            crate::input::tap(crate::input::UP);
        }
        return false;
    }
    // Another row of the list: hidden once the personal one is selected.
    parent != 0 && parent == bar.list() && bar.state == State::Personal
}

/// The pad buttons kept from the player on the map: all that open the
/// categories and tabs, but with the personal category on its own, those
/// that open and leave it.
pub fn pad_mask() -> u32 {
    use crate::input::{DOWN, LB, LEFT, RB, RIGHT, UP};
    let all = UP | DOWN | LEFT | RIGHT | LB | RB;
    if !on() {
        return all;
    }
    match BAR.lock().map(|b| b.state).unwrap_or(State::Hidden) {
        State::Personal => LB | RB,
        _ => all,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: usize = 0x1_0000_1000;

    #[test]
    fn up_moves_from_the_story_to_the_personal_category() {
        let mut b = Bar::new();
        // Just open: the game's bar, no tap yet.
        assert_eq!(b.look(1000, L, STORY_KEY, 1), Step::Nothing);
        assert_eq!(b.state, State::Moving);
        assert_eq!(b.look(1000 + SETTLE_MS, L, STORY_KEY, 1), Step::TapUp);
        // Waits for the tap to show.
        assert_eq!(
            b.look(1000 + SETTLE_MS + 50, L, STORY_KEY, 1),
            Step::Nothing
        );
        assert_eq!(
            b.look(1000 + SETTLE_MS + 100, L, PERSONAL_KEY, 0),
            Step::Nothing
        );
        assert_eq!(b.state, State::Personal);
        // Stays so while the map is open.
        assert_eq!(b.look(1500, L, PERSONAL_KEY, 0), Step::Nothing);
        assert_eq!(b.state(1600), State::Personal);
    }

    #[test]
    fn an_unknown_key_or_too_many_taps_hide_the_bar() {
        let mut b = Bar::new();
        for t in (0..=GIVE_UP_MS).step_by(100) {
            assert_eq!(b.look(1000 + t, L, 0x1234_5678, 1), Step::Nothing);
            assert_eq!(b.state, State::Moving);
        }
        assert_eq!(
            b.look(1000 + GIVE_UP_MS + 100, L, 0x1234_5678, 1),
            Step::Nothing
        );
        assert_eq!(b.state, State::Hidden);

        let mut b = Bar::new();
        let mut t = 5000;
        let mut taps = 0;
        loop {
            if b.look(t, L, CARS_KEY, 2) == Step::TapUp {
                taps += 1;
            }
            if b.state != State::Moving || t > 5000 + GIVE_UP_MS * 2 {
                break;
            }
            t += 50;
        }
        // Hidden after the last tap had its time, before giving up.
        assert!(t < 5000 + GIVE_UP_MS, "{t}");
        assert_eq!(taps, MAX_TAPS);
        assert_eq!(b.state, State::Hidden);

        // An index past the rows is not trusted.
        let mut b = Bar::new();
        assert_eq!(b.look(9000, L, PERSONAL_KEY, 7), Step::Nothing);
        assert_eq!(b.state, State::Moving);
    }

    #[test]
    fn a_list_never_found_hides_the_bar() {
        let mut b = Bar::new();
        let mut t = 1000;
        while t <= 1000 + GIVE_UP_MS {
            assert_eq!(b.state(t), State::Moving);
            t += 100;
        }
        assert_eq!(b.state(t), State::Hidden);
    }

    #[test]
    fn each_opening_starts_again() {
        let mut b = Bar::new();
        b.look(1000, L, PERSONAL_KEY, 0);
        assert_eq!(b.state, State::Personal);
        // Closed, then opened again (a new list): the game selects the
        // story again.
        assert_eq!(b.state(1000 + CLOSED_AFTER_MS + 100), State::Moving);
        assert_eq!(b.look(1600, L + 0x400, STORY_KEY, 1), Step::Nothing);
        assert_eq!(b.list(), L + 0x400);
        // A second list in the same opening is not expected.
        b.look(1700, L, STORY_KEY, 1);
        assert_eq!(b.state, State::Hidden);
    }
}
