//! The game's HUD parts: the health and stamina bars kept on screen, and
//! scripts' `DisplayHud` and `DisplayRadar` (build b99f876b only).
//!
//! The in-world HUD is a list of parts in a manager whose pointer is the
//! global [`MANAGER`]. Found on build b99f876b by reading the code around
//! that global: a small "is the HUD in state X" helper at 0x512af40 reads
//! it, the HUD's owner stores it at 0x1b15b94 and clears it at 0x22b4c68,
//! and the manager's reset at 0x27f69b0 zeroes 0x3e8 bytes from +0x20,
//! so it holds [`PARTS`] part pointers there, one per part id.
//!
//! Each part has a default state (u32 at +0x8: [`SHOWN`] or [`HIDDEN`]) and
//! a count of reveal rules (u16 at +0x18). The health, stamina, ability and
//! money parts default to hidden, with rules that show them for about 10 s
//! after D-pad down and while the weapon wheel is open. A part set to
//! (shown, no rules) stays on; (hidden, no rules) stays off. The minimap is
//! part [`RADAR`]; [`crate::minimap`] already keeps it on through the
//! game's setting. The two fields, their values and the part ids are not
//! read from the code here; they are still to be checked in the game.
//!
//! Every quarter second, on the main thread, each part we want changed gets
//! those two fields written, and a part we no longer want changed gets its
//! own values back.
//!
//! - `AMERICANM_HUD_KEEP=ids` (comma separated) names the parts kept on in
//!   place of [`KEEP_ON`]; `none` keeps none (the game's own fading).
//! - `AMERICANM_HUD_DUMP=1` logs every part's two fields once.
//! - `AMERICANM_HUD_CYCLE=ids` is a test aid: it shows the named parts one
//!   at a time, [`CYCLE_EACH`] each from [`CYCLE_AFTER`] on, and logs
//!   which, to tell what each draws.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use am_memscan::Memory;

/// The HUD part manager's global.
const MANAGER: usize = 0x78a_eed0;
/// Where the part pointers start in the manager.
const PART_ARRAY: usize = 0x20;
/// How many part pointers the manager holds (0x3e8 bytes).
pub const PARTS: usize = 125;
const DEFAULT_STATE: usize = 0x8;
const RULE_COUNT: usize = 0x18;
const SHOWN: u32 = 4;
const HIDDEN: u32 = 8;
/// The minimap's part.
pub const RADAR: usize = 34;
/// The parts the weapon wheel reveals: health, stamina, ability and money
/// are among them, but which id draws which is not checked in the game
/// yet. Kept on unless `AMERICANM_HUD_KEEP` says otherwise.
pub const KEEP_ON: &[usize] = &[1, 2, 5, 7, 59, 60, 62, 63];
const EVERY: Duration = Duration::from_millis(250);
/// How long `AMERICANM_HUD_CYCLE` shows each part.
pub const CYCLE_EACH: Duration = Duration::from_secs(8);
/// How long after the world is settled `AMERICANM_HUD_CYCLE` starts, so
/// the usual parts can be seen first.
pub const CYCLE_AFTER: Duration = Duration::from_secs(60);

/// What we want for one part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// The game's own values.
    Game,
    /// Always on.
    Shown,
    /// Always off.
    Hidden,
}

impl Want {
    fn fields(self) -> Option<(u32, u16)> {
        match self {
            Want::Game => None,
            Want::Shown => Some((SHOWN, 0)),
            Want::Hidden => Some((HIDDEN, 0)),
        }
    }
}

/// A set of part ids.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Parts(u128);

impl Parts {
    pub fn of(ids: &[usize]) -> Self {
        Parts(
            ids.iter()
                .filter(|&&i| i < PARTS)
                .fold(0, |m, &i| m | (1u128 << i)),
        )
    }
    pub fn has(self, id: usize) -> bool {
        id < PARTS && self.0 & (1u128 << id) != 0
    }
}

/// Reads `none`, an empty value or ids such as `1,2 59`; `None` for junk
/// or an id past the last part.
pub fn parse_ids(text: &str) -> Option<Vec<usize>> {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    t.split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<usize>().ok().filter(|&i| i < PARTS))
        .collect()
}

/// What a part should be, given the parts kept on, whether some resource
/// turned the HUD or the radar off, and the part a cycle test shows now.
pub fn want(id: usize, keep: Parts, hud_off: bool, radar_off: bool, cycle: Option<usize>) -> Want {
    if let Some(c) = cycle {
        return if id == c { Want::Shown } else { Want::Game };
    }
    if id == RADAR {
        // As in FiveM, `DisplayHud(false)` leaves the radar alone.
        return if radar_off { Want::Hidden } else { Want::Game };
    }
    if hud_off {
        Want::Hidden
    } else if keep.has(id) {
        Want::Shown
    } else {
        Want::Game
    }
}

