//! Game text replaced by ours (build b99f876b only).
//!
//! The map labels the player's marker with the story hero's word for
//! "player" in the game's language; a sandbox calls it "Player". The text
//! comes from the game's loaded text table, found and edited here:
//!
//! - A table starts with [`MAGIC`] (u32), then its entry count shifted
//!   left by 4 (u32), the entry array at +0x08 and the lookup at +0x28.
//! - An entry is 16 bytes: [`ENTRY_VT`] (in the image) at +0, the text
//!   (a NUL-terminated UTF-8 string) at +8.
//! - The lookup is 4096 groups of 0x110 bytes: 16 tag bytes, then 16
//!   slots of 16 bytes (key u32 at +0, entry pointer at +8). A key's group
//!   is `(key >> 7) & 0xfff`; the key is the joaat hash of the lower-case
//!   text name.
//!
//! Only the text pointer of an entry is changed, to a string this module
//! owns for the life of the process. The table is rebuilt when the game's
//! language changes, so the edit is checked and made again every few
//! seconds.

use std::ffi::CString;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use am_memscan::Memory;

/// First u32 of a text table.
const MAGIC: u32 = 0xa847_8889;
/// The vtable (image offset) every text entry starts with.
const ENTRY_VT: usize = 0x0650_1a20;
/// Smaller tables (mission text) also exist; the game's main one has
/// tens of thousands of entries.
const MIN_ENTRIES: u32 = 0x1000;
const GROUP: usize = 0x110;

/// The texts AmericanM replaces: (name, text).
pub const OVERRIDES: &[(&str, &str)] = &[("blip_player", "Player")];

fn read_usize(mem: &impl Memory, at: usize) -> Option<usize> {
    let mut b = [0u8; 8];
    mem.read(at, &mut b)
        .then(|| u64::from_le_bytes(b) as usize)
        .filter(|&v| v != 0)
}

/// The entry count of the table at `at`, if one is there.
fn table_at(mem: &impl Memory, at: usize, image: usize) -> Option<u32> {
    let mut h = [0u8; 0x30];
    if !mem.read(at, &mut h) || h[..4] != MAGIC.to_le_bytes() {
        return None;
    }
    let count = u32::from_le_bytes(h[4..8].try_into().ok()?) >> 4;
    let entries = u64::from_le_bytes(h[8..16].try_into().ok()?) as usize;
    let lookup = u64::from_le_bytes(h[0x28..0x30].try_into().ok()?) as usize;
    let mut probe = [0u8; 1];
    (count >= MIN_ENTRIES
        && read_usize(mem, entries) == Some(image + ENTRY_VT)
        && mem.read(lookup, &mut probe))
    .then_some(count)
}

/// The game's main text table: the largest one in memory.
pub fn find_table(mem: &impl Memory, image: usize) -> Option<usize> {
    let mut best: Option<(u32, usize)> = None;
    let mut buf = vec![0u8; 1 << 20];
    let magic = MAGIC.to_le_bytes();
    for r in mem.regions() {
        let mut at = r.base;
        let end = r.base + r.size;
        while at < end {
            let k = buf.len().min(end - at);
            if mem.read(at, &mut buf[..k]) {
                for i in (0..k.saturating_sub(3)).step_by(8) {
                    if buf[i..i + 4] != magic {
                        continue;
                    }
                    if let Some(n) = table_at(mem, at + i, image)
                        && best.is_none_or(|(m, _)| n > m)
                    {
                        best = Some((n, at + i));
                    }
                }
            }
            at += k;
        }
    }
    best.map(|(_, at)| at)
}

/// The entry for `key` in the table at `table`.
pub fn entry(mem: &impl Memory, table: usize, key: u32) -> Option<usize> {
    let lookup = read_usize(mem, table + 0x28)?;
    let mut g = [0u8; GROUP];
    if !mem.read(lookup + ((key >> 7) & 0xfff) as usize * GROUP, &mut g) {
        return None;
    }
    (0..16).find_map(|i| {
        let s: &[u8; 16] = g[16 + i * 16..32 + i * 16].try_into().ok()?;
        let k = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let e = u64::from_le_bytes([s[8], s[9], s[10], s[11], s[12], s[13], s[14], s[15]]);
        (k == key && e != 0).then_some(e as usize)
    })
}

/// Points every override's entry at its text; the count changed.
fn apply(mem: &impl Memory, table: usize, image: usize, texts: &[(u32, usize)]) -> usize {
    let mut changed = 0;
    for &(key, text) in texts {
        let Some(e) = entry(mem, table, key) else {
            continue;
        };
        if read_usize(mem, e) != Some(image + ENTRY_VT) {
            continue;
        }
        if read_usize(mem, e + 8).is_some_and(|t| t != text) {
            // SAFETY: `e` was just read as a live text entry (its vtable
            // checked); +8 is its text pointer, and `text` lives forever.
            unsafe { ((e + 8) as *mut usize).write_volatile(text) };
            changed += 1;
        }
    }
    changed
}

/// A lookup slot's tag when the slot is empty.
const EMPTY: u8 = 0x80;

