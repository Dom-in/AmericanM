//! The game's own effect at the local player's death, stopped unless a
//! resource wants the game's death look (#96; build b99f876b only).
//!
//! Found statically on build b99f876b, from the dead flag ([`crate::death`]):
//! - The game keeps eleven effect controllers, objects of 0x68 bytes made
//!   once at start, in the pointers at 0xaac19d0..0xaac1a28. Each frame it
//!   runs a small state machine on each (0x5211e10, from 0x35b500): state
//!   at +0x4c, "started" at +0x64; vtable +0x20 starts the effect, +0x28
//!   ends it, +0x30 updates it.
//! - The controller at 0xaac19f8 (vtable 0x61ddf50) is the death one: its
//!   update (0x1f702f0) looks the player's character up (component 51,
//!   0x4da6540), passes the time dead (+0xbf8) into the effect each frame,
//!   and ends the effect only once the dead flags (+0xbf4, +0xbf5) are both
//!   clear. So while the player stays dead the effect stays, whatever else
//!   runs (as seen in #96: no step of the respawn removed it).
//! - What it holds: +0x10 an effect instance (parameters set by hash,
//!   released by 0x14ea9b0), +0x18 a handle, +0x20 a second instance.
//! - Vtable +0x10 (0x2403e90, to 0x2404600) resets a controller: releases
//!   +0x10 and +0x20 and stops what +0x18 names. The game's own "stop all"
//!   (0x242f6b0, in its session reset 0x242ef70) is that call on all eleven.
//!   No script function reaches it.
//!
//! Not known yet: whether this controller is the red filter itself or its
//! sound (the start, 0x2403ea0, also goes through the audio engine at
//! 0xab43450). With `AMERICANM_DEATH_FX_LOG=1` the controllers' states are
//! logged when they change; `AMERICANM_DEATH_FX=off|death|all` picks what is
//! stopped (nothing, the death controller, or all of them).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use am_memscan::Memory;

/// The pointers to the effect controllers.
const CONTROLLERS: usize = 0x0aac_19d0;
const COUNT: usize = 11;
/// The death controller's pointer and its vtable.
const DEATH: usize = 0x0aac_19f8;
const DEATH_VT: usize = 0x061d_df50;
/// The base "reset a controller" (vtable +0x10).
const RESET: usize = 0x0240_3e90;
/// The game's "reset every controller".
const STOP_ALL: usize = 0x0242_f6b0;
/// In a controller: the two effect instances, the state, "started".
const INSTANCE: usize = 0x10;
const SECOND: usize = 0x20;
const STATE: usize = 0x4c;
const STARTED: usize = 0x64;

fn u64_at(mem: &dyn Memory, at: usize) -> Option<u64> {
    let mut b = [0u8; 8];
    mem.read(at, &mut b).then(|| u64::from_le_bytes(b))
}

fn u32_at(mem: &dyn Memory, at: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    mem.read(at, &mut b).then(|| u32::from_le_bytes(b))
}

/// The death controller, if it is there and is what it should be.
pub fn controller(mem: &dyn Memory, image: usize) -> Option<usize> {
    let c = u64_at(mem, image + DEATH)? as usize;
    (c != 0 && u64_at(mem, c)? as usize == image + DEATH_VT).then_some(c)
}

/// Whether the death controller holds an effect now.
pub fn running(mem: &dyn Memory, controller: usize) -> bool {
    [INSTANCE, SECOND]
        .iter()
        .any(|o| u64_at(mem, controller + o).is_some_and(|p| p != 0))
}

/// One controller as the log shows it: its vtable (RVA), whether each
/// instance is held, the state and "started".
fn describe(mem: &dyn Memory, image: usize, c: usize) -> String {
    let vt = u64_at(mem, c).map_or(0, |v| (v as usize).wrapping_sub(image));
    let held = |o| u64_at(mem, c + o).is_some_and(|p| p != 0);
    let mut started = [0u8];
    mem.read(c + STARTED, &mut started);
    format!(
        "vt {vt:#x} instance {} second {} state {} started {}",
        held(INSTANCE),
        held(SECOND),
        u32_at(mem, c + STATE).unwrap_or(u32::MAX),
        started[0]
    )
}

/// What is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Death,
    All,
}

