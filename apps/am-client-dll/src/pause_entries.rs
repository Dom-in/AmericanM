//! Resources' entries in the game's pause menu (`AddPauseMenuEntry`).
//!
//! The menu (build b99f876b) is built from the game's data each time it
//! opens, and the game's data has six entries: Map, Game, Store, Help,
//! Photo studio and Settings. AmericanM hides the four in the middle
//! ([`crate::pmhook`]). Those four are the places for resources' entries:
//! a place in use is shown again, with the resource's label, and picking
//! it does not open the game's screen but tells the resource. So there is
//! room for [`PLACES`] entries, all resources together, and they show
//! between Map and Settings in the order of their places.
//!
//! This table says which place holds which entry. It is read by the
//! game's UI thread (through [`used`], lock-free) and changed by the
//! scripts' thread.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use am_client_script::pause::EntryOp;

/// Places for entries: the game's hidden entries.
pub const PLACES: usize = 4;

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    resource: String,
    id: String,
    label: String,
}

static TABLE: Mutex<[Option<Entry>; PLACES]> = Mutex::new([const { None }; PLACES]);
/// One bit per place in use.
static USED: AtomicU8 = AtomicU8::new(0);
/// What the player picked, not yet told: (resource, id).
static PICKS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// What changed, for the caller to act on.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Place `place` shows `label` from now on.
    Label { place: usize, label: String },
    /// Nothing to show: the menu is full (the client log says so).
    Full,
    /// Nothing for the caller to do (an entry removed, or one that was not there).
    None,
}

fn sync_used(t: &[Option<Entry>; PLACES]) {
    let bits = t
        .iter()
        .enumerate()
        .filter(|(_, e)| e.is_some())
        .fold(0u8, |b, (i, _)| b | 1 << i);
    USED.store(bits, Ordering::Relaxed);
}

/// Carries out a resource's request for its entries.
pub fn apply(resource: &str, op: &EntryOp) -> Change {
    let mut t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let change = match op {
        EntryOp::Set { id, label } => {
            let at = t
                .iter()
                .position(|e| {
                    e.as_ref()
                        .is_some_and(|e| e.resource == resource && e.id == *id)
                })
                .or_else(|| t.iter().position(Option::is_none));
            match at {
                Some(place) => {
                    t[place] = Some(Entry {
                        resource: resource.to_owned(),
                        id: id.clone(),
                        label: label.clone(),
                    });
                    Change::Label {
                        place,
                        label: label.clone(),
                    }
                }
                None => Change::Full,
            }
        }
        EntryOp::Remove { id } => {
            if let Some(e) = t.iter_mut().find(|e| {
                e.as_ref()
                    .is_some_and(|e| e.resource == resource && e.id == *id)
            }) {
                *e = None;
            }
            Change::None
        }
    };
    sync_used(&t);
    change
}

/// A resource stopped: its entries go.
pub fn resource_stopped(resource: &str) {
    let mut t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    for e in t.iter_mut() {
        if e.as_ref().is_some_and(|e| e.resource == resource) {
            *e = None;
        }
    }
    sync_used(&t);
    PICKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(r, _)| r != resource);
}

/// Whether place `place` holds an entry (lock-free, for the UI thread).
pub fn used(place: usize) -> bool {
    place < PLACES && USED.load(Ordering::Relaxed) & (1 << place) != 0
}

/// How many entries the menu has between Map and Settings.
pub fn count() -> usize {
    USED.load(Ordering::Relaxed).count_ones() as usize
}

/// The place shown on row `row` of the menu (Map is row 0), with the
/// places in use `bits`.
fn place_at(bits: u8, row: usize) -> Option<usize> {
    let row = row.checked_sub(1)?;
    (0..PLACES).filter(|p| bits & (1 << p) != 0).nth(row)
}

/// The place shown on row `row` of the menu now (Map is row 0).
pub fn place_at_row(row: usize) -> Option<usize> {
    place_at(USED.load(Ordering::Relaxed), row)
}

/// The label of the entry in `place` (tests).
#[cfg(test)]
fn label(place: usize) -> Option<String> {
    let t = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    t.get(place)?.as_ref().map(|e| e.label.clone())
}

/// The player picked the entry in `place` (from the game's UI thread).
pub fn picked(place: usize) {
    let Ok(t) = TABLE.try_lock() else {
        return;
    };
    if let Some(Some(e)) = t.get(place)
        && let Ok(mut p) = PICKS.try_lock()
    {
        p.push((e.resource.clone(), e.id.clone()));
    }
}

/// The picks since the last call: (resource, id).
pub fn take_picks() -> Vec<(String, String)> {
    std::mem::take(&mut *PICKS.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn set(res: &str, id: &str, label: &str) -> Change {
        apply(
            res,
            &EntryOp::Set {
                id: id.into(),
                label: label.into(),
            },
        )
    }

    fn remove(res: &str, id: &str) {
        apply(res, &EntryOp::Remove { id: id.into() });
    }

    #[test]
    fn entries_take_free_places_and_give_them_back() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for r in ["a", "b", "c"] {
            resource_stopped(r);
        }
        assert_eq!(
            set("a", "garage", "Garage"),
            Change::Label {
                place: 0,
                label: "Garage".into()
            }
        );
        assert_eq!(
            set("b", "garage", "Their garage"),
            Change::Label {
                place: 1,
                label: "Their garage".into()
            }
        );
        // The same id again: a new label in the same place.
        assert_eq!(
            set("a", "garage", "My garage"),
            Change::Label {
                place: 0,
                label: "My garage".into()
            }
        );
        set("a", "phone", "Phone");
        assert_eq!(
            set("c", "x", "X"),
            Change::Label {
                place: 3,
                label: "X".into()
            }
        );
        assert_eq!(set("c", "y", "Y"), Change::Full);
        assert_eq!(count(), 4);
        remove("b", "garage");
        assert!(!used(1) && used(0) && used(2));
        assert_eq!(
            set("c", "y", "Y"),
            Change::Label {
                place: 1,
                label: "Y".into()
            }
        );
        resource_stopped("c");
        assert_eq!((count(), used(1), used(3)), (2, false, false));
        assert_eq!(label(0).as_deref(), Some("My garage"));
        resource_stopped("a");
        assert_eq!(count(), 0);
    }

    #[test]
    fn rows_skip_the_free_places() {
        assert_eq!(place_at(0b1010, 0), None);
        assert_eq!(place_at(0b1010, 1), Some(1));
        assert_eq!(place_at(0b1010, 2), Some(3));
        assert_eq!(place_at(0b1010, 3), None);
        assert_eq!(place_at(0, 1), None);
    }

    #[test]
    fn picks_name_the_resource_and_go_when_it_stops() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for r in ["a", "b", "c"] {
            resource_stopped(r);
        }
        set("a", "garage", "Garage");
        set("b", "menu", "Menu");
        picked(1);
        picked(0);
        picked(3);
        resource_stopped("b");
        assert_eq!(take_picks(), [("a".to_owned(), "garage".to_owned())]);
        assert!(take_picks().is_empty());
        resource_stopped("a");
    }
}