/// The values to write over a part's `now`, keeping its own in `original`
/// while we change it.
pub fn step(now: (u32, u16), original: &mut Option<(u32, u16)>, want: Want) -> Option<(u32, u16)> {
    let target = match want.fields() {
        Some(f) => {
            original.get_or_insert(now);
            f
        }
        None => original.take()?,
    };
    (target != now).then_some(target)
}

/// Resources that turned a HUD switch off; the switch is on while none has.
#[derive(Debug, Default)]
pub struct Offs(Vec<String>);

impl Offs {
    pub fn set(&mut self, resource: &str, on: bool) {
        self.0.retain(|r| r != resource);
        if !on {
            self.0.push(resource.to_owned());
        }
    }
    pub fn off(&self) -> bool {
        !self.0.is_empty()
    }
}

static HUD_OFF: Mutex<Offs> = Mutex::new(Offs(Vec::new()));
static RADAR_OFF: Mutex<Offs> = Mutex::new(Offs(Vec::new()));

/// `DisplayHud(on)` from `resource`.
pub fn display_hud(resource: &str, on: bool) {
    HUD_OFF
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set(resource, on);
}

/// `DisplayRadar(on)` from `resource`.
pub fn display_radar(resource: &str, on: bool) {
    RADAR_OFF
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set(resource, on);
}

/// A stopped resource's switches go back on.
pub fn resource_stopped(resource: &str) {
    display_hud(resource, true);
    display_radar(resource, true);
}

fn hud_off() -> bool {
    HUD_OFF.lock().map(|o| o.off()).unwrap_or(false)
}

fn radar_off() -> bool {
    RADAR_OFF.lock().map(|o| o.off()).unwrap_or(false)
}

struct State {
    keep: Parts,
    cycle: Vec<usize>,
    dump: bool,
    started: Option<Instant>,
    last: Option<Instant>,
    original: [Option<(u32, u16)>; PARTS],
    shown_in_cycle: Option<usize>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static READY: AtomicBool = AtomicBool::new(false);

fn note(s: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(s);
    }
}

pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// Reads the environment once, at install.
pub fn init() {
    let keep = match std::env::var("AMERICANM_HUD_KEEP") {
        Ok(v) => parse_ids(&v).unwrap_or_else(|| {
            note(format!(
                "AMERICANM_HUD_KEEP={v:?} not understood; using the default"
            ));
            KEEP_ON.to_vec()
        }),
        Err(_) => KEEP_ON.to_vec(),
    };
    let cycle = std::env::var("AMERICANM_HUD_CYCLE")
        .ok()
        .and_then(|v| parse_ids(&v))
        .unwrap_or_default();
    let dump = std::env::var_os("AMERICANM_HUD_DUMP").is_some_and(|v| v != "0");
    if let Ok(mut s) = STATE.lock() {
        *s = Some(State {
            keep: Parts::of(&keep),
            cycle,
            dump,
            started: None,
            last: None,
            original: [None; PARTS],
            shown_in_cycle: None,
        });
    }
    READY.store(true, Ordering::Relaxed);
}

/// Which part a cycle test shows `elapsed` after it started (`None` once
/// every part had its turn).
pub fn cycle_part(cycle: &[usize], elapsed: Duration) -> Option<usize> {
    let i = (elapsed.as_millis() / CYCLE_EACH.as_millis()) as usize;
    cycle.get(i).copied()
}

fn read<T, const N: usize>(at: usize, from: fn([u8; N]) -> T) -> Option<T> {
    let mut b = [0u8; N];
    am_memscan::SelfProcess.read(at, &mut b).then(|| from(b))
}

fn read_ptr(at: usize) -> Option<usize> {
    read(at, u64::from_le_bytes)
        .filter(|&p| p >= 0x1_0000 && p >> 47 == 0 && p & 7 == 0)
        .map(|p| p as usize)
}

