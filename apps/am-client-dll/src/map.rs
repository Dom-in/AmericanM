//! The whole map, open from the start (build b99f876b only).
//!
//! A sandbox has no story, so the pause map should not hide what the player
//! has not explored yet, nor draw the story's chapter border. Both come from
//! the game's map layers, read and set here with the game's own natives:
//!
//! - The map keeps one fog layer per key (a hash map behind the pointer at
//!   [`LAYERS`]: buckets at +0x120, bucket count at +0x128; each node is
//!   key at +0, layer at +8, next node at +0x10).
//! - Zones live in one table ([`ZONES`]: slot count at +0, slots at +8, 16
//!   bytes each with the zone key at +0, zero when empty). A zone is either
//!   a group of zones or one map area.
//! - [`REVEAL`] `(zone, layer)` marks a zone (a group with everything in it)
//!   as explored on a layer; [`LAYER_ON`] `(on, layer)` turns a layer's
//!   story overlay (the chapter border) on or off, layer 0 meaning all.

use am_memscan::Memory;

/// The pointer to the map's fog layers.
const LAYERS: usize = 0x07bc_7ea8;
/// The zone table: slot count (u32, a power of two), then the slots
/// pointer at +8.
const ZONES: usize = 0x0ab5_d228;
/// Native `(zone, layer)`: reveal a zone on a layer.
const REVEAL: usize = 0x044c_2720;
/// Native `(on, layer)`: a layer's story overlay on or off.
const LAYER_ON: usize = 0x044c_36e0;
/// The hashes those handlers carry, checked before anything is called.
const REVEAL_HASH: u64 = 0xd914_996c_7138_7ff6;
const LAYER_ON_HASH: u64 = 0x0815_ac2c_9cd5_5ef4;

/// Keys of the map's fog layers.
fn layer_keys(mem: &impl Memory, base: usize) -> Vec<u32> {
    let mut keys = Vec::new();
    let Some(owner) = read_usize(mem, base + LAYERS) else {
        return keys;
    };
    let (Some(buckets), Some(count)) =
        (read_usize(mem, owner + 0x120), read_u32(mem, owner + 0x128))
    else {
        return keys;
    };
    for i in 0..count.min(4096) as usize {
        let mut node = read_usize(mem, buckets + i * 8).unwrap_or(0);
        let mut hops = 0;
        while node != 0 && hops < 64 {
            if let Some(k) = read_u32(mem, node) {
                keys.push(k);
            }
            node = read_usize(mem, node + 0x10).unwrap_or(0);
            hops += 1;
        }
    }
    keys
}

/// Every zone key in the zone table.
fn zone_keys(mem: &impl Memory, base: usize) -> Vec<u32> {
    let (Some(count), Some(slots)) = (
        read_u32(mem, base + ZONES),
        read_usize(mem, base + ZONES + 8),
    ) else {
        return Vec::new();
    };
    let n = (count as usize).min(1 << 20);
    let mut raw = vec![0u8; n * 16];
    if n == 0 || !mem.read(slots, &mut raw) {
        return Vec::new();
    }
    zone_keys_in(&raw)
}

/// The keys of the used 16-byte slots.
fn zone_keys_in(raw: &[u8]) -> Vec<u32> {
    raw.as_chunks::<16>()
        .0
        .iter()
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .filter(|&k| k != 0)
        .collect()
}

fn read_usize(mem: &impl Memory, at: usize) -> Option<usize> {
    let mut b = [0u8; 8];
    mem.read(at, &mut b)
        .then(|| u64::from_le_bytes(b) as usize)
        .filter(|&v| v != 0)
}

fn read_u32(mem: &impl Memory, at: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    mem.read(at, &mut b).then(|| u32::from_le_bytes(b))
}

/// The (zone, layer) pairs not revealed yet.
fn new_pairs(
    done: &std::collections::HashSet<(u32, u32)>,
    layers: &[u32],
    zones: &[u32],
) -> Vec<(u32, u32)> {
    layers
        .iter()
        .flat_map(|&l| zones.iter().map(move |&z| (z, l)))
        .filter(|p| !done.contains(p))
        .collect()
}

/// Keeps the whole map open: every zone revealed on every fog layer and
/// the chapter border off. Call once the world is up; it never returns.
///
/// The zone table fills as the game loads the map's zones: with no story
/// progress only the start area's zones are there at first (about 150 of
/// several thousand), so revealing once leaves most of the map under fog.
/// This looks again every two seconds and reveals what came in since.
pub fn keep_open(base: usize, mut log: impl FnMut(String)) {
    if crate::natives::hash_at(REVEAL) != Some(REVEAL_HASH)
        || crate::natives::hash_at(LAYER_ON) != Some(LAYER_ON_HASH)
    {
        log("map stays as the game has it (natives not as expected)".into());
        return;
    }
    let mem = am_memscan::SelfProcess;
    let mut done = std::collections::HashSet::new();
    let mut said_empty = false;
    loop {
        let layers = layer_keys(&mem, base);
        let zones = zone_keys(&mem, base);
        if layers.is_empty() || zones.is_empty() {
            if !said_empty {
                log(format!(
                    "map: waiting for its zones ({} layers, {} zones)",
                    layers.len(),
                    zones.len()
                ));
                said_empty = true;
            }
        } else {
            let pairs = new_pairs(&done, &layers, &zones);
            if !pairs.is_empty() {
                let calls: Vec<Vec<u64>> = pairs
                    .iter()
                    .map(|&(z, l)| vec![u64::from(z), u64::from(l)])
                    .collect();
                let revealed = crate::natives::call_each(REVEAL, &calls);
                let border = crate::natives::call(LAYER_ON, &[0, 0]).is_some();
                done.extend(pairs);
                log(format!(
                    "map opened: {revealed}/{} new zone reveals ({} zones on {} layers so far), chapter border {}",
                    calls.len(),
                    zones.len(),
                    layers.len(),
                    if border { "off" } else { "unchanged" }
                ));
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_keys_skip_empty_slots() {
        let mut raw = vec![0u8; 16 * 4];
        raw[16..20].copy_from_slice(&0x1234u32.to_le_bytes());
        raw[48..52].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        raw[52..56].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(zone_keys_in(&raw), vec![0x1234, 0xdead_beef]);
    }

    #[test]
    fn only_zones_not_yet_revealed_are_asked_for() {
        let mut done = std::collections::HashSet::new();
        let first = new_pairs(&done, &[1, 2], &[10]);
        assert_eq!(first, vec![(10, 1), (10, 2)]);
        done.extend(first);
        // A zone came in: only it, on both layers.
        assert_eq!(new_pairs(&done, &[1, 2], &[10, 11]), vec![(11, 1), (11, 2)]);
        // A new layer: every zone on it.
        done.extend([(11, 1), (11, 2)]);
        assert_eq!(
            new_pairs(&done, &[1, 2, 3], &[10, 11]),
            vec![(10, 3), (11, 3)]
        );
        assert!(new_pairs(&done, &[1, 2], &[10, 11]).is_empty());
    }
}
