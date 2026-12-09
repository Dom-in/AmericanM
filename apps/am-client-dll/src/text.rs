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
            let n = apply(&mem, t, image, &texts);
            if n > 0 {
                log(format!("text: {n} game text(s) replaced"));
            }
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