/// Runs on the main thread from the boot tick once the world is settled.
///
/// # Safety
/// `image` is build b99f876b's image; main thread.
pub unsafe fn tick(image: usize) {
    if !READY.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut guard) = STATE.lock() else { return };
    let Some(s) = guard.as_mut() else { return };
    let now = Instant::now();
    if s.last.is_some_and(|t| now.duration_since(t) < EVERY) {
        return;
    }
    s.last = Some(now);
    let Some(mgr) = read_ptr(image + MANAGER) else {
        return;
    };
    let started = *s.started.get_or_insert(now);
    let cycle = now
        .duration_since(started)
        .checked_sub(CYCLE_AFTER)
        .and_then(|t| cycle_part(&s.cycle, t));
    if cycle != s.shown_in_cycle {
        match cycle {
            Some(id) => note(format!("cycle: showing part {id} alone")),
            None => note("cycle: done, back to the usual parts".into()),
        }
        s.shown_in_cycle = cycle;
    }
    let (hud_off, radar_off) = (hud_off(), radar_off());
    let mut dump = Vec::new();
    for id in 0..PARTS {
        let Some(part) = read_ptr(mgr + PART_ARRAY + id * 8) else {
            continue;
        };
        let (Some(def), Some(rules)) = (
            read(part + DEFAULT_STATE, u32::from_le_bytes),
            read(part + RULE_COUNT, u16::from_le_bytes),
        ) else {
            continue;
        };
        if s.dump {
            dump.push(format!("{id}:{def}/{rules}"));
        }
        let w = want(id, s.keep, hud_off, radar_off, cycle);
        if let Some((d, r)) = step((def, rules), &mut s.original[id], w) {
            // SAFETY: the caller's promise; two fields of a live part, both
            // just read, on the thread that draws the HUD.
            unsafe {
                ((part + DEFAULT_STATE) as *mut u32).write_volatile(d);
                ((part + RULE_COUNT) as *mut u16).write_volatile(r);
            }
        }
    }
    if s.dump && !dump.is_empty() {
        note(format!(
            "parts (id:default/rules, before our changes): {}",
            dump.join(" ")
        ));
        s.dump = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_read_and_junk_refused() {
        assert_eq!(parse_ids("1,2 59"), Some(vec![1, 2, 59]));
        assert_eq!(parse_ids("none"), Some(vec![]));
        assert_eq!(parse_ids(""), Some(vec![]));
        assert_eq!(parse_ids("124"), Some(vec![124]));
        assert_eq!(parse_ids("125"), None);
        assert_eq!(parse_ids("x"), None);
    }

    #[test]
    fn part_sets_hold_their_ids() {
        let p = Parts::of(KEEP_ON);
        assert!(p.has(1) && p.has(63));
        assert!(!p.has(0) && !p.has(RADAR) && !p.has(500));
        assert_eq!(Parts::of(&[200]), Parts::default());
    }

    #[test]
    fn what_each_part_gets() {
        let keep = Parts::of(&[1]);
        assert_eq!(want(1, keep, false, false, None), Want::Shown);
        assert_eq!(want(3, keep, false, false, None), Want::Game);
        assert_eq!(want(RADAR, keep, false, false, None), Want::Game);
        // DisplayHud(false): everything off but the radar.
        assert_eq!(want(1, keep, true, false, None), Want::Hidden);
        assert_eq!(want(3, keep, true, false, None), Want::Hidden);
        assert_eq!(want(RADAR, keep, true, false, None), Want::Game);
        // DisplayRadar(false): only the radar off.
        assert_eq!(want(RADAR, keep, false, true, None), Want::Hidden);
        assert_eq!(want(1, keep, false, true, None), Want::Shown);
        // A cycle test shows one part and leaves the rest to the game.
        assert_eq!(want(5, keep, true, true, Some(5)), Want::Shown);
        assert_eq!(want(1, keep, false, false, Some(5)), Want::Game);
    }

    #[test]
    fn parts_get_their_own_values_back() {
        let mut orig = None;
        let game = (HIDDEN, 3);
        assert_eq!(step(game, &mut orig, Want::Shown), Some((SHOWN, 0)));
        assert_eq!(orig, Some(game));
        // Already written: nothing to do, the original is kept.
        assert_eq!(step((SHOWN, 0), &mut orig, Want::Shown), None);
        assert_eq!(step((SHOWN, 0), &mut orig, Want::Hidden), Some((HIDDEN, 0)));
        assert_eq!(orig, Some(game));
        assert_eq!(step((HIDDEN, 0), &mut orig, Want::Game), Some(game));
        assert_eq!(orig, None);
        // Never changed: left alone.
        assert_eq!(step(game, &mut orig, Want::Game), None);
    }

    #[test]
    fn switches_are_on_until_a_resource_turns_them_off() {
        let mut o = Offs::default();
        assert!(!o.off());
        o.set("a", false);
        o.set("b", false);
        o.set("a", false);
        assert!(o.off());
        o.set("a", true);
        assert!(o.off());
        o.set("b", true);
        assert!(!o.off());
    }

    #[test]
    fn a_cycle_shows_each_part_in_turn() {
        let c = [5, 7];
        assert_eq!(cycle_part(&c, Duration::ZERO), Some(5));
        assert_eq!(cycle_part(&c, CYCLE_EACH), Some(7));
        assert_eq!(cycle_part(&c, CYCLE_EACH * 2), None);
        assert_eq!(cycle_part(&[], Duration::ZERO), None);
    }
}
