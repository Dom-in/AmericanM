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
/// `call`s of the script thread creator `fn(program_hash: u32, params:
/// *const u8) -> u32` (0: no thread). The two direct callers, both in the
/// script manager.
const CREATE_THREAD_SITES: [usize; 2] = [0x029d_ea27, 0x029d_f3c6];
const CREATE_THREAD: usize = 0x03de_c030;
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
/// `call` of the per-frame pad pairing in the user manager's update:
/// `fn(manager: *mut u8)`, under the manager's lock. It pairs a pad with
/// the first user that has none only when one of the pad's buttons is
/// released. The boot screens ("press a button") normally do that; with
/// them gone, sticks and the mouse never pair one and the title shows its
/// "controller disconnected" notice.
const PAIR_PADS_SITE: usize = 0x0053_9571;
const PAIR_PADS: usize = 0x006a_eb00;
/// Builds a pairing (72 bytes) from a device entry: `fn(out, entry) -> out`.
const PAIRING_FROM_DEVICE: usize = 0x0221_1310;
/// Whether a pairing names a device: `fn(pairing) -> bool`.
const PAIRING_IS_SET: usize = 0x006a_ec10;
/// Takes the device from the other users: `fn(manager, pairing)`.
const PAIRING_CLAIM: usize = 0x0221_1520;
/// Gives a user slot the device: `fn(slot, pairing)`.
const PAIRING_GIVE: usize = 0x0221_15f0;
/// User manager layout: first user slot, its device count, the device
/// list (count, array of 72-byte entries).
const USER_SLOT0: usize = 0x28;
const USER_SLOT0_DEVICES: usize = 0x4c;
const DEVICE_COUNT: usize = 0x564;
const DEVICE_LIST: usize = 0x568;
/// Session state (u32): 3 waits for the first loading screen, 0 is idle.
pub const SESSION_STATE: usize = 0x098f_828c;
/// Run state (u32): 2 is ready to start a game.
pub const RUN_STATE: usize = 0x0712_75b8;
/// Asks the title to end its loading screen: `fn()`. Normally only its
/// story scripts (or a UI flow) do; a sandbox blocks those, so we do.
const LOAD_REQUEST_END: usize = 0x01cd_70a0;
/// Starts a screen fade: `fn(ms: u32, argb: *const u32, mode: u32, extra: u32)`.
/// The UI flow's fade node calls it with mode 2 and extra 0 as it leaves,
/// right before it asks for the end of the loading screen.
const START_FADE: usize = 0x01d8_7eb0;
/// Fades the screen to a colour: `fn(ms: u32, a: u32, argb: *const u32, layer: u32, c: u32)`,
/// as the fade node's other branch does (a = 1). A fade stays until one on
/// the same layer replaces it.
const FADE_TO: usize = 0x03dd_c2b0;
/// The fade layer the UI flow's fade node (and [`START_FADE`] here) uses.
const FADE_LAYER: u32 = 2;
/// Moves an entity: `fn(entity, pos: *const [f32; 4])`, `pos` 16-byte
/// aligned world x, y, z (the entity's cell is worked out from them).
const TELEPORT: usize = 0x05cb_faf0;
/// The local player's entity (pointer).
pub const LOCAL_PLAYER: usize = 0x0ab5_6e38;
/// Where a sandbox player starts until a spawn resource says otherwise
/// (world x, y, z): an outdoor sidewalk, where the title's own system
/// programs place the player. (Characters outside are not drawn while the
/// camera is in an interior, so a spawn indoors hides the others.)
const SPAWN: [f32; 3] = [-1820.5, -2004.5, 5.0];
#[repr(C, align(16))]
struct Pos([f32; 4]);
/// The title's loading screen type (u32): 0 while none is shown.
pub const LOAD_SCREEN_TYPE: usize = 0x0745_3ed0;

static IMAGE: AtomicUsize = AtomicUsize::new(0);

/// Where the title is mapped (0 before, or in a host without it).
pub fn image() -> usize {
    IMAGE.load(Ordering::Acquire)
}

/// Whether the boot hooks went in (false in a host without the title).
pub fn installed() -> bool {
    IMAGE.load(Ordering::Acquire) != 0
}
/// The world waits at the title's boot (session state 3) until [`release`]:
/// the menu comes first, and a connect starts the world.
static HELD: AtomicBool = AtomicBool::new(false);
/// The boot reached the point where [`hold`] stops it.
static WAITING: AtomicBool = AtomicBool::new(false);

/// Keeps the world from starting until [`release`]. Call before [`install`].
pub fn hold() {
    HELD.store(true, Ordering::Relaxed);
}

