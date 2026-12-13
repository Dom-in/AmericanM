//! Whether the local player's character is dead, read from the running
//! title (build b99f876b only).
//!
//! Found by watching every component of the player's character while it
//! died from lethal falls (three deaths, in two games) and survived smaller
//! ones: one flag in character component 51 goes from 0 to 1 in the frame
//! the character dies and stays 1 until the game brings the player back
//! (about ten seconds later, when the title respawns them); it never moved
//! while the player was alive (walking, smaller falls, teleports). Next to
//! it a float runs up from 0 while dead. No health value was found in the
//! character's components, so there is none here.
//!
//! The character's components are found the way the title does: the
//! player record's handle gives an index into a table of component slots
//! per character, and each component has a pool of fixed-size elements.
//! Every read goes through [`Memory`], so a stale pointer is "not dead",
//! never a crash.

use am_memscan::Memory;

/// Global holding the local player's entity record.
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
/// The character component table: slots per character (u32), the slot map
/// (u16 per character and component) and the pools ({base, element size}).
const COMP_STRIDE: usize = 0x0abb_eecc;
const COMP_MAP: usize = 0x0abb_eed8;
const COMP_POOLS: usize = 0x0abb_eee8;
/// Component with the dead flag, and the flag's offset in it.
const COMP_DEATH: usize = 51;
const DEAD_FLAG: usize = 0xbf4;
/// Component with the handle of what last hurt the character, and where.
const COMP_SOURCE: usize = 26;
const SOURCE_HANDLE: usize = 0x470;
/// Entity record: type byte (3 = character) and handle.
const RECORD_TYPE: usize = 0x30;
const RECORD_HANDLE: usize = 0x9c;
const TYPE_CHARACTER: u8 = 3;
const HANDLE_INDEX: u32 = 0x0001_ffff;

fn read<const N: usize>(mem: &dyn Memory, at: usize) -> Option<[u8; N]> {
    let mut b = [0u8; N];
    mem.read(at, &mut b).then_some(b)
}

fn u16_at(mem: &dyn Memory, at: usize) -> Option<u16> {
    read(mem, at).map(u16::from_le_bytes)
}

fn u32_at(mem: &dyn Memory, at: usize) -> Option<u32> {
    read(mem, at).map(u32::from_le_bytes)
}

/// A pointer that can be one: aligned, in user space, not near zero.
fn ptr_at(mem: &dyn Memory, at: usize) -> Option<usize> {
    let p = u64::from_le_bytes(read(mem, at)?);
    (p >= 0x1_0000 && p >> 47 == 0 && p & 3 == 0).then_some(p as usize)
}

/// Whether the local player's character is dead; `None` when there is no
/// player or the memory doesn't look as expected.
pub fn dead(mem: &dyn Memory, image: usize) -> Option<bool> {
    let comp = component(mem, image, COMP_DEATH, DEAD_FLAG + 1)?;
    Some(read::<1>(mem, comp + DEAD_FLAG)?[0] != 0)
}

/// The handle of what last hurt the local player's character, as the game
/// keeps it (the character's own handle after a fall); 0 for nothing.
pub fn damage_source(mem: &dyn Memory, image: usize) -> Option<u32> {
    let comp = component(mem, image, COMP_SOURCE, SOURCE_HANDLE + 4)?;
    u32_at(mem, comp + SOURCE_HANDLE)
}

/// What the game keeps about the cause of death (in GTA V, the weapon hash
/// next to the source of death): the u32 at `at` in the same component as
/// [`damage_source`]; `None` for nothing (0) or when it can't be read.
///
/// Not yet found on build b99f876b: the getter of component 26 (0x4fdf400)
/// has 562 callers and none of the ped natives' wrappers reads near +0x470
/// in the 14 instructions after it, so they probably get there another way. The
/// offset is taken from `AMERICANM_DEATH_CAUSE_AT` (hex) until a game test
/// finds it with [`damage_dump`].
pub fn cause(mem: &dyn Memory, image: usize, at: usize) -> Option<u32> {
    let comp = component(mem, image, COMP_SOURCE, at + 4)?;
    u32_at(mem, comp + at).filter(|c| *c != 0 && *c != u32::MAX)
}

/// Where the cause of death is, from `AMERICANM_DEATH_CAUSE_AT` (hex, e.g.
/// `0x474`); `None` when unset.
pub fn cause_at() -> Option<usize> {
    static AT: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| parse_offset(&std::env::var("AMERICANM_DEATH_CAUSE_AT").ok()?))
}

/// A component offset as hex (`0x474` or `474`), below 64 KiB and aligned.
fn parse_offset(s: &str) -> Option<usize> {
    let s = s.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    usize::from_str_radix(s, 16)
        .ok()
        .filter(|v| *v < 0x1_0000 && v % 4 == 0)
}