/// `AMERICANM_DEATH_FX`: off, death (the default) or all.
pub fn mode(var: Option<&str>) -> Mode {
    match var.map(str::trim) {
        Some("off") => Mode::Off,
        Some("all") => Mode::All,
        _ => Mode::Death,
    }
}

/// Whether the local player is dead, as the player thread last saw it.
static DEAD: AtomicBool = AtomicBool::new(false);
static PLAN: Mutex<crate::death::FxPlan> = Mutex::new(crate::death::FxPlan::new());
/// The controllers as last logged.
static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(text: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(text);
    }
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// The player thread's view: the local player is (no longer) dead.
pub fn player_dead(dead: bool) {
    DEAD.store(dead, Ordering::Relaxed);
}

/// Stops the death effect when it should go (see [`crate::death::FxPlan`]).
///
/// # Safety
/// The title's main thread, image `image` of build b99f876b.
#[cfg(windows)]
pub unsafe fn tick(image: usize) {
    let mem = &am_memscan::SelfProcess;
    if std::env::var_os("AMERICANM_DEATH_FX_LOG").is_some()
        && let Ok(mut seen) = SEEN.lock()
    {
        let now: Vec<String> = (0..COUNT)
            .map(|i| match u64_at(mem, image + CONTROLLERS + i * 8) {
                Some(c) if c != 0 => describe(mem, image, c as usize),
                _ => "none".into(),
            })
            .collect();
        for (i, d) in now.iter().enumerate() {
            if seen.get(i) != Some(d) {
                note(format!("controller {i} ({:#x}): {d}", CONTROLLERS + i * 8));
            }
        }
        *seen = now;
    }
    let mode = mode(std::env::var("AMERICANM_DEATH_FX").ok().as_deref());
    let Some(c) = controller(mem, image) else {
        return;
    };
    let dead = DEAD.load(Ordering::Relaxed);
    let stop = PLAN
        .lock()
        .is_ok_and(|mut p| p.step(dead, crate::pmhook::death_screen_wanted(), running(mem, c)));
    if !stop || mode == Mode::Off {
        return;
    }
    note(format!(
        "stopping the death effect ({mode:?}, player {})",
        if dead { "dead" } else { "back" }
    ));
    // SAFETY: the caller's promise; `c` is the death controller (its vtable
    // checked), and both are what the game itself calls in its own frame.
    unsafe {
        if mode == Mode::All {
            std::mem::transmute::<usize, extern "C" fn()>(image + STOP_ALL)();
        } else {
            std::mem::transmute::<usize, extern "C" fn(usize)>(image + RESET)(c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake(HashMap<usize, u8>);

    impl Fake {
        fn put(&mut self, at: usize, v: u64) {
            for (i, b) in v.to_le_bytes().iter().enumerate() {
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

    const IMAGE: usize = 0x7ff6_0000_0000;
    const C: usize = 0x2_0000_0000;

    fn world(instance: u64, second: u64) -> Fake {
        let mut m = Fake::default();
        m.put(IMAGE + DEATH, C as u64);
        m.put(C, (IMAGE + DEATH_VT) as u64);
        m.put(C + INSTANCE, instance);
        m.put(C + SECOND, second);
        m
    }

    #[test]
    fn the_death_controller_is_found_by_its_vtable() {
        assert_eq!(controller(&world(0, 0), IMAGE), Some(C));
        assert_eq!(controller(&Fake::default(), IMAGE), None);
        let mut m = world(0, 0);
        m.put(IMAGE + DEATH, 0);
        assert_eq!(controller(&m, IMAGE), None);
        // Another controller's vtable.
        let mut m = world(0, 0);
        m.put(C, (IMAGE + DEATH_VT + 0x50) as u64);
        assert_eq!(controller(&m, IMAGE), None);
    }

    #[test]
    fn it_runs_while_it_holds_an_instance() {
        assert!(!running(&world(0, 0), C));
        assert!(running(&world(0x3_0000_0000, 0), C));
        assert!(running(&world(0, 0x3_0000_0000), C));
        assert!(!running(&Fake::default(), C));
    }

    #[test]
    fn the_mode_comes_from_the_variable() {
        assert_eq!(mode(None), Mode::Death);
        assert_eq!(mode(Some("off")), Mode::Off);
        assert_eq!(mode(Some(" all ")), Mode::All);
        assert_eq!(mode(Some("death")), Mode::Death);
        assert_eq!(mode(Some("x")), Mode::Death);
    }
}
