//! The game's full-screen effects (build b99f876b only): the red look at
//! death is stopped unless a resource wants the game's death look (#96), and
//! with `AMERICANM_POSTFX_LOG=1` the running effects are logged.
//!
//! Found statically on build b99f876b:
//! - The running effects are a linked list: the first at 0xab76268, the next
//!   at +0x108, the end is the address 0xab76270 itself. The game's own "find
//!   an effect by name" (0x28e0010) walks it and compares the u32 name hash
//!   that the effect's first pointer leads to (two more pointers deep).
//! - In an effect: a time at +0x1c that is set once it is told to stop, the
//!   strength at +0x20, and the group that plays it at +0xec (each part of
//!   the game uses a number of its own). The value at +0x18 changes every
//!   frame, so it is not used.
//! - Code plays and stops an effect by hash and group (0xb2cb00, 0xb2c820
//!   with the hash in ecx and the group in edx). The calls are queued and
//!   done at the next update (0x5dd130).
//!
//! Seen in the game (logging run of #96), from the first frame of a death to
//! the revive, and never while alive:
//! - 0x27728287 `Player_HealthLow` and 0x27b86be7 `Player_HealthLowCritical`
//!   in group 0, fading in to full strength. The game lets these two play
//!   only while the player is dead (0x246d300: their kind, 5, needs the dead
//!   flags of character component 51);
//! - 0xfaaf0283 and then 0x36087935 in group 0xc, from a pair of start and
//!   loop effects that 0x4242530 picks (other pairs: a table at 0x65c2d3c).
//!
//! With the screen fully red only those ran, and the revive ended them all.
//! While the player is dead they are stopped every frame with the game's own
//! stop, because the game asks for them again while the player stays dead.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use am_memscan::Memory;

/// The first running effect, and the address that ends the list.
const FIRST: usize = 0x0ab7_6268;
const END: usize = 0x0ab7_6270;
/// The game's "stop an effect" (hash, group).
const STOP_EFFECT: usize = 0x00b2_c820;
/// In an effect.
const STOP: usize = 0x1c;
const STRENGTH: usize = 0x20;
const GROUP: usize = 0xec;
const NEXT: usize = 0x108;
/// More than this many effects is no list (it changed under us).
const MOST: usize = 64;
/// While the player is dead, the whole list is logged this often, changed
/// or not, so each screenshot has a line near it.
const REPEAT: Duration = Duration::from_secs(2);

/// The death look's low-health effects (group 0).
const HEALTH_LOW: [u32; 2] = [0x2772_8287, 0x27b8_6be7];
/// The group of the death look's start and loop effects.
const DEATH_GROUP: u32 = 0xc;

/// One running effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Effect {
    hash: u32,
    group: u32,
    stopping: bool,
    strength: f32,
}

impl Effect {
    /// The same effect in two looks: its name and group (where it sits and
    /// its times can change).
    fn same(&self, other: &Effect) -> bool {
        self.hash == other.hash && self.group == other.group
    }

    /// Part of the game's look at death.
    pub fn death_look(&self) -> bool {
        self.group == DEATH_GROUP || (self.group == 0 && HEALTH_LOW.contains(&self.hash))
    }
}

impl std::fmt::Display for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:#010x} group {:#x} strength {:.2}",
            self.hash, self.group, self.strength
        )?;
        if self.stopping {
            write!(f, " stopping")?;
        }
        Ok(())
    }
}

fn u32_at(mem: &dyn Memory, at: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    mem.read(at, &mut b).then(|| u32::from_le_bytes(b))
}

/// A pointer that can be one: in user space, not near zero.
fn ptr_at(mem: &dyn Memory, at: usize) -> Option<usize> {
    let mut b = [0u8; 8];
    let p = mem.read(at, &mut b).then(|| u64::from_le_bytes(b))?;
    (p >= 0x1_0000 && p >> 47 == 0).then_some(p as usize)
}

/// The effects that run now; `None` when the memory doesn't look as
/// expected (so "no effects" in the log is a real answer).
pub fn running(mem: &dyn Memory, image: usize) -> Option<Vec<Effect>> {
    let end = image + END;
    let mut at = ptr_at(mem, image + FIRST)?;
    let mut list = Vec::new();
    while at != end {
        if list.len() == MOST {
            return None;
        }
        let definition = ptr_at(mem, ptr_at(mem, at)?)?;
        list.push(Effect {
            hash: u32_at(mem, definition)?,
            group: u32_at(mem, at + GROUP)?,
            stopping: u32_at(mem, at + STOP)? != 0,
            strength: f32::from_bits(u32_at(mem, at + STRENGTH)?),
        });
        at = ptr_at(mem, at + NEXT)?;
    }
    Some(list)
}