/// The bytes around the source of death, for finding the cause in a game
/// test: from [`DUMP_FROM`] up to [`DUMP_TO`] or the end of the component.
pub const DUMP_FROM: usize = 0x400;
pub const DUMP_TO: usize = 0x500;

/// The words of component 26 from [`DUMP_FROM`], as `offset=value` pairs in
/// hex, skipping zeros (for the log at each death).
pub fn damage_dump(mem: &dyn Memory, image: usize) -> Option<String> {
    let (comp, size) = component_sized(mem, image, COMP_SOURCE, SOURCE_HANDLE + 4)?;
    let mut out = String::new();
    for at in (DUMP_FROM..DUMP_TO.min(size)).step_by(4) {
        let Some(v) = u32_at(mem, comp + at) else {
            break;
        };
        if v != 0 {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&format!("{at:x}={v:08x}"));
        }
    }
    Some(out)
}

/// The local player's character's own handle.
pub fn own_handle(mem: &dyn Memory, image: usize) -> Option<u32> {
    let record = ptr_at(mem, image + LOCAL_PLAYER)?;
    if read::<1>(mem, record + RECORD_TYPE)?[0] != TYPE_CHARACTER {
        return None;
    }
    u32_at(mem, record + RECORD_HANDLE)
}

/// Where component `which` of the local player's character is, if its
/// elements are at least `min` bytes.
fn component(mem: &dyn Memory, image: usize, which: usize, min: usize) -> Option<usize> {
    component_sized(mem, image, which, min).map(|(at, _)| at)
}

/// [`component`], with the size of its elements.
fn component_sized(
    mem: &dyn Memory,
    image: usize,
    which: usize,
    min: usize,
) -> Option<(usize, usize)> {
    let index = (own_handle(mem, image)? & HANDLE_INDEX) as usize;
    if index == HANDLE_INDEX as usize {
        return None;
    }
    let stride = u32_at(mem, image + COMP_STRIDE)? as usize;
    if !(which + 1..=512).contains(&stride) {
        return None;
    }
    let map = ptr_at(mem, image + COMP_MAP)?;
    let pools = ptr_at(mem, image + COMP_POOLS)?;
    let slot = u16_at(mem, map + (index * stride + which) * 2)?;
    if slot == 0xffff {
        return None;
    }
    let pool = ptr_at(mem, pools + which * 16)?;
    let size = u64::from_le_bytes(read(mem, pools + which * 16 + 8)?) as usize;
    if !(min..=0x4_0000).contains(&size) {
        return None;
    }
    Some((
        pool.checked_add(usize::from(slot).checked_mul(size)?)?,
        size,
    ))
}

/// How long the flag must stay set to count as a death: while the title
/// (re)loads the world it can read 1 for a moment (seen once, after a
/// language change reloaded the world), and a real death lasts seconds.
const DEAD_CONFIRM: std::time::Duration = std::time::Duration::from_secs(1);

/// The dead flag as read 20 times a second, made steady: dead once the
/// flag has stayed set for [`DEAD_CONFIRM`], alive as soon as it clears.
#[derive(Debug, Default)]
pub struct Debounce {
    dead: bool,
    set_since: Option<std::time::Instant>,
}

impl Debounce {
    /// A reading of the flag now; the new state when it changes.
    pub fn update(&mut self, flag: bool, now: std::time::Instant) -> Option<bool> {
        if !flag {
            self.set_since = None;
            if self.dead {
                self.dead = false;
                return Some(false);
            }
            return None;
        }
        let since = *self.set_since.get_or_insert(now);
        if !self.dead && now.saturating_duration_since(since) >= DEAD_CONFIRM {
            self.dead = true;
            return Some(true);
        }
        None
    }
}

/// A sign that the title brought the local player back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    /// It asked for its story program (after a death or a fall out of the
    /// world; not after every death).
    Story,
    /// The dead flag went back to 0.
    Revived,
}

/// The two signs of one respawn come within a few seconds of each other,
/// in either order, and either may be missing.
const SAME_RESPAWN: std::time::Duration = std::time::Duration::from_secs(10);

/// Counts the title's respawns of the local player from both signs, once
/// each.
#[derive(Debug, Default)]
pub struct Respawns {
    count: usize,
    last: Option<(Sign, std::time::Instant)>,
}