/// Lets the world start (a connect, or no menu to wait in).
pub fn release() {
    HELD.store(false, Ordering::Relaxed);
}

/// Whether the world may start (nothing holds it).
pub fn released() -> bool {
    !HELD.load(Ordering::Relaxed)
}

/// Whether the boot got to the point where [`hold`] stops it.
pub fn waiting() -> bool {
    WAITING.load(Ordering::Relaxed)
}

static UI_SIGNALLED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicUsize = AtomicUsize::new(0);
/// Script programs the title asked to start, in order: (hash, allowed).
static SCRIPTS: std::sync::Mutex<Vec<(u32, bool)>> = std::sync::Mutex::new(Vec::new());
/// Whether the title's own scripts may run (`AMERICANM_GAME_SCRIPTS=1`).
static GAME_SCRIPTS: AtomicBool = AtomicBool::new(false);
/// The title has asked for its first script (its script system runs).
static SCRIPTS_SEEN: AtomicBool = AtomicBool::new(false);
/// We asked the loading screen to end.
static LOAD_ENDED: AtomicBool = AtomicBool::new(false);
/// The title's programs a sandbox runs (found by allowing and blocking them
/// one by one): the root and the system programs it starts.
const SANDBOX_SCRIPTS: &str = "5b5eeffe,2f44071a,889f3695,cbc14f15,9513bb24";
/// Programs allowed even so (`AMERICANM_SCRIPT_ALLOW`: hex hashes, comma
/// separated): for finding which of the title's programs a sandbox needs.
static ALLOWED: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();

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