/// The game's main table once [`keep`] has found it (0 until then).
static TABLE: AtomicUsize = AtomicUsize::new(0);

/// A text entry of ours, laid out as the game's: [`ENTRY_VT`] then the
/// text. Lives for the process; the text pointer is swapped when the text
/// changes.
#[repr(C)]
struct Entry {
    vt: usize,
    text: AtomicUsize,
}

/// The texts added under keys of ours (see [`set`]): key, our entry, and
/// the text itself (kept so that its pointer stays valid).
static ADDED: Mutex<Vec<(String, u32, &'static Entry, CString)>> = Mutex::new(Vec::new());

/// The key AmericanM uses for its text `name`: a hash of its own, not the
/// game's (its keys hash names its way), so the two do not meet.
pub fn our_key(name: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in b"americanm:".iter().chain(name.as_bytes()) {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h.max(1)
}

/// Puts `text` into the game's text under a key of ours for `name`, now if
/// the table is known (and again by [`keep`] whenever the table is
/// rebuilt); a text set again is changed in place. Returns the key: the
/// first of `name`'s keys ([`our_key`] of "name", "name#1", ...) whose
/// place in the table has room, as the table's places hold 16 keys each and
/// many are full.
pub fn set(image: usize, name: &str, text: &str) -> u32 {
    put(image, name, text, |n| {
        if n == 0 {
            our_key(name)
        } else {
            our_key(&format!("{name}#{n}"))
        }
    })
}

/// The `n`th of the names [`set_game_style`] tries for `name`.
pub fn game_style_name(name: &str, n: usize) -> String {
    if n == 0 {
        name.to_owned()
    } else {
        format!("{name}_{n}")
    }
}

/// As [`set`], but keyed as the game keys its own texts: the joaat hash of
/// the name. Returns the name used ([`game_style_name`] of `name`), for
/// game data that names a text instead of giving its key.
pub fn set_game_style(image: usize, name: &str, text: &str) -> String {
    let key = put(image, name, text, |n| {
        am_protocol::joaat(&game_style_name(name, n))
    });
    (0..64)
        .map(|n| game_style_name(name, n))
        .find(|g| am_protocol::joaat(g) == key)
        .unwrap_or_else(|| name.to_owned())
}

/// Whether the game's main text table (once found) has a text under `key`.
pub fn has_key(key: u32) -> bool {
    let table = TABLE.load(Ordering::Acquire);
    table != 0 && entry(&am_memscan::SelfProcess, table, key).is_some()
}

/// [`set`] with the keys `candidate(0)`, `candidate(1)`, ... to pick from.
fn put(image: usize, name: &str, text: &str, candidate: impl Fn(usize) -> u32) -> u32 {
    let mut added = ADDED.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(text) = CString::new(text.replace('\0', "")) else {
        return added
            .iter()
            .find(|a| a.0 == name)
            .map_or_else(|| candidate(0), |a| a.1);
    };
    let table = TABLE.load(Ordering::Acquire);
    let (key, entry) = match added.iter_mut().find(|a| a.0 == name) {
        Some((_, key, e, t)) => {
            if t.as_bytes() != text.as_bytes() {
                e.text.store(text.as_ptr() as usize, Ordering::Release);
                // The old text stays alive until the entry points away.
                let old = std::mem::replace(t, text);
                std::mem::forget(old);
            }
            (*key, *e)
        }
        None => {
            let mem = am_memscan::SelfProcess;
            let key = (0..64)
                .map(&candidate)
                .find(|&k| {
                    !added.iter().any(|a| a.1 == k)
                        && (table == 0
                            // SAFETY: the table `keep` found and checks.
                            || (entry(&mem, table, k).is_none() && unsafe { room(table, k) }))
                })
                .unwrap_or_else(|| candidate(0));
            let e: &'static Entry = Box::leak(Box::new(Entry {
                vt: image + ENTRY_VT,
                text: AtomicUsize::new(text.as_ptr() as usize),
            }));
            added.push((name.to_string(), key, e, text));
            (key, e)
        }
    };
    if table != 0 {
        // SAFETY: the table `keep` found and checks; `entry` lives forever.
        unsafe { insert(table, key, entry as *const Entry as usize) };
    }
    key
}

/// Whether `key`'s place in the table has room for one more.
///
/// # Safety
/// `table` is the game's live text table.
unsafe fn room(table: usize, key: u32) -> bool {
    // SAFETY: the caller's promise; as `insert` reads it.
    unsafe {
        let lookup = *((table + 0x28) as *const usize);
        if lookup == 0 {
            return false;
        }
        let tags = (lookup + ((key >> 7) & 0xfff) as usize * GROUP) as *const u8;
        (0..16).any(|i| *tags.add(i) == EMPTY)
    }
}

