//! Straight into the world: no boot screens (account choice, legal pages,
//! intro movies, menus), build b99f876b only.
//!
//! Found with this repository's tools (`disasm`, `refs`, `dump`, `sample`)
//! in the prepared image and in running games:
//!
//! - The session's boot states wait while one UI flow (hash `0xBAAB6434`)
//!   is active: the screens before the game. An init function starts that
//!   flow with one call ([`FLOW_START_SITE`]); we point it at a function
//!   that does nothing, so the flow never starts.
//! - Session state 3 waits until a UI node has started (a signal its
//!   nodes fire). The blocking session states call a reduced
//!   "mini update" each pass; we redirect those calls so a tick of ours
//!   runs on the game's main thread there, and in state 3 it restarts and
//!   completes that signal the way a UI node does on entering and leaving.
//! - After the boot states the title starts the world session by itself
//!   (its one mode, 1, "Americas World"); with no menu over it, nothing
//!   restarts it with the story. A menu's start (state 7) would: calling
//!   it from here tore the running session down and crashed (a manager
//!   freed by the teardown), so we do not.
//!
//! Nothing here touches sign-in, licences or other checks: the session
//! states run all of them as before.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::hook;

/// `call` of the flow start inside the boot-flow init function.
const FLOW_START_SITE: usize = 0x021b_8e70;
const FLOW_START: usize = 0x0230_98a0;
/// `call` of the per-frame session update in the app's frame function.
const SESSION_UPDATE_SITE: usize = 0x0081_2696;
const SESSION_UPDATE: usize = 0x021b_6ca0;
/// `call`s of the mini update inside the blocking session states.
const MINI_UPDATE_SITES: [usize; 5] = [
    0x021b_70a5,
    0x021b_7153,
    0x021b_7220,
    0x021b_7564,
    0x021b_7606,
];
const MINI_UPDATE: usize = 0x021b_7970;
/// Restarts a signal for a slot and notifies its listeners:
/// `fn(signal: *mut u8, slot: u32)`. UI flow nodes call it on the
/// [`UI_SIGNAL`] when they start; session state 3 waits for that.
const SIGNAL_RESTART: usize = 0x0223_10d0;
/// Completes a signal for a slot (what the waiters check):
/// `fn(signal: *mut u8, slot: *const u32)`. UI flow nodes call it when
/// they finish.
const SIGNAL_COMPLETE: usize = 0x0586_2370;
const UI_SIGNAL: usize = 0x078a_c9c8;
/// The slot the UI signal is used with (u32).
const UI_SIGNAL_SLOT: usize = 0x078a_cba0;
/// Session state (u32): 3 waits for the first loading screen, 0 is idle.
pub const SESSION_STATE: usize = 0x098f_828c;
/// Run state (u32): 2 is ready to start a game.
pub const RUN_STATE: usize = 0x0712_75b8;

static IMAGE: AtomicUsize = AtomicUsize::new(0);
static UI_SIGNALLED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicUsize = AtomicUsize::new(0);

pub fn supported(build: &str) -> bool {
    build.starts_with("b99f876b74d4a77f03af5f878223b27b")
}

/// # Safety
/// `rva` must be a function of this build with that signature.
unsafe fn f<T: Copy>(rva: usize) -> T {
    let at = IMAGE.load(Ordering::Acquire) + rva;
    // SAFETY: the caller's promise; `T` is a fn pointer type.
    unsafe { std::mem::transmute_copy::<usize, T>(&at) }
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: u32 globals of this build's data section.
    unsafe { ((IMAGE.load(Ordering::Acquire) + rva) as *const u32).read_volatile() }
}

extern "C" fn no_flow() -> u64 {
    0
}

