//! No game icons on the map (build b99f876b only).
//!
//! FiveM-like: the map shows the player and their waypoint, and whatever
//! resources add, not the story's bus stops, shops or sights. Every map
//! icon the game draws is tied to a style record (0x70 bytes, the vtable at
//! [`STYLE_VTBL`] at +0, the style's key hash at +0x40, a group hash at
//! +0x54). The records are read from the game's data a few seconds after
//! start, about 1600 of them in pool pages. Giving a record a key no icon
//! asks for leaves its icons with no style, so they are not drawn. The
//! player's and the waypoint's records keep theirs.

use am_memscan::Memory;

/// The style records' vtable (image offset).
const STYLE_VTBL: usize = 0x0630_e580;
const KEY: usize = 0x40;
/// Keys kept: the player marker's four parts (found by hiding halves of
/// the keys in game: the arrow 0x607ab926 `blip_marker_circle` and
/// 0x705969f6, the ring 0xaed960bf, the dot 0xbfbb2f30), `blip_player`,
/// `blip_player_bg` and `blip_waypoint`.
const KEEP: [u32; 7] = [
    0x607a_b926,
    0x7059_69f6,
    0xaed9_60bf,
    0xbfbb_2f30,
    0xe0c5_9962,
    0x3d60_ed16,
    0x9d9c_bba2,
];
/// Whether [`hide_all`] is over (done or given up).
static SETTLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the game's icons are hidden by now (or will not be).
pub fn settled() -> bool {
    SETTLED.load(std::sync::atomic::Ordering::Acquire)
}

/// The records hidden, with their own keys (for [`unhide`]).
static HIDDEN: std::sync::Mutex<Vec<(usize, u32)>> = std::sync::Mutex::new(Vec::new());

/// Gives the records of style key `key` their key back, so icons that use
/// it (a resource's) are drawn again. Returns how many.
pub fn unhide(key: u32) -> usize {
    let Ok(mut hidden) = HIDDEN.lock() else {
        return 0;
    };
    if key == 0 {
        return 0;
    }
    let mut n = 0;
    hidden.retain(|&(a, k)| {
        if k != key {
            return true;
        }
        // SAFETY: a style record hidden by `hide_all`, kept for the
        // session; its key field.
        unsafe { ((a + KEY) as *mut u32).write_volatile(k) };
        n += 1;
        false
    });
    n
}

/// The style record at `at`'s own key, hidden or not.
pub fn own_key(at: usize) -> u32 {
    if let Ok(hidden) = HIDDEN.lock()
        && let Some(&(_, k)) = hidden.iter().find(|&&(a, _)| a == at)
    {
        return k;
    }
    // SAFETY: a style record the caller found; its key field.
    unsafe { ((at + KEY) as *const u32).read_volatile() }
}

/// The game reads in fewer than this many records only while starting.
const MIN_RECORDS: usize = 1000;

/// Record addresses in one block of memory read from `at`: 16-byte
/// aligned qwords equal to `vtbl`.
fn records_in(at: usize, raw: &[u8], vtbl: u64) -> impl Iterator<Item = usize> + '_ {
    let skip = (16 - at % 16) % 16;
    raw.get(skip..)
        .unwrap_or(&[])
        .as_chunks::<16>()
        .0
        .iter()
        .enumerate()
        .filter(move |(_, c)| u64::from_le_bytes(c[..8].try_into().unwrap()) == vtbl)
        .map(move |(i, _)| at + skip + i * 16)
}

/// Every style record in `mem`, except in `skip` (the caller's stack).
fn find(mem: &impl Memory, base: usize, skip: usize) -> Vec<usize> {
    let vtbl = (base + STYLE_VTBL) as u64;
    let mut found = Vec::new();
    let mut buf = vec![0u8; 1 << 20];
    for r in mem.regions() {
        if (r.base..r.base + r.size).contains(&skip) {
            continue;
        }
        let mut at = r.base;
        while at < r.base + r.size {
            let n = buf.len().min(r.base + r.size - at);
            if mem.read(at, &mut buf[..n]) {
                found.extend(records_in(at, &buf[..n], vtbl));
            }
            at += n;
        }
    }
    found
}

/// The key a hidden record gets: one no icon asks for.
fn hidden_key(i: usize) -> u32 {
    0x0bad_0000 | (i as u32 & 0xffff)
}

/// Waits for the style records (scanning every half second for up to two
/// minutes) and hides every icon but the player's and the waypoint's. Runs
/// on a thread of its own; returns what it did, for the log.
pub fn hide_all(base: usize) -> String {
    let mem = am_memscan::SelfProcess;
    let t0 = std::time::Instant::now();
    let marker = 0u8;
    let skip = &marker as *const u8 as usize;
    let mut last = 0;
    loop {
        let found = find(&mem, base, skip);
        // Two scans in a row with the same count: all of them are in.
        if found.len() >= MIN_RECORDS && found.len() == last {
            let mut hidden = 0;
            let mut list = HIDDEN.lock().unwrap_or_else(|e| e.into_inner());
            for (i, &a) in found.iter().enumerate() {
                let mut k = [0u8; 4];
                if !mem.read(a + KEY, &mut k) || KEEP.contains(&u32::from_le_bytes(k)) {
                    continue;
                }
                list.push((a, u32::from_le_bytes(k)));
                // SAFETY: a style record found above (its vtable checked),
                // which the game keeps for the whole session; a u32 field.
                unsafe { ((a + KEY) as *mut u32).write_volatile(hidden_key(i)) };
                hidden += 1;
            }
            drop(list);
            SETTLED.store(true, std::sync::atomic::Ordering::Release);
            return format!(
                "map icons: {hidden} of {} styles hidden after {:.1} s",
                found.len(),
                t0.elapsed().as_secs_f32()
            );
        }
        last = found.len();
        if t0.elapsed() > std::time::Duration::from_secs(120) {
            SETTLED.store(true, std::sync::atomic::Ordering::Release);
            return format!("map icons: only {last} styles found; left as they are");
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_aligned_vtable_matches() {
        let vtbl = 0x7ff9_804c_e580u64;
        let mut raw = vec![0u8; 0x100];
        for at in [0x10usize, 0x80, 0x88] {
            raw[at..at + 8].copy_from_slice(&vtbl.to_le_bytes());
        }
        // Read from an address 8 bytes off 16: offsets 0x88 are aligned.
        let got: Vec<_> = records_in(0x1008, &raw, vtbl).collect();
        assert_eq!(got, [0x1008 + 0x88]);
        let got: Vec<_> = records_in(0x1000, &raw, vtbl).collect();
        assert_eq!(got, [0x1010, 0x1080]);
    }

    #[test]
    fn hidden_keys_are_never_kept_ones() {
        for i in 0..2000 {
            assert!(!KEEP.contains(&hidden_key(i)));
        }
    }
}
