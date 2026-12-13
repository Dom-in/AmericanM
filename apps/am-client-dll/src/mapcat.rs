//! A read-only look at the pause map's category bar, to find where the game
//! keeps the selected category (build b99f876b only, #98). Off unless
//! `AMERICANM_MAP_CATEGORY_LOG=1`; it changes nothing in the game.
//!
//! What is known: the bar is a list panel (id [`LIST`]) whose rows are
//! panels with their parent at +0x70. The personal row ([`PERSONAL`]) and
//! the story row ([`STORY`]) have the same ids in every run. The list holds
//! the selected category's key at +0x28c and +0x33c and its index at
//! +0x370, but those are copies: writing them changes nothing. What they
//! are copied from is not known yet, and could not be found from the code
//! alone.
//!
//! So this looks for it while the game runs: the first time the map is up
//! it notes every 4-byte value in the game's memory equal to the list's key
//! (+0x28c). Each time the key changes (the player picks another category)
//! it keeps only the places that changed with it. What is left after two or
//! three changes holds the selection, and the log names the object each
//! place is in (the class's vtable, as the nearest image pointer before
//! it).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use am_memscan::Memory;

/// The category bar's list, and two of its rows (the personal and the
/// story category).
pub const LIST: u64 = 0xad38_d3cb_8646_b488;
pub const PERSONAL: u64 = 0xe791_3dff_8646_b488;
pub const STORY: u64 = 0x5d55_644f_8646_b488;

/// The map's screen hash (the low half of its panels' ids).
const MAP: u32 = 0x8646_b488;

/// Where a panel's id and its parent are.
const PANEL_ID: usize = 0x80;
const PANEL_PARENT: usize = 0x70;
/// The list's selected key (twice) and index.
const LIST_KEY: usize = 0x28c;
const LIST_KEY2: usize = 0x33c;
const LIST_INDEX: usize = 0x370;

/// The image's read-only data (rvas): vtables are there.
const RDATA: std::ops::Range<usize> = 0x5f4_1000..0x67e_2000;

/// More places than this holding the first key: not worth keeping.
const MAX_CANDIDATES: usize = 1 << 20;
/// At most this many places are listed one by one.
const LIST_AT_MOST: usize = 48;
/// How far back from a place its object's vtable is looked for.
const OWNER_BACK: usize = 0x800;

static ON: AtomicBool = AtomicBool::new(false);
/// The last rows seen of the personal and the story category.
static ROWS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Reads `AMERICANM_MAP_CATEGORY_LOG` once, at install.
pub fn init() -> bool {
    let on = std::env::var_os("AMERICANM_MAP_CATEGORY_LOG").is_some_and(|v| v == "1");
    ON.store(on, Ordering::Relaxed);
    on
}

/// A call on a panel (from [`crate::pmhook`]): keeps where the rows are.
pub fn panel(id: u64, this: usize) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    if id == PERSONAL {
        ROWS[0].store(this, Ordering::Relaxed);
    } else if id == STORY {
        ROWS[1].store(this, Ordering::Relaxed);
    }
}

fn read_u32(mem: &dyn Memory, at: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    mem.read(at, &mut b).then(|| u32::from_le_bytes(b))
}

fn read_u64(mem: &dyn Memory, at: usize) -> Option<u64> {
    let mut b = [0u8; 8];
    mem.read(at, &mut b).then(|| u64::from_le_bytes(b))
}

/// What the list shows: its address, then key, second key and index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListState {
    list: usize,
    key: u32,
    key2: u32,
    index: u32,
}

/// The list, found from a row (whose id must still be `row_id`): its
/// parent, if that has the list's id.
fn list_of(mem: &dyn Memory, row: usize, row_id: u64) -> Option<ListState> {
    if row == 0 || read_u64(mem, row + PANEL_ID)? != row_id {
        return None;
    }
    let list = read_u64(mem, row + PANEL_PARENT)? as usize;
    if list == 0 || read_u64(mem, list + PANEL_ID)? != LIST {
        return None;
    }
    Some(ListState {
        list,
        key: read_u32(mem, list + LIST_KEY)?,
        key2: read_u32(mem, list + LIST_KEY2)?,
        index: read_u32(mem, list + LIST_INDEX)?,
    })
}