/// Runs on the game's main thread, from the session update and from the
/// blocking session states.
fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    let session = read_u32(SESSION_STATE);
    if session == 3 && !UI_SIGNALLED.swap(true, Ordering::Relaxed) {
        // SAFETY: this build's function and data, on the main thread, as a
        // starting UI node would call it.
        unsafe {
            let image = IMAGE.load(Ordering::Acquire);
            f::<extern "C" fn(usize, u32)>(SIGNAL_RESTART)(
                image + UI_SIGNAL,
                read_u32(UI_SIGNAL_SLOT),
            );
            f::<extern "C" fn(usize, usize)>(SIGNAL_COMPLETE)(
                image + UI_SIGNAL,
                image + UI_SIGNAL_SLOT,
            );
        }
    }
    // Once the boot states are done, the title starts the world session on
    // its own (run state 2). The menu's start would restart it with the
    // story; we leave it running.
    if session == 0 && read_u32(RUN_STATE) == 2 {
        STARTED.store(true, Ordering::Relaxed);
    }
}

extern "C" fn session_update() -> u64 {
    // SAFETY: the original, called where the title called it.
    let r = unsafe { f::<extern "C" fn() -> u64>(SESSION_UPDATE)() };
    tick();
    r
}

extern "C" fn mini_update() -> u64 {
    // SAFETY: as above.
    let r = unsafe { f::<extern "C" fn() -> u64>(MINI_UPDATE)() };
    tick();
    r
}

/// (UI signal fired by us, world start asked for, ticks so far)
pub fn status() -> (bool, bool, usize) {
    (
        UI_SIGNALLED.load(Ordering::Relaxed),
        STARTED.load(Ordering::Relaxed),
        TICKS.load(Ordering::Relaxed),
    )
}

/// (session state, run state) now.
pub fn states() -> (u32, u32) {
    (read_u32(SESSION_STATE), read_u32(RUN_STATE))
}

/// Puts the redirects in. Call as soon as the title is mapped, before its
/// init runs the boot flow.
pub fn install(image: usize) -> Result<(), String> {
    check_sites(image)?;
    IMAGE.store(image, Ordering::Release);
    let redirect = |site: usize, expected: usize, ours: usize, what: &str| {
        // SAFETY: sites of this build's code, checked by `redirect_call`;
        // the title has not reached them yet.
        unsafe { hook::redirect_call(image + site, image + expected, ours) }
            .map_err(|e| format!("{what} call at {site:#x}: {e:?}"))
    };
    redirect(
        FLOW_START_SITE,
        FLOW_START,
        no_flow as *const () as usize,
        "boot flow",
    )?;
    redirect(
        SESSION_UPDATE_SITE,
        SESSION_UPDATE,
        session_update as *const () as usize,
        "session update",
    )?;
    for site in MINI_UPDATE_SITES {
        redirect(
            site,
            MINI_UPDATE,
            mini_update as *const () as usize,
            "mini update",
        )?;
    }
    Ok(())
}

/// Every site must lie inside the mapped image and hold a `call rel32`,
/// read without trusting the address (a different or partly mapped image
/// fails here instead of faulting).
fn check_sites(image: usize) -> Result<(), String> {
    use am_memscan::Memory;
    let mem = am_memscan::SelfProcess;
    let mut h = [0u8; 0x200];
    if !mem.read(image, &mut h) || &h[..2] != b"MZ" {
        return Err("no image header".into());
    }
    let nt = u32::from_le_bytes(h[0x3c..0x40].try_into().unwrap()) as usize;
    let mut size = [0u8; 4];
    if !mem.read(image + nt + 0x50, &mut size) {
        return Err("no image size".into());
    }
    let size = u32::from_le_bytes(size) as usize;
    let sites = [FLOW_START_SITE, SESSION_UPDATE_SITE]
        .into_iter()
        .chain(MINI_UPDATE_SITES);
    for site in sites {
        let mut b = [0u8; 5];
        if site + 5 > size || !mem.read(image + site, &mut b) || b[0] != 0xe8 {
            return Err(format!("no call at {site:#x} in this image"));
        }
    }
    Ok(())
}