/// Adds `key` -> `entry` to the lookup of the table at `table`: in a free
/// slot of the key's group, the tag written last (a reader sees the slot
/// only once it is whole). False when the key is the game's or the group
/// has no free slot.
///
/// # Safety
/// `table` must be the game's live main table.
unsafe fn insert(table: usize, key: u32, entry: usize) -> bool {
    // SAFETY: the caller's promise; the lookup is 4096 groups of GROUP
    // bytes, the group picked by the key as the game picks it.
    unsafe {
        let lookup = *((table + 0x28) as *const usize);
        if lookup == 0 {
            return false;
        }
        let g = lookup + ((key >> 7) & 0xfff) as usize * GROUP;
        let tags = g as *mut u8;
        let slot = |i: usize| g + 16 + i * 16;
        for i in 0..16 {
            if *tags.add(i) != EMPTY && *(slot(i) as *const u32) == key {
                return *((slot(i) + 8) as *const usize) == entry;
            }
        }
        for i in 0..16 {
            if *tags.add(i) == EMPTY {
                std::ptr::write_volatile(slot(i) as *mut u32, key);
                std::ptr::write_volatile((slot(i) + 8) as *mut usize, entry);
                std::sync::atomic::fence(Ordering::Release);
                std::ptr::write_volatile(tags.add(i), (key & 0x7f) as u8);
                return true;
            }
        }
        false
    }
}

/// Puts every added text into the table at `table`; the count added now.
fn insert_added(table: usize) -> usize {
    let added = ADDED.lock().unwrap_or_else(|e| e.into_inner());
    let mem = am_memscan::SelfProcess;
    let mut n = 0;
    for (_, key, e, _) in added.iter() {
        let ours = *e as *const Entry as usize;
        if entry(&mem, table, *key) != Some(ours) {
            // SAFETY: `table` was just checked by `keep`; the entry lives
            // forever.
            if unsafe { insert(table, *key, ours) } {
                n += 1;
            }
        }
    }
    n
}

/// Keeps [`OVERRIDES`] in the game's text, for the life of the process.
#[cfg(windows)]
pub fn keep(image: usize, mut log: impl FnMut(String)) -> ! {
    let mem = am_memscan::SelfProcess;
    let texts: Vec<(u32, usize)> = OVERRIDES
        .iter()
        .map(|(name, text)| {
            let s = std::ffi::CString::new(*text).expect("no NUL in our texts");
            (am_protocol::joaat(name), s.into_raw() as usize)
        })
        .collect();
    let mut table: Option<usize> = None;
    loop {
        if table.is_none_or(|t| table_at(&mem, t, image).is_none()) {
            table = find_table(&mem, image);
            if let Some(t) = table {
                log(format!("text: game text table at {t:#x}"));
            }
        }
        if let Some(t) = table {
            TABLE.store(t, Ordering::Release);
            let n = apply(&mem, t, image, &texts);
            if n > 0 {
                log(format!("text: {n} game text(s) replaced"));
            }
            let n = insert_added(t);
            if n > 0 {
                log(format!("text: {n} text(s) of ours added"));
            }
        } else {
            TABLE.store(0, Ordering::Release);
        }
        std::thread::sleep(std::time::Duration::from_secs(if table.is_some() {
            2
        } else {
            20
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_memscan::Region;
    use std::cell::RefCell;

    /// One flat block of memory at `base`.
    struct Fake {
        base: usize,
        bytes: RefCell<Vec<u8>>,
    }

    impl Fake {
        fn put(&self, at: usize, v: &[u8]) {
            let o = at - self.base;
            self.bytes.borrow_mut()[o..o + v.len()].copy_from_slice(v);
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

    const IMAGE: usize = 0x7000_0000;

    /// A table at `at` with `count` entries, its entry array at `entries`
    /// and its lookup at `lookup`.
    fn table(m: &Fake, at: usize, count: u32, entries: usize, lookup: usize) {
        m.put(at, &MAGIC.to_le_bytes());
        m.put(at + 4, &(count << 4).to_le_bytes());
        m.put(at + 8, &(entries as u64).to_le_bytes());
        m.put(at + 0x28, &(lookup as u64).to_le_bytes());
        m.put(entries, &((IMAGE + ENTRY_VT) as u64).to_le_bytes());
    }

    #[test]
    fn the_largest_table_is_the_games_and_a_key_finds_its_entry() {
        let base = 0x1_0000_0000;
        let m = Fake {
            base,
            bytes: RefCell::new(vec![0; 0x20_0000]),
        };
        let lookup = base + 0x10_0000;
        table(&m, base + 0x100, 0x2000, base + 0x1000, lookup);
        table(&m, base + 0x200, 0x9000, base + 0x2000, lookup);
        // Too small to be the main table.
        table(&m, base + 0x300, 0x10, base + 0x3000, lookup);
        assert_eq!(find_table(&m, IMAGE), Some(base + 0x200));

        let key = am_protocol::joaat("blip_player");
        let group = lookup + ((key >> 7) & 0xfff) as usize * GROUP;
        let e = base + 0x2010;
        m.put(group + 16 + 3 * 16, &key.to_le_bytes());
        m.put(group + 16 + 3 * 16 + 8, &(e as u64).to_le_bytes());
        assert_eq!(entry(&m, base + 0x200, key), Some(e));
        assert_eq!(entry(&m, base + 0x200, key ^ 1), None);
    }
}