/// Every 4-byte-aligned place in `mem` holding `value`; `None` past
/// [`MAX_CANDIDATES`].
fn find_all(mem: &dyn Memory, value: u32) -> Option<Vec<usize>> {
    const CHUNK: usize = 1 << 20;
    let want = value.to_le_bytes();
    let mut out = Vec::new();
    let mut buf = vec![0u8; CHUNK];
    for r in mem.regions() {
        let mut at = r.base;
        let end = r.base + r.size;
        while at < end {
            let n = CHUNK.min(end - at);
            if mem.read(at, &mut buf[..n]) {
                for (i, w) in buf[..n].as_chunks::<4>().0.iter().enumerate() {
                    if *w == want {
                        out.push(at + i * 4);
                        if out.len() > MAX_CANDIDATES {
                            return None;
                        }
                    }
                }
            }
            at += n;
            // Gently: in one run the map closed itself during the first
            // scan, which went at full speed.
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    Some(out)
}

/// The places that now hold `value`.
fn refine(mem: &dyn Memory, places: &[usize], value: u32) -> Vec<usize> {
    places
        .iter()
        .copied()
        .filter(|&p| read_u32(mem, p) == Some(value))
        .collect()
}

/// The object a place is in, as (vtable rva, offset): the nearest
/// 8-aligned pointer into the image's read-only data at most
/// [`OWNER_BACK`] bytes before it.
fn owner(mem: &dyn Memory, base: usize, place: usize) -> Option<(usize, usize)> {
    // Word by word, back to the first unreadable one (a region's start).
    let top = place & !7;
    (0..=OWNER_BACK / 8)
        .map_while(|i| top.checked_sub(i * 8))
        .map_while(|at| Some((at, read_u64(mem, at)?)))
        .find_map(|(at, v)| {
            let rva = (v as usize).checked_sub(base)?;
            RDATA.contains(&rva).then_some((rva, place - at))
        })
}

/// One line per place: address, value, owner.
fn describe(mem: &dyn Memory, base: usize, places: &[usize]) -> String {
    places
        .iter()
        .take(LIST_AT_MOST)
        .map(|&p| {
            let v = read_u32(mem, p).unwrap_or(0);
            match owner(mem, base, p) {
                Some((vt, off)) => format!("{p:#x}={v:#010x} (vt {vt:#x} +{off:#x})"),
                None => format!("{p:#x}={v:#010x}"),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The search: the places still following the list's key.
#[derive(Default)]
struct Search {
    /// The key the places held at the last look, and the places.
    key: u32,
    places: Option<Vec<usize>>,
    changes: u32,
}

impl Search {
    /// The list shows `key` now. Returns what to log.
    fn step(&mut self, mem: &dyn Memory, base: usize, key: u32) -> Option<String> {
        if key == 0 || key == self.key {
            return None;
        }
        let from = self.key;
        self.key = key;
        let Some(places) = self.places.take() else {
            return Some(match find_all(mem, key) {
                Some(p) => {
                    let n = p.len();
                    self.places = Some(p);
                    format!("map categories: {n} places hold the key {key:#010x}")
                }
                None => format!(
                    "map categories: over {MAX_CANDIDATES} places hold the key {key:#010x}; not followed"
                ),
            });
        };
        let left = refine(mem, &places, key);
        self.changes += 1;
        let line = format!(
            "map categories: key {from:#010x} -> {key:#010x} (change {}): {} of {} places followed it{}{}",
            self.changes,
            left.len(),
            places.len(),
            if left.is_empty() { "" } else { ": " },
            describe(mem, base, &left)
        );
        // None left: the next change starts a new search.
        self.places = (!left.is_empty()).then_some(left);
        Some(line)
    }
}

/// Watches the list while the map is up; logs what it shows and the
/// search. Never returns.
pub fn run(base: usize, mut log: impl FnMut(String)) {
    let mem = am_memscan::SelfProcess;
    let mut last: Option<ListState> = None;
    let mut search = Search::default();
    let mut was_open = false;
    log(format!(
        "map categories: watching (list {LIST:#x}, rows {PERSONAL:#x} and {STORY:#x}); read only"
    ));
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let open = crate::screens::open().contains(&MAP);
        if open != was_open {
            was_open = open;
            log(format!(
                "map categories: map {}",
                if open { "open" } else { "closed" }
            ));
            if !open {
                last = None;
            }
        }
        if !open {
            continue;
        }
        let state = [PERSONAL, STORY]
            .iter()
            .zip(&ROWS)
            .find_map(|(&id, row)| list_of(&mem, row.load(Ordering::Relaxed), id));
        let Some(s) = state else { continue };
        if last == Some(s) {
            continue;
        }
        if last.is_none_or(|l| l.list != s.list) {
            log(format!(
                "map categories: list at {:#x}, its parents {}",
                s.list,
                parents(&mem, base, s.list)
            ));
        }
        log(format!(
            "map categories: key {:#010x}, key2 {:#010x}, index {}",
            s.key, s.key2, s.index
        ));
        last = Some(s);
        if let Some(l) = search.step(&mem, base, s.key) {
            log(l);
        }
    }
}

/// A panel's parents (up to four): address, id and vtable rva.
fn parents(mem: &dyn Memory, base: usize, panel: usize) -> String {
    let mut out = Vec::new();
    let mut p = panel;
    for _ in 0..4 {
        let Some(up) = read_u64(mem, p + PANEL_PARENT).filter(|&v| v != 0) else {
            break;
        };
        p = up as usize;
        let id = read_u64(mem, p + PANEL_ID).unwrap_or(0);
        let vt = read_u64(mem, p).map_or(0, |v| (v as usize).wrapping_sub(base));
        out.push(format!("{p:#x} (id {id:#x}, vt {vt:#x})"));
    }
    if out.is_empty() {
        "none".into()
    } else {
        out.join(" < ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_memscan::Region;
    use std::cell::RefCell;

    /// Memory of our own: one block at a fixed address.
    struct Fake {
        base: usize,
        bytes: RefCell<Vec<u8>>,
    }

    impl Fake {
        fn new(base: usize, len: usize) -> Self {
            Self {
                base,
                bytes: RefCell::new(vec![0; len]),
            }
        }
        fn put(&self, at: usize, b: &[u8]) {
            let o = at - self.base;
            self.bytes.borrow_mut()[o..o + b.len()].copy_from_slice(b);
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<Region> {
            vec![Region {
                base: self.base,
                size: self.bytes.borrow().len(),
            }]
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let b = self.bytes.borrow();
            let Some(o) = addr.checked_sub(self.base) else {
                return false;
            };
            if o + buf.len() > b.len() {
                return false;
            }
            buf.copy_from_slice(&b[o..o + buf.len()]);
            true
        }
    }

    const IMAGE: usize = 0x1_4000_0000;

    #[test]
    fn the_list_is_found_from_a_row() {
        let m = Fake::new(0x10_0000, 0x2000);
        let (row, list) = (0x10_0100, 0x10_0800);
        m.put(row + PANEL_ID, &PERSONAL.to_le_bytes());
        m.put(row + PANEL_PARENT, &(list as u64).to_le_bytes());
        m.put(list + PANEL_ID, &LIST.to_le_bytes());
        m.put(list + LIST_KEY, &7u32.to_le_bytes());
        m.put(list + LIST_KEY2, &8u32.to_le_bytes());
        m.put(list + LIST_INDEX, &2u32.to_le_bytes());
        let s = list_of(&m, row, PERSONAL).unwrap();
        assert_eq!((s.list, s.key, s.key2, s.index), (list, 7, 8, 2));
        // A row that is now something else, or a parent that is not the list.
        assert_eq!(list_of(&m, row, STORY), None);
        m.put(list + PANEL_ID, &STORY.to_le_bytes());
        assert_eq!(list_of(&m, row, PERSONAL), None);
        assert_eq!(list_of(&m, 0, PERSONAL), None);
    }

    #[test]
    fn only_the_places_that_follow_the_key_are_kept() {
        let base = 0x20_0000;
        let m = Fake::new(base, 0x1000);
        let vt = (IMAGE + 0x600_0000) as u64;
        m.put(base + 0x100, &vt.to_le_bytes());
        for at in [0x140, 0x200, 0x204, 0x500] {
            m.put(base + at, &0xaaaa_aaaau32.to_le_bytes());
        }
        let mut s = Search::default();
        let first = s.step(&m, IMAGE, 0xaaaa_aaaa).unwrap();
        assert!(first.contains("4 places"), "{first}");
        // The same key again: nothing new.
        assert_eq!(s.step(&m, IMAGE, 0xaaaa_aaaa), None);
        // Two places follow the change, one keeps the old key.
        m.put(base + 0x140, &0xbbbb_bbbbu32.to_le_bytes());
        m.put(base + 0x204, &0xbbbb_bbbbu32.to_le_bytes());
        m.put(base + 0x500, &0u32.to_le_bytes());
        let line = s.step(&m, IMAGE, 0xbbbb_bbbb).unwrap();
        assert!(line.contains("2 of 4 places"), "{line}");
        assert!(line.contains("vt 0x6000000 +0x40"), "{line}");
        assert_eq!(s.places.as_deref(), Some(&[base + 0x140, base + 0x204][..]));
        // A key of 0 (nothing selected) is not followed.
        assert_eq!(s.step(&m, IMAGE, 0), None);
    }

    #[test]
    fn an_owner_is_a_pointer_into_read_only_data() {
        let base = 0x30_0000;
        let m = Fake::new(base, 0x1000);
        // Code and plain data pointers are not vtables.
        m.put(base + 0x80, &((IMAGE + 0x600_0000) as u64).to_le_bytes());
        m.put(base + 0x100, &((IMAGE + 0x1000) as u64).to_le_bytes());
        m.put(base + 0x108, &((IMAGE + 0x700_0000) as u64).to_le_bytes());
        assert_eq!(owner(&m, IMAGE, base + 0x110), Some((0x600_0000, 0x90)));
        assert_eq!(owner(&m, IMAGE, base + 0x84), Some((0x600_0000, 4)));
        assert_eq!(owner(&m, IMAGE, base + 0x40), None);
    }

    #[test]
    fn the_hook_keeps_rows_only_when_on() {
        ON.store(false, Ordering::Relaxed);
        panel(PERSONAL, 0x1234);
        assert_eq!(ROWS[0].load(Ordering::Relaxed), 0);
        ON.store(true, Ordering::Relaxed);
        panel(PERSONAL, 0x1234);
        panel(STORY, 0x5678);
        panel(LIST, 0x9999);
        assert_eq!(ROWS[0].load(Ordering::Relaxed), 0x1234);
        assert_eq!(ROWS[1].load(Ordering::Relaxed), 0x5678);
        ON.store(false, Ordering::Relaxed);
    }
}