impl Respawns {
    pub const fn new() -> Self {
        Respawns {
            count: 0,
            last: None,
        }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// A sign now; true if it is a new respawn (not the other sign of the
    /// last one).
    pub fn seen(&mut self, sign: Sign, now: std::time::Instant) -> bool {
        if let Some((s, at)) = self.last
            && s != sign
            && now.saturating_duration_since(at) < SAME_RESPAWN
        {
            self.last = None;
            return false;
        }
        self.last = Some((sign, now));
        self.count += 1;
        true
    }
}

/// What killed the local player, from the handle of what last hurt it
/// ([`damage_source`]): itself, another player's character (`players`:
/// server id and handle), another player's car (`cars`: driver and
/// handle), or something else.
pub fn killer(
    source: Option<u32>,
    own: Option<u32>,
    players: &[(u32, u32)],
    cars: &[(Option<u32>, u32)],
) -> am_client_script::Killer {
    use am_client_script::Killer;
    let Some(source) = source.filter(|h| *h != 0 && *h & HANDLE_INDEX != HANDLE_INDEX) else {
        return Killer::Unknown;
    };
    if own == Some(source) {
        return Killer::Itself;
    }
    if let Some((id, _)) = players.iter().find(|(_, h)| *h == source) {
        return Killer::Player {
            id: *id,
            in_vehicle: false,
        };
    }
    if let Some((Some(id), _)) = cars.iter().find(|(_, h)| *h == source) {
        return Killer::Player {
            id: *id,
            in_vehicle: true,
        };
    }
    Killer::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    #[test]
    fn a_moment_of_the_flag_is_no_death() {
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        let mut d = Debounce::default();
        // A blip while the world reloads.
        assert_eq!(d.update(true, ms(0)), None);
        assert_eq!(d.update(true, ms(500)), None);
        assert_eq!(d.update(false, ms(550)), None);
        // A death: confirmed after a second, over as soon as it clears.
        assert_eq!(d.update(true, ms(1000)), None);
        assert_eq!(d.update(true, ms(1950)), None);
        assert_eq!(d.update(true, ms(2000)), Some(true));
        assert_eq!(d.update(true, ms(9000)), None);
        assert_eq!(d.update(false, ms(9050)), Some(false));
        assert_eq!(d.update(false, ms(9100)), None);
    }

    #[test]
    fn both_signs_of_one_respawn_count_once() {
        let t = Instant::now();
        let s = |secs: u64| t + Duration::from_secs(secs);
        let mut r = Respawns::new();
        // Death: the flag clears, the story request follows.
        assert!(r.seen(Sign::Revived, s(0)));
        assert!(!r.seen(Sign::Story, s(2)));
        // A death the title doesn't ask the story for.
        assert!(r.seen(Sign::Revived, s(100)));
        // A fall out of the world: no death, only the story request.
        assert!(r.seen(Sign::Story, s(200)));
        // The other order, then a late sign that is a new respawn.
        assert!(r.seen(Sign::Story, s(300)));
        assert!(!r.seen(Sign::Revived, s(301)));
        assert!(r.seen(Sign::Revived, s(400)));
        assert!(r.seen(Sign::Story, s(420)));
        assert_eq!(r.count(), 6);
    }

    /// Sparse memory: unwritten bytes are unreadable.
    #[derive(Default)]
    struct Fake(HashMap<usize, u8>);

    impl Fake {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<am_memscan::Region> {
            Vec::new()
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            for (i, b) in buf.iter_mut().enumerate() {
                match self.0.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    const IMAGE: usize = 0x7ff9_0000_0000;
    const RECORD: usize = 0x2_0000_1000;
    const MAP: usize = 0x3_0000_0000;
    const POOLS: usize = 0x3_1000_0000;
    const POOL: usize = 0x3_2000_0000;
    const SIZE: usize = 0x33c0;
    const STRIDE: usize = 0x4d;
    const INDEX: usize = 1;
    const SLOT: u16 = 2;

    /// The player as seen in the game: character 1, component 51 in pool
    /// slot 2; `flag` at the dead flag.
    fn world(flag: u8) -> Fake {
        let mut m = Fake::default();
        m.put(IMAGE + LOCAL_PLAYER, &(RECORD as u64).to_le_bytes());
        m.put(RECORD + RECORD_TYPE, &[TYPE_CHARACTER]);
        m.put(
            RECORD + RECORD_HANDLE,
            &(0x0046_0000u32 | INDEX as u32).to_le_bytes(),
        );
        m.put(IMAGE + COMP_STRIDE, &(STRIDE as u32).to_le_bytes());
        m.put(IMAGE + COMP_MAP, &(MAP as u64).to_le_bytes());
        m.put(IMAGE + COMP_POOLS, &(POOLS as u64).to_le_bytes());
        m.put(MAP + (INDEX * STRIDE + COMP_DEATH) * 2, &SLOT.to_le_bytes());
        m.put(POOLS + COMP_DEATH * 16, &(POOL as u64).to_le_bytes());
        m.put(POOLS + COMP_DEATH * 16 + 8, &(SIZE as u64).to_le_bytes());
        m.put(
            POOL + usize::from(SLOT) * SIZE + DEAD_FLAG,
            &[flag, flag, 0, 0],
        );
        m
    }

    #[test]
    fn the_killer_is_found_by_handle() {
        use am_client_script::Killer;
        // Handles as seen in a game: own character, two players, their cars.
        let (own, players, cars) = (
            Some(0x46_0001),
            [(2, 0x46_009a), (4, 0x86_00f9)],
            [(Some(4), 0xc4_017e), (None, 0x44_013c)],
        );
        let k = |source| killer(Some(source), own, &players, &cars);
        assert_eq!(k(0x46_0001), Killer::Itself);
        assert_eq!(
            k(0x86_00f9),
            Killer::Player {
                id: 4,
                in_vehicle: false
            }
        );
        assert_eq!(
            k(0xc4_017e),
            Killer::Player {
                id: 4,
                in_vehicle: true
            }
        );
        // A car nobody drives, an ambient character, nothing.
        assert_eq!(k(0x44_013c), Killer::Unknown);
        assert_eq!(k(0x46_0123), Killer::Unknown);
        assert_eq!(k(0), Killer::Unknown);
        assert_eq!(killer(None, own, &players, &cars), Killer::Unknown);
    }

    /// [`world`] with component 26 too: what last hurt the character at
    /// +0x470, and `word` at +0x474.
    fn hurt(source: u32, word: u32, size: usize) -> Fake {
        const POOL26: usize = 0x3_3000_0000;
        let mut m = world(1);
        m.put(
            MAP + (INDEX * STRIDE + COMP_SOURCE) * 2,
            &SLOT.to_le_bytes(),
        );
        m.put(POOLS + COMP_SOURCE * 16, &(POOL26 as u64).to_le_bytes());
        m.put(POOLS + COMP_SOURCE * 16 + 8, &(size as u64).to_le_bytes());
        let comp = POOL26 + usize::from(SLOT) * size;
        m.put(comp, &vec![0; size]);
        m.put(comp + SOURCE_HANDLE, &source.to_le_bytes());
        m.put(comp + SOURCE_HANDLE + 4, &word.to_le_bytes());
        m
    }

    #[test]
    fn reads_the_source_the_cause_and_the_words_around() {
        let m = hurt(0x46_0001, 0xa2c1_1f2b, 0x4c0);
        assert_eq!(damage_source(&m, IMAGE), Some(0x46_0001));
        assert_eq!(cause(&m, IMAGE, 0x474), Some(0xa2c1_1f2b));
        // Nothing there, or past the component.
        assert_eq!(cause(&m, IMAGE, 0x478), None);
        assert_eq!(cause(&m, IMAGE, 0x4c0), None);
        // The dump stops at the component's end and skips zeros.
        assert_eq!(
            damage_dump(&m, IMAGE).as_deref(),
            Some("470=00460001 474=a2c11f2b")
        );
        let m = hurt(0x46_0001, 0, 0x480);
        assert_eq!(cause(&m, IMAGE, 0x474), None);
        assert_eq!(damage_dump(&m, IMAGE).as_deref(), Some("470=00460001"));
    }

    #[test]
    fn the_cause_offset_is_hex() {
        assert_eq!(parse_offset("0x474"), Some(0x474));
        assert_eq!(parse_offset(" 46C "), Some(0x46c));
        assert_eq!(parse_offset("0x475"), None);
        assert_eq!(parse_offset("0x10000"), None);
        assert_eq!(parse_offset("x"), None);
    }

    #[test]
    fn reads_the_flag_of_the_players_character() {
        assert_eq!(dead(&world(0), IMAGE), Some(false));
        assert_eq!(dead(&world(1), IMAGE), Some(true));
    }

    #[test]
    fn no_player_or_odd_memory_is_unknown() {
        assert_eq!(dead(&Fake::default(), IMAGE), None);
        let mut m = world(1);
        m.put(IMAGE + LOCAL_PLAYER, &0u64.to_le_bytes());
        assert_eq!(dead(&m, IMAGE), None);
        // A vehicle record, not a character.
        let mut m = world(1);
        m.put(RECORD + RECORD_TYPE, &[2]);
        assert_eq!(dead(&m, IMAGE), None);
        // The character has no such component.
        let mut m = world(1);
        m.put(
            MAP + (INDEX * STRIDE + COMP_DEATH) * 2,
            &0xffffu16.to_le_bytes(),
        );
        assert_eq!(dead(&m, IMAGE), None);
        // A table too narrow to hold component 51.
        let mut m = world(1);
        m.put(IMAGE + COMP_STRIDE, &20u32.to_le_bytes());
        assert_eq!(dead(&m, IMAGE), None);
    }
}