/// [`f`] for other modules.
///
/// # Safety
/// As for [`f`].
pub(crate) unsafe fn call<T: Copy>(rva: usize) -> T {
    // SAFETY: the caller's promise.
    unsafe { f(rva) }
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
    // SAFETY: this build, on the main thread.
    unsafe { crate::language::tick(IMAGE.load(Ordering::Acquire), session, settled()) };
    // SAFETY: as above.
    unsafe { crate::minimap::tick(IMAGE.load(Ordering::Acquire), session, settled()) };
    if session == 3 {
        WAITING.store(true, Ordering::Relaxed);
    }
    if session == 3 && released() && !UI_SIGNALLED.swap(true, Ordering::Relaxed) {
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
    // With the story blocked nothing ends the loading screen: once the
    // world runs and the script system has started, we do.
    if STARTED.load(Ordering::Relaxed)
        && !GAME_SCRIPTS.load(Ordering::Relaxed)
        && SCRIPTS_SEEN.load(Ordering::Relaxed)
        && !LOAD_ENDED.swap(true, Ordering::Relaxed)
    {
        // SAFETY: this build's function, no arguments, on the main thread.
        // SAFETY: as the fade node calls them, on the main thread.
        unsafe {
            *LOAD_ENDED_AT.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(std::time::Instant::now());
            let black: u32 = 0xff00_0000;
            f::<extern "C" fn(u32, *const u32, u32, u32)>(START_FADE)(1000, &black, 2, 0);
            f::<extern "C" fn()>(LOAD_REQUEST_END)();
        }
    }
    if LOAD_ENDED.load(Ordering::Relaxed) {
        respawn_fade_in();
        let image = IMAGE.load(Ordering::Acquire);
        if FIRST_PUT.load(Ordering::Relaxed) {
            hold_spawn(image, false);
        } else {
            // The title puts the player back at its first placement for a
            // while, so a resource's spawn (asked for as its scripts start)
            // is waited for under the fade and made the first placement.
            if let Some(p) = take_teleport_request() {
                hold_at(p);
                SCRIPT_MOVES.fetch_add(1, Ordering::Relaxed);
            }
            let spot = SCRIPT_SPOT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some();
            let waited = LOAD_ENDED_AT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none_or(|t| t.elapsed() >= FIRST_PUT_WAIT);
            if spot || waited {
                FIRST_PUT.store(true, Ordering::Relaxed);
                hold_spawn(image, true);
            }
        }
        if settled() {
            // SAFETY: this build, on the main thread.
            unsafe { crate::world::tick(IMAGE.load(Ordering::Acquire)) };
            // SAFETY: as above.
            unsafe { crate::health::tick(IMAGE.load(Ordering::Acquire)) };
            // SAFETY: as above.
            unsafe { crate::postfx::tick(IMAGE.load(Ordering::Acquire)) };
            // SAFETY: as above.
            unsafe { crate::blips::tick(IMAGE.load(Ordering::Acquire)) };
            // SAFETY: as above.
            unsafe { crate::hud::tick(IMAGE.load(Ordering::Acquire)) };
            let image = IMAGE.load(Ordering::Acquire);
            crate::debug::tick(image, spawn_point(), |[x, y, z]| {
                // SAFETY: this build's global and function, on the main thread.
                unsafe {
                    let ped = ((image + LOCAL_PLAYER) as *const usize).read_volatile();
                    if ped != 0 {
                        let pos = Pos([x, y, z, 0.0]);
                        f::<extern "C" fn(usize, *const Pos)>(TELEPORT)(ped, &pos);
                        crate::action::settle();
                    }
                }
            });
        }
        if FIRST_PUT.load(Ordering::Relaxed)
            && let Some([x, y, z]) = take_teleport_request()
        {
            let image = IMAGE.load(Ordering::Acquire);
            let here =
                crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
                    .map(|r| r.pos);
            if needs_hold(here, [x, y, z]) {
                // The spot becomes the spawn hold's: while the hold lasts,
                // the title's own late placement is undone towards it.
                hold_at([x, y, z]);
            } else {
                // An earlier spot's hold would pull the player back to it.
                *HOLD_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = None;
                fade_back();
            }
            *LAST_PUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
            // SAFETY: this build's global and function, on the main thread.
            unsafe {
                let ped = ((image + LOCAL_PLAYER) as *const usize).read_volatile();
                if ped != 0 {
                    let pos = Pos([x, y, z, 0.0]);
                    f::<extern "C" fn(usize, *const Pos)>(TELEPORT)(ped, &pos);
                    crate::action::settle();
                    SCRIPT_MOVES.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        // The local character's jumps, climbs and falls, to send.
        {
            let image = IMAGE.load(Ordering::Acquire);
            if let Some(r) =
                crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
            {
                // SAFETY: this build's global, on the main thread.
                let ped = unsafe { ((image + LOCAL_PLAYER) as *const usize).read_volatile() };
                // SAFETY: the local character record (or 0), main thread.
                unsafe { crate::action::watch(ped, r.pos) };
            }
        }
        crate::remote::tick(settled(), |ped, [x, y, z]| {
            let pos = Pos([x, y, z, 0.0]);
            // SAFETY: a character the remote module made, on the main thread.
            unsafe { f::<extern "C" fn(usize, *const Pos)>(TELEPORT)(ped, &pos) };
        });
        let move_entity = |e: usize, [x, y, z]: [f32; 3]| {
            let pos = Pos([x, y, z, 0.0]);
            // SAFETY: a vehicle the vehicles module checked, on the main thread.
            unsafe { f::<extern "C" fn(usize, *const Pos)>(TELEPORT)(e, &pos) };
        };
        crate::vehicles::tick(IMAGE.load(Ordering::Acquire), settled(), &move_entity);
        crate::peds::tick(IMAGE.load(Ordering::Acquire), settled(), &move_entity);
        crate::objects::tick(IMAGE.load(Ordering::Acquire), settled(), &move_entity);
    }
}

/// The script thread creator, filtered: in a sandbox the title's own
/// programs (story, missions, the phone, everything else) get no thread.
extern "C" fn create_thread(hash: u32, params: usize) -> u32 {
    SCRIPTS_SEEN.store(true, Ordering::Relaxed);
    let allowed =
        GAME_SCRIPTS.load(Ordering::Relaxed) || ALLOWED.get().is_some_and(|a| a.contains(&hash));
    if let Ok(mut s) = SCRIPTS.lock() {
        s.push((hash, allowed));
    }
    if hash == STORY_DIRECTOR && !allowed && is_respawn() {
        respawn_seen(crate::death::Sign::Story);
        *RESPAWNED_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    }
    if !allowed {
        return 0;
    }
    // The title's system programs put the player at their own start when
    // they begin: the spawn hold lasts until well after the last one.
    static STARTED_ONCE: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    let first = STARTED_ONCE.lock().is_ok_and(|mut s| {
        let new = !s.contains(&hash);
        if new {
            s.push(hash);
        }
        new
    });
    if first && LOAD_ENDED.load(Ordering::Relaxed) && !SPOT_DONE.load(Ordering::Relaxed) {
        // Only ever longer: a resource's spot hold (a minute) must not be
        // cut to this one's 20 s.
        let end = std::time::Instant::now() + HOLD;
        let mut until = HOLD_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
        *until = Some(until.map_or(end, |t| t.max(end)));
    }
    // SAFETY: the original, with the caller's two arguments.
    unsafe { f::<extern "C" fn(u32, usize) -> u32>(CREATE_THREAD)(hash, params) }
}

/// The title's story program. The sandbox blocks it; the title asks for it
/// as the world starts and again each time it has respawned the player
/// (after a death, or a fall out of the world), which the story would
/// then fade in from black.
const STORY_DIRECTOR: u32 = 0xf024_c932;
/// The title's respawns of the local player, from its two signs.
static GAME_RESPAWNS: std::sync::Mutex<crate::death::Respawns> =
    std::sync::Mutex::new(crate::death::Respawns::new());
/// When it last did, until the screen is faded back in.
static RESPAWNED_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// How long after the title's respawn the screen comes back: a resource
/// moving the player meanwhile keeps it black under its own hold.
const RESPAWN_FADE_IN: std::time::Duration = std::time::Duration::from_millis(1500);
/// The title's layers a respawn may leave black (ours, [`FADE_LAYER`], is
/// left to the hold).
const RESPAWN_LAYERS: [u32; 3] = [0, 1, 3];

/// Times the title respawned the local player: it asked for the story
/// program (see [`STORY_DIRECTOR`]) or the player came back from the dead.
pub fn game_respawns() -> usize {
    GAME_RESPAWNS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .count()
}

fn respawn_seen(sign: crate::death::Sign) {
    // The drop onto the ground after it is no jump.
    crate::action::settle();
    GAME_RESPAWNS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .seen(sign, std::time::Instant::now());
}

/// The local player was dead and is not any more: the title brought them
/// back. It does not always ask for the story program then, so this counts
/// as a respawn too (once, if the request also comes).
pub fn player_revived() {
    respawn_seen(crate::death::Sign::Revived);
}

/// A request for the story program now is a respawn: the player has been
/// placed, well after the world started (it also asks a few seconds after
/// the loading screen).
fn is_respawn() -> bool {
    LOAD_ENDED.load(Ordering::Relaxed)
        && !placing()
        && LOAD_ENDED_AT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(20))
}

/// After a respawn by the title, nothing of the story fades the screen
/// back in: we do (main thread).
fn respawn_fade_in() {
    let due = {
        let mut at = RESPAWNED_AT.lock().unwrap_or_else(|e| e.into_inner());
        let due = at.is_some_and(|t| t.elapsed() >= RESPAWN_FADE_IN);
        if due {
            *at = None;
        }
        due
    };
    if due {
        let black: u32 = 0xff00_0000;
        for layer in RESPAWN_LAYERS {
            // SAFETY: as at the end of the loading screen, on the main thread.
            unsafe {
                f::<extern "C" fn(u32, *const u32, u32, u32)>(START_FADE)(800, &black, layer, 0)
            };
        }
        if !HOLD_UNTIL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            // No hold of ours: nothing else brings our layer back either.
            // SAFETY: as above.
            unsafe {
                f::<extern "C" fn(u32, *const u32, u32, u32)>(START_FADE)(
                    800, &black, FADE_LAYER, 0,
                )
            };
        }
    }
}

/// How many times a pad was paired by us.
static PAIRED: AtomicUsize = AtomicUsize::new(0);

/// The pairing pass, then: once the boot states are over, a first user
/// with no pad gets the first one, the way the title's own pass gives it
/// on a button release (the same calls, in the same order, under the same
/// lock).
extern "C" fn pair_pads(manager: usize) {
    // SAFETY: the original, with the caller's argument.
    unsafe { f::<extern "C" fn(usize)>(PAIR_PADS)(manager) };
    if read_u32(SESSION_STATE) != 0 {
        return;
    }
    // SAFETY: the user manager the title passed, read and changed with its
    // own functions on its own thread, under its lock.
    unsafe {
        let devices = ((manager + USER_SLOT0_DEVICES) as *const u32).read();
        let count = ((manager + DEVICE_COUNT) as *const u32).read();
        if devices != 0 || count == 0 {
            return;
        }
        let first = ((manager + DEVICE_LIST) as *const usize).read();
        #[repr(C, align(16))]
        struct Pairing([u8; 0x48]);
        let mut p = Pairing([0; 0x48]);
        let at = p.0.as_mut_ptr() as usize;
        f::<extern "C" fn(usize, usize) -> usize>(PAIRING_FROM_DEVICE)(at, first);
        if f::<extern "C" fn(usize) -> bool>(PAIRING_IS_SET)(at) {
            f::<extern "C" fn(usize, usize)>(PAIRING_CLAIM)(manager, at);
            f::<extern "C" fn(usize, usize)>(PAIRING_GIVE)(manager + USER_SLOT0, at);
            PAIRED.fetch_add(1, Ordering::Relaxed);
        }
        // The pairing holds a reference to the device's reading.
        let reading = ((at + 0x20) as *const usize).read();
        if reading != 0 {
            let release = ((reading as *const usize).read() + 0x10) as *const usize;
            std::mem::transmute::<usize, extern "C" fn(usize)>(release.read())(reading);
        }
    }
}

/// Pads paired by us so far.
pub fn pads_paired() -> usize {
    PAIRED.load(Ordering::Relaxed)
}

/// Reverse-engineering aid: the function at `AMERICANM_SPY` (an RVA, and how
/// many of its first bytes are whole, position independent instructions) has its latest caller kept.
static SPY: std::sync::OnceLock<&'static std::sync::atomic::AtomicUsize> =
    std::sync::OnceLock::new();

/// The latest return address into the spied function's callers (an RVA).
pub fn spied_caller() -> Option<usize> {
    let at = SPY.get()?.load(Ordering::Relaxed);
    (at != 0).then(|| at.wrapping_sub(IMAGE.load(Ordering::Acquire)))
}

/// Script start requests since the last call: (hash, allowed).
pub fn take_script_requests() -> Vec<(u32, bool)> {
    SCRIPTS
        .lock()
        .map(|mut s| std::mem::take(&mut *s))
        .unwrap_or_default()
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

/// The title's loading screen type now (0: none shown).
pub fn load_screen() -> u32 {
    read_u32(LOAD_SCREEN_TYPE)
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
    crate::language::init();
    crate::minimap::init();
    crate::hud::init();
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
    GAME_SCRIPTS.store(
        std::env::var_os("AMERICANM_GAME_SCRIPTS").is_some_and(|v| v == "1"),
        Ordering::Relaxed,
    );
    // AMERICANM_SPY=<rva>[:<len>]: len (5..16, default 5) bytes of whole
    // instructions at the entry.
    if let Some((rva, len)) = std::env::var("AMERICANM_SPY").ok().and_then(|s| {
        let (r, l) = s.split_once(':').unwrap_or((&s, "5"));
        Some((
            usize::from_str_radix(r.trim_start_matches("0x"), 16).ok()?,
            l.parse::<usize>().ok()?.clamp(5, 16),
        ))
    }) {
        // SAFETY: an address of this image the developer chose; its bytes
        // are checked against themselves only, so the choice is theirs.
        unsafe {
            let first = std::slice::from_raw_parts((image + rva) as *const u8, len).to_vec();
            if let Ok(s) = hook::spy_entry(image + rva, &first) {
                let _ = SPY.set(s);
            }
        }
    }
    // The sandbox's default: the root program and its system programs
    // (they set up streaming, the camera and the player); the story
    // (0xb5ddd565, it plays the prologue) and everything else stays off.
    let _ = ALLOWED.set(
        std::env::var("AMERICANM_SCRIPT_ALLOW")
            .unwrap_or_else(|_| SANDBOX_SCRIPTS.into())
            .split(',')
            .filter_map(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
            .collect(),
    );
    for site in CREATE_THREAD_SITES {
        redirect(
            site,
            CREATE_THREAD,
            create_thread as *const () as usize,
            "script thread",
        )?;
    }
    redirect(
        PAIR_PADS_SITE,
        PAIR_PADS,
        pair_pads as *const () as usize,
        "pad pairing",
    )?;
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
        .chain(MINI_UPDATE_SITES)
        .chain(CREATE_THREAD_SITES)
        .chain([PAIR_PADS_SITE]);
    for site in sites {
        let mut b = [0u8; 5];
        if site + 5 > size || !mem.read(image + site, &mut b) || b[0] != 0xe8 {
            return Err(format!("no call at {site:#x} in this image"));
        }
    }
    Ok(())
}

/// Which spawn spot is ours (the server's player id): players stand apart instead
/// of inside each other.
static SPAWN_SLOT: AtomicUsize = AtomicUsize::new(0);
/// Until when the local player is held at the spawn: the title places its
/// player at its own start a few seconds after the world opens.
static HOLD_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
const HOLD: std::time::Duration = std::time::Duration::from_secs(20);
/// Times the local player was put (back) at the spawn.
static SPAWNS: AtomicUsize = AtomicUsize::new(0);
/// When the hold last put the player back, and how far away it was (m, f32 bits).
static LAST_PUT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static LAST_OFF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Where the player was before the last put (x, y, z as f32 bits).
static LAST_FROM: [std::sync::atomic::AtomicU32; 3] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 3];
/// When we ended the loading screen.
static LOAD_ENDED_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// The world has had time to stream in around the player and the spawn hold
/// hasn't moved them lately: characters made before that aren't drawn.
fn settled() -> bool {
    let since = |m: &std::sync::Mutex<Option<std::time::Instant>>, s: u64| {
        m.lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(s))
    };
    LOAD_ENDED.load(Ordering::Relaxed) && since(&LOAD_ENDED_AT, 10) && since(&LAST_PUT, 3)
}

pub fn set_spawn_slot(slot: usize) {
    SPAWN_SLOT.store(slot, Ordering::Relaxed);
}

/// Times the local player was put (back) at the spawn, how far away it
/// was the last time and where.
pub fn spawns() -> (usize, f32, [f32; 3]) {
    (
        SPAWNS.load(Ordering::Relaxed),
        f32::from_bits(LAST_OFF.load(Ordering::Relaxed)),
        std::array::from_fn(|i| f32::from_bits(LAST_FROM[i].load(Ordering::Relaxed))),
    )
}

/// How far (m) from the spawn a player may be while the hold lasts (the
/// spots of the first eight players are within 10 m).
const NEAR_SPAWN: f32 = 12.0;
/// How far (m) from a resource's spot a player may be while the hold lasts.
const NEAR_SPOT: f32 = 3.0;

fn spawn_point() -> [f32; 3] {
    let [x, y, z] = SPAWN;
    // Along the sidewalk (east-west), 2.5 m apart: 0, +1, -1, +2, -2 steps.
    let slot = (SPAWN_SLOT.load(Ordering::Relaxed) % 8) as i32;
    let step = if slot % 2 == 1 {
        (slot + 1) / 2
    } else {
        -(slot / 2)
    };
    [x + 2.5 * step as f32, y, z]
}

/// Where the automatic respawn brings a dead player back: this player's
/// spawn point, facing along the sidewalk (east).
pub fn respawn_point() -> ([f32; 3], f32) {
    let [x, y, z] = spawn_point();
    ([x, y, z + 0.5], 90.0)
}

/// Puts the local player at the spawn (`start`), then while the hold lasts
/// puts it back whenever the title moves it away.
fn hold_spawn(image: usize, start: bool) {
    let mut until = HOLD_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
    if start {
        let end = std::time::Instant::now() + HOLD;
        *until = Some(until.map_or(end, |t| t.max(end)));
    }
    let Some(t) = *until else { return };
    if std::time::Instant::now() >= t {
        *until = None;
        fade_back();
        return;
    }
    // SAFETY: this build's global and the record it points at (matrix at
    // +0x40), on the main thread.
    unsafe {
        let ped = ((image + LOCAL_PLAYER) as *const usize).read_volatile();
        if ped == 0 {
            return;
        }
        let Some(here) =
            crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
        else {
            return;
        };
        let here = here.pos;
        let before = LAST_HERE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(here);
        // A resource's spot, or this player's spot on the spawn.
        let spot = *SCRIPT_SPOT.lock().unwrap_or_else(|e| e.into_inner());
        let want = spot.unwrap_or_else(spawn_point);
        // The player stood at the spot and sees the world again: from now
        // until the hold ends only the title's jumps back are undone (a
        // walk away is the player's own).
        if spot.is_some() && SPOT_HELD.load(Ordering::Relaxed) {
            let jump = before.is_some_and(|b| {
                (0..3).map(|i| (here[i] - b[i]).powi(2)).sum::<f32>() > JUMP * JUMP
            });
            if jump {
                let pos = Pos([want[0], want[1], want[2], 0.0]);
                f::<extern "C" fn(usize, *const Pos)>(TELEPORT)(ped, &pos);
                SPAWNS.fetch_add(1, Ordering::Relaxed);
                LAST_HERE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replace(want);
            }
            return;
        }
        // Measured from the spawn itself, not this player's spot on it: the
        // title may push a player off a spot it finds blocked, and putting
        // them back there every second would never end.
        let center = spot.unwrap_or(SPAWN);
        let d2 = (0..3).map(|i| (here[i] - center[i]).powi(2)).sum::<f32>();
        let mut last = LAST_PUT.lock().unwrap_or_else(|e| e.into_inner());
        let due = last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
        // A resource's spot is one player's: held closely, as the title pulls
        // the player back towards its start for a while.
        let near = if spot.is_some() {
            NEAR_SPOT
        } else {
            NEAR_SPAWN
        };
        // A resource's spot that held for a while (the ground there is in):
        // the hold is over, for good.
        // Below a resource's spot and still going down: falling through it,
        // its ground not in yet. One that stays put below it (floating in
        // water under a spot set above the surface) has landed.
        let sinking = before.is_some_and(|b| here[2] < b[2] - 0.05);
        let falling = sinking && spot.is_some_and(|s| here[2] < s[2] - 1.5);
        let mut near_since = NEAR_SINCE.lock().unwrap_or_else(|e| e.into_inner());
        if d2 <= near * near && !falling {
            near_since.get_or_insert_with(std::time::Instant::now);
            *PINNED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        } else {
            *near_since = None;
        }
        if spot.is_some() && !start && near_since.is_some_and(|t| t.elapsed() >= SPOT_STUCK) {
            // Placed: the screen comes back, but the title can still pull
            // the player back to its start for a while after loading, so
            // the hold goes on (see above) until it ends.
            *near_since = None;
            SPOT_HELD.store(true, Ordering::Relaxed);
            SPOT_DONE.store(true, Ordering::Relaxed);
            fade_back();
            return;
        }
        // The title keeping the player at one place near a resource's spot,
        // re-put after re-put (seen for a whole minute at its own start,
        // 5 m from the spot): the player stays there instead, so the screen
        // and the loading screen don't wait for a spot that can't be had.
        if spot.is_some() && !start && !falling && d2 > near * near && due {
            let mut pin = PINNED.lock().unwrap_or_else(|e| e.into_inner());
            let same = pin.is_some_and(|(p, _)| {
                (0..3).map(|i| (here[i] - p[i]).powi(2)).sum::<f32>() <= PIN_SAME * PIN_SAME
            });
            if !same {
                *pin = Some((here, std::time::Instant::now()));
            }
            let pinned_long = pin.is_some_and(|(_, t)| t.elapsed() >= PIN_GIVE_UP);
            if pinned_long && d2 <= NEAR_SPAWN * NEAR_SPAWN {
                *pin = None;
                PINNED_AT
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .replace(here);
                *near_since = None;
                *until = None;
                SPOT_HELD.store(true, Ordering::Relaxed);
                SPOT_DONE.store(true, Ordering::Relaxed);
                fade_back();
                return;
            }
        }
        // A falling player goes back up at once, so they wait at the spot
        // instead of dropping out of the world.
        if start || falling || (d2 > near * near && due) {
            *last = Some(std::time::Instant::now());
            LAST_OFF.store(d2.sqrt().to_bits(), Ordering::Relaxed);
            for (a, v) in LAST_FROM.iter().zip(here) {
                a.store(v.to_bits(), Ordering::Relaxed);
            }
            let pos = Pos([want[0], want[1], want[2], 0.0]);
            f::<extern "C" fn(usize, *const Pos)>(TELEPORT)(ped, &pos);
            SPAWNS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Whether the player is still being placed after the loading screen: the
/// first placement has not happened, or a resource's spot has not held yet.
pub fn placing() -> bool {
    // Only after our own end of the loading screen (not with the title's
    // own scripts running it).
    if !installed() || !LOAD_ENDED.load(Ordering::Relaxed) {
        return false;
    }
    if !FIRST_PUT.load(Ordering::Relaxed) {
        return true;
    }
    let spot = SCRIPT_SPOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    let holding = HOLD_UNTIL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    spot && holding && !SPOT_DONE.load(Ordering::Relaxed)
}

/// The player has been put at the spawn (or a resource's spot) once.
static FIRST_PUT: AtomicBool = AtomicBool::new(false);
/// How long after the loading screen the first placement waits for a
/// resource to ask for a spot.
const FIRST_PUT_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
/// Holds the local player at a resource's spot for [`SPOT_HOLD`]: until the
/// ground there has streamed in, the title puts the player back where it
/// last stood on ground.
fn hold_at(p: [f32; 3]) {
    if !FADED.swap(true, Ordering::Relaxed) {
        let black: u32 = 0xff00_0000;
        // SAFETY: this build's function, as its fade-to-black helper calls
        // it, on the main thread.
        unsafe {
            f::<extern "C" fn(u32, u32, *const u32, u32, u32)>(FADE_TO)(
                250, 1, &black, FADE_LAYER, 0,
            )
        };
    }
    *SCRIPT_SPOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
    SPOT_HELD.store(false, Ordering::Relaxed);
    *PINNED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let end = std::time::Instant::now() + SPOT_HOLD;
    let mut until = HOLD_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
    *until = Some(until.map_or(end, |t| t.max(end)));
}
const SPOT_HOLD: std::time::Duration = std::time::Duration::from_secs(60);
/// After this long since the loading screen the title no longer pulls the
/// player back to its start.
const PULL_BACK_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
/// A move shorter than this (horizontally) lands where the world is
/// already streamed in.
const STREAMED: f32 = 150.0;

/// Whether a script's move to `to` needs the hold: early on (the title
/// still pulls the player back) or far away (the ground there may not be
/// in yet, so a player could fall through it). A short move later on is
/// left alone, even into the air: a resource may mean the player to fall.
fn needs_hold(here: Option<[f32; 3]>, to: [f32; 3]) -> bool {
    let early = LOAD_ENDED_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_none_or(|t| t.elapsed() < PULL_BACK_WINDOW);
    early || needs_streaming(here, to)
}

fn needs_streaming(here: Option<[f32; 3]>, to: [f32; 3]) -> bool {
    here.is_none_or(|h| (h[0] - to[0]).hypot(h[1] - to[1]) > STREAMED)
}
/// The screen was faded to black for a resource's spot.
static FADED: AtomicBool = AtomicBool::new(false);

/// Fades back in if [`hold_at`] faded out.
fn fade_back() {
    if FADED.swap(false, Ordering::Relaxed) {
        let black: u32 = 0xff00_0000;
        // SAFETY: as at the end of the loading screen, on the main thread.
        unsafe {
            f::<extern "C" fn(u32, *const u32, u32, u32)>(START_FADE)(800, &black, FADE_LAYER, 0)
        };
    }
}

/// How long the title may keep the player at one place off a resource's
/// spot before the hold gives the spot up.
const PIN_GIVE_UP: std::time::Duration = std::time::Duration::from_secs(10);
/// Found within this (m) of where the last re-put found them: the same place.
const PIN_SAME: f32 = 1.0;
/// Where the hold last found the player, re-putting them, and since when.
static PINNED: std::sync::Mutex<Option<([f32; 3], std::time::Instant)>> =
    std::sync::Mutex::new(None);
/// Where the hold gave a spot up because the title kept the player there.
static PINNED_AT: std::sync::Mutex<Option<[f32; 3]>> = std::sync::Mutex::new(None);

/// Where the spawn hold last gave up a resource's spot (the title kept the
/// player elsewhere); taken once.
pub fn take_pinned() -> Option<[f32; 3]> {
    PINNED_AT.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// How long the player must stay at a resource's spot to end the hold.
const SPOT_STUCK: std::time::Duration = std::time::Duration::from_secs(5);
/// Since when the player has stood near the hold's spot.
static NEAR_SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// A resource's spot held: title scripts starting later no longer bring
/// the spawn hold back.
static SPOT_DONE: AtomicBool = AtomicBool::new(false);
/// The player has stood at the current spot: the rest of its hold only
/// undoes the title's jumps back ([`JUMP`]).
static SPOT_HELD: AtomicBool = AtomicBool::new(false);
/// Farther than this between two frames is not the player's own move.
const JUMP: f32 = 4.0;
/// Where the player was at the hold's last look.
static LAST_HERE: std::sync::Mutex<Option<[f32; 3]>> = std::sync::Mutex::new(None);

/// Where a resource last put the local player: the spawn hold keeps it
/// there instead of at the spawn.
static SCRIPT_SPOT: std::sync::Mutex<Option<[f32; 3]>> = std::sync::Mutex::new(None);
/// Times a resource moved the local player.
static SCRIPT_MOVES: AtomicUsize = AtomicUsize::new(0);

/// Times a resource moved the local player.
pub fn script_moves() -> usize {
    SCRIPT_MOVES.load(Ordering::Relaxed)
}

/// Where a script asked to move the local player (the latest ask wins);
/// carried out on the main thread by [`tick`].
static TELEPORT_REQUEST: std::sync::Mutex<Option<[f32; 3]>> = std::sync::Mutex::new(None);

/// Moves the local player to `pos` on the next frame.
pub fn request_teleport(pos: [f32; 3]) {
    if let Ok(mut r) = TELEPORT_REQUEST.lock() {
        *r = Some(pos);
    }
}

fn take_teleport_request() -> Option<[f32; 3]> {
    TELEPORT_REQUEST.lock().ok()?.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_far_moves_need_streaming() {
        let here = Some([-1820.5, -2004.5, 4.9]);
        assert!(!needs_streaming(here, [-1820.5, -2004.5, 400.0]));
        assert!(!needs_streaming(here, [-1720.5, -1904.5, 4.9]));
        assert!(needs_streaming(here, [-1520.5, -2004.5, 4.9]));
        assert!(needs_streaming(None, [0.0, 0.0, 0.0]));
    }
}