/// The effects to stop this frame: the death look's, while the player is
/// dead and no resource wants the game's death look, each once.
pub fn to_stop(list: &[Effect], dead: bool, wanted: bool) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    if dead && !wanted {
        for e in list.iter().filter(|e| e.death_look()) {
            if !out.contains(&(e.hash, e.group)) {
                out.push((e.hash, e.group));
            }
        }
    }
    out
}

/// What changed between two looks: effects that began, were told to stop,
/// or are gone.
fn changes(before: &[Effect], now: &[Effect]) -> Vec<String> {
    let mut out = Vec::new();
    for b in before {
        if !now.iter().any(|n| n.same(b)) {
            out.push(format!("gone: {b}"));
        }
    }
    for n in now {
        match before.iter().find(|b| b.same(n)) {
            None => out.push(format!("began: {n}")),
            Some(b) if b.stopping != n.stopping => out.push(format!("stop changed: {n}")),
            Some(_) => {}
        }
    }
    out
}

/// What the last look saw.
struct Last {
    list: Option<Vec<Effect>>,
    dead: bool,
    repeated: Option<Instant>,
}

static LAST: Mutex<Last> = Mutex::new(Last {
    list: None,
    dead: false,
    repeated: None,
});
/// Whether the local player is dead, as the player thread last saw it.
static DEAD: AtomicBool = AtomicBool::new(false);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The player thread's view: the local player is (no longer) dead.
pub fn player_dead(dead: bool) {
    DEAD.store(dead, Ordering::Relaxed);
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

impl Last {
    /// The lines for this look.
    fn look(&mut self, list: Option<Vec<Effect>>, dead: bool, now: Instant) -> Vec<String> {
        let state = if dead { "dead" } else { "alive" };
        let all = |list: &Option<Vec<Effect>>| match list {
            None => "the list can't be read".to_owned(),
            Some(l) if l.is_empty() => "none".to_owned(),
            Some(l) => l
                .iter()
                .map(Effect::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        };
        let mut out = Vec::new();
        match (&self.list, &list) {
            (Some(before), Some(after)) => out.extend(
                changes(before, after)
                    .into_iter()
                    .map(|c| format!("({state}) {c}")),
            ),
            (None, None) => {}
            _ => out.push(format!("({state}) running: {}", all(&list))),
        }
        let due = self
            .repeated
            .is_none_or(|t| now.saturating_duration_since(t) >= REPEAT);
        if dead != self.dead || (dead && due) {
            out.push(format!("({state}) running now: {}", all(&list)));
            self.repeated = Some(now);
        }
        self.dead = dead;
        self.list = list;
        out
    }
}

/// Times the death look was stopped since the last death, for the log.
static STOPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn note(lines: impl IntoIterator<Item = String>) {
    if let Ok(mut n) = NOTES.lock() {
        n.extend(lines);
    }
}

/// Stops the death look while it isn't wanted, and logs the effects with
/// `AMERICANM_POSTFX_LOG`.
///
/// # Safety
/// The title's main thread (the list is the main thread's), image `image`
/// of build b99f876b.
#[cfg(windows)]
pub unsafe fn tick(image: usize) {
    static LOG: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("AMERICANM_POSTFX_LOG").is_some());
    let list = running(&am_memscan::SelfProcess, image);
    let dead = DEAD.load(Ordering::Relaxed);
    let stop = to_stop(
        list.as_deref().unwrap_or_default(),
        dead,
        crate::pmhook::death_screen_wanted(),
    );
    for (hash, group) in &stop {
        // SAFETY: the caller's promise; the game's own stop, with a hash and
        // group it is running now.
        unsafe {
            std::mem::transmute::<usize, extern "C" fn(u32, u32)>(image + STOP_EFFECT)(
                *hash, *group,
            );
        }
    }
    let first = !stop.is_empty() && STOPPED.fetch_add(1, Ordering::Relaxed) == 0;
    if !dead {
        STOPPED.store(0, Ordering::Relaxed);
    }
    if first {
        note([format!(
            "stopping the game's death look: {}",
            stop.iter()
                .map(|(h, g)| format!("{h:#010x} group {g:#x}"))
                .collect::<Vec<_>>()
                .join(", ")
        )]);
    }
    if *LOG && let Ok(mut last) = LAST.lock() {
        note(last.look(list, dead, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Sparse memory: unwritten bytes are unreadable.
    #[derive(Default)]
    struct Fake(HashMap<usize, u8>);

    impl Fake {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn ptr(&mut self, at: usize, to: usize) {
            self.put(at, &(to as u64).to_le_bytes());
        }
        /// An effect at `at`, before `next`.
        fn effect(&mut self, at: usize, hash: u32, group: u32, next: usize) {
            self.ptr(at, at + 0x1000);
            self.ptr(at + 0x1000, at + 0x2000);
            self.put(at + 0x2000, &hash.to_le_bytes());
            self.put(at + STOP, &0u32.to_le_bytes());
            self.put(at + STRENGTH, &1.0f32.to_le_bytes());
            self.put(at + GROUP, &group.to_le_bytes());
            self.ptr(at + NEXT, next);
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<am_memscan::Region> {
            Vec::new()
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.iter_mut()
                .enumerate()
                .all(|(i, b)| self.0.get(&(addr + i)).map(|v| *b = *v).is_some())
        }
    }

    const IMAGE: usize = 0x7ff6_0000_0000;
    const A: usize = 0x2_0000_0000;
    const B: usize = 0x2_1000_0000;

    fn effect(hash: u32, group: u32) -> Effect {
        Effect {
            hash,
            group,
            stopping: false,
            strength: 1.0,
        }
    }

    #[test]
    fn the_list_is_walked_to_its_end() {
        let mut m = Fake::default();
        assert_eq!(running(&m, IMAGE), None, "unreadable is not empty");
        m.ptr(IMAGE + FIRST, IMAGE + END);
        assert_eq!(running(&m, IMAGE), Some(vec![]));
        m.ptr(IMAGE + FIRST, A);
        m.effect(A, 0x1111, 0x16, B);
        m.effect(B, 0x2222, 3, IMAGE + END);
        let l = running(&m, IMAGE).unwrap();
        assert_eq!(
            l.iter().map(|e| (e.hash, e.group)).collect::<Vec<_>>(),
            [(0x1111, 0x16), (0x2222, 3)]
        );
        // A broken link, and a ring that never ends.
        m.ptr(B + NEXT, 0);
        assert_eq!(running(&m, IMAGE), None);
        m.ptr(B + NEXT, A);
        assert_eq!(running(&m, IMAGE), None);
    }

    #[test]
    fn the_death_look_is_stopped_while_dead_and_not_wanted() {
        // As seen at a death in the game, with an effect of something else.
        let list = [
            effect(0x2772_8287, 0),
            effect(0x27b8_6be7, 0),
            effect(0xfaaf_0283, 0xc),
            effect(0x3608_7935, 0xc),
            effect(0x2772_8287, 0),
            effect(0x1111, 0),
            effect(0x2772_8287, 3),
        ];
        assert_eq!(
            to_stop(&list, true, false),
            [
                (0x2772_8287, 0),
                (0x27b8_6be7, 0),
                (0xfaaf_0283, 0xc),
                (0x3608_7935, 0xc)
            ]
        );
        // Alive, or a resource wants the game's death look: nothing.
        assert!(to_stop(&list, false, false).is_empty());
        assert!(to_stop(&list, true, true).is_empty());
        assert!(to_stop(&[], true, false).is_empty());
    }

    #[test]
    fn effects_are_the_same_by_name_and_group() {
        let (a, b) = (effect(0x1111, 0x16), effect(0x2222, 0x16));
        assert!(changes(&[a], &[a]).is_empty());
        // The strength rises every frame: no line.
        let mut stronger = a;
        stronger.strength = 0.5;
        assert!(changes(&[a], &[stronger]).is_empty());
        assert!(changes(&[a], &[a, b])[0].starts_with("began: 0x00002222 group 0x16"));
        let mut stopping = a;
        stopping.stopping = true;
        assert!(changes(&[a], &[stopping])[0].ends_with("stopping"));
        assert!(changes(&[a, b], &[b])[0].starts_with("gone: 0x00001111"));
        // Another group is another effect.
        assert_eq!(changes(&[a], &[effect(0x1111, 3)]).len(), 2);
    }

    #[test]
    fn the_whole_list_is_repeated_while_dead() {
        let t = Instant::now();
        let s = |n| t + Duration::from_secs(n);
        let mut l = Last {
            list: None,
            dead: false,
            repeated: None,
        };
        let a = effect(0x1111, 0);
        assert_eq!(l.look(Some(vec![]), false, s(0)), ["(alive) running: none"]);
        assert!(l.look(Some(vec![]), false, s(60)).is_empty());
        // Dead: the list at once, then every two seconds, changed or not.
        let first = l.look(Some(vec![a]), true, s(61));
        assert!(first[0].starts_with("(dead) began: 0x00001111"));
        assert!(first[1].starts_with("(dead) running now: 0x00001111"));
        assert!(l.look(Some(vec![a]), true, s(62)).is_empty());
        assert_eq!(l.look(Some(vec![a]), true, s(63)).len(), 1);
        // Back: what still runs, once.
        let back = l.look(Some(vec![]), false, s(64));
        assert!(back[0].starts_with("(alive) gone: 0x00001111"));
        assert_eq!(back[1], "(alive) running now: none");
        assert!(l.look(Some(vec![]), false, s(90)).is_empty());
        // Unreadable is said once, not every frame.
        assert_eq!(l.look(None, false, s(91)).len(), 1);
        assert!(l.look(None, false, s(92)).is_empty());
    }
}
