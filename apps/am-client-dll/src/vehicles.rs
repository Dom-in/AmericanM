//! Vehicles in the local game (build b99f876b): the pool, making one, and
//! moving one to follow another player's car.
//!
//! Found on build b99f876b:
//! * The vehicle pool header is pointed at by the global at 0xabbe7d0
//!   (storage at +0, element size at +8, capacity at +0xc, per-slot flag
//!   words at +0x28, the in-use mask at +0x30). A record's handle is at
//!   +0x9c.
//! * The title's spawner takes a request: 0x792150(callback, callback,
//!   request, callback) queues it and returns its id (u32::MAX: refused).
//!   A request is a 0x730-byte creation block and a flag word; the title's
//!   own constructor makes a default one. It picks the car's parts, loads
//!   the model and the parts, and then calls 0x2363cb0(block) at 0xc2fa66,
//!   which returns the vehicle. The block it passes there sits at +0x430
//!   of the queued request, whose id is at +0.
//!
//! So a car of ours is asked for like the title's own traffic, and picked
//! up at that call by its request's id.
//!
//! Another player's car is driven by velocity, not placed every frame: its
//! body is kept awake and given the velocity and spin that follow its
//! owner's states ([`feed`], through the game's own setters), so the game's
//! physics moves it, it collides, and its wheels roll. The front-wheel
//! angle is worked out from its speed and how fast it turns
//! ([`car::steer`]), but only written with `AMERICANM_CAR_STEER=1`: where
//! the game keeps it is not known yet.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use am_memscan::Memory;

use crate::car;

const POOL: usize = 0x0abb_e7d0;
const POOL_ALT: usize = 0x0abb_e8c8;
const ENTITY_TYPE: usize = 0x30;
const ENTITY_TYPE_VEHICLE: u8 = 2;
const HANDLE: usize = 0x9c;

const SPAWN_CALL_SITE: usize = 0x00c2_fa66;
const CREATE: usize = 0x0236_3cb0;
const BLOCK_MODEL: usize = 0x630;
const BLOCK_ROWS: usize = 0x650;
const BLOCK_POS: usize = 0x680;
const BLOCK_KIND: usize = 0x638;
const KIND_KEPT: u32 = 7;
/// 1: the car starts with a live physics body.
const BLOCK_AWAKE: usize = 0x691;
/// 1: the car falls to the ground. Else it stays where it was put, awake.
/// The byte after it must stay 0: with it 1 (as on traffic) the car drives
/// off along the road by itself, with nobody in it.
const BLOCK_DROP: usize = 0x709;
/// Where the block sits in a queued request (its id is at +0).
const REQUEST_BLOCK: usize = 0x430;
/// Default creation block: `fn(block)`, one after the other.
const BLOCK_NEW: usize = 0x0528_5ab0;
const BLOCK_INIT: usize = 0x008b_1290;
const SUBMIT: usize = 0x0079_2150;

static IMAGE: AtomicUsize = AtomicUsize::new(0);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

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

fn read<T: Copy + Default>(at: usize) -> Option<T> {
    let mut v = T::default();
    // SAFETY: a plain-old-data value read into its own storage.
    let bytes =
        unsafe { std::slice::from_raw_parts_mut((&mut v as *mut T).cast::<u8>(), size_of::<T>()) };
    am_memscan::SelfProcess.read(at, bytes).then_some(v)
}

/// The vehicles in the pool now: (record, handle).
fn live(image: usize) -> Vec<(usize, u32)> {
    for g in [POOL, POOL_ALT] {
        let Some(pool) = read::<usize>(image + g).filter(|p| *p != 0) else {
            continue;
        };
        let (Some(storage), Some(size), Some(cap), Some(flags), Some(used)) = (
            read::<usize>(pool),
            read::<u32>(pool + 8),
            read::<u32>(pool + 0xc),
            read::<usize>(pool + 0x28),
            read::<u32>(pool + 0x30),
        ) else {
            continue;
        };
        if storage == 0 || flags == 0 || used == 0 || !(0x80..=0x1000).contains(&size) {
            continue;
        }
        let out: Vec<_> = (0..cap.min(0x1_0000) as usize)
            .filter(|i| read::<u32>(flags + i * 4).is_some_and(|f| f & used == used))
            .map(|i| storage + i * size as usize)
            .filter(|v| read::<u8>(v + ENTITY_TYPE) == Some(ENTITY_TYPE_VEHICLE))
            .filter_map(|v| Some((v, read::<u32>(v + HANDLE)?)))
            .collect();
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

/// The class (function table) a record is left with once the title has
/// destroyed it: the handle and the type stay, and calling into it takes
/// the game down.
const DESTROYED: usize = 0x066c_7160;

/// Whether the record still is the vehicle with that handle.
pub fn alive(veh: usize, handle: u32) -> bool {
    let gone = IMAGE.load(Ordering::Acquire) + DESTROYED;
    read::<usize>(veh).is_some_and(|class| class != 0 && class != gone)
        && read::<u8>(veh + ENTITY_TYPE) == Some(ENTITY_TYPE_VEHICLE)
        && read::<u32>(veh + HANDLE) == Some(handle)
}

// ----- making one -----

/// A spawn request as the title takes it: the creation block, then flags.
#[repr(C, align(32))]
struct Request {
    block: [u8; 0x730],
    flags: u16,
    _rest: [u8; 0x4e],
}

/// One of the title's callback objects; all zero is none.
#[repr(C, align(32))]
struct Callback([u8; 0x20]);

/// A vehicle's record and handle.
type Made = (usize, u32);

/// Our requests by id, and the vehicle once made.
static REQUESTS: Mutex<Vec<Asked>> = Mutex::new(Vec::new());

struct Asked {
    id: u32,
    made: Option<(Made, std::time::Instant)>,
}

/// The title goes on setting a new car up on its worker threads: it is left
/// alone until it is drawn (the pointer here is set) and [`SETTLE`] old, or
/// until it is [`GIVE_UP`] old.
const DRAWN: usize = 0x80;
const SETTLE: std::time::Duration = std::time::Duration::from_millis(500);
const GIVE_UP: std::time::Duration = std::time::Duration::from_secs(5);

extern "C" fn spawn_spy(block: usize) -> usize {
    let image = IMAGE.load(Ordering::Acquire);
    // SAFETY: the call the title was making, with its own argument.
    let made = unsafe {
        let original: extern "C" fn(usize) -> usize = std::mem::transmute(image + CREATE);
        original(block)
    };
    if let Some(id) = read::<u32>(block - REQUEST_BLOCK)
        && let Ok(mut all) = REQUESTS.lock()
        && let Some(r) = all.iter_mut().find(|r| r.id == id && r.made.is_none())
    {
        let handle = read::<u32>(made + HANDLE).unwrap_or(0);
        r.made = Some(((made, handle), std::time::Instant::now()));
    }
    made
}

/// Watches the title's vehicle creation for our requests. At start, before
/// the title runs.
pub fn install(image: usize) -> String {
    IMAGE.store(image, Ordering::Release);
    // SAFETY: this build's call site, patched before the title runs it.
    match unsafe {
        crate::hook::redirect_call(
            image + SPAWN_CALL_SITE,
            image + CREATE,
            spawn_spy as *const () as usize,
        )
    } {
        Ok(()) => {
            READY.store(true, Ordering::Release);
            "vehicles: creation watched".into()
        }
        Err(e) => format!("vehicles: creation not watched: {e:?}"),
    }
}

static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks the title for a vehicle of model `index` (the model pool's slot) at
/// `pos` with rotation `rows`; see [`made`] for the result. `None`: refused.
///
/// # Safety
/// On the game's main thread, with the world running.
unsafe fn request(
    image: usize,
    index: u32,
    pos: [f32; 3],
    rows: car::Rows,
    drop: bool,
) -> Option<u32> {
    if !READY.load(Ordering::Acquire) {
        return None;
    }
    let mut r = Box::new(Request {
        block: [0; 0x730],
        flags: 0,
        _rest: [0; 0x4e],
    });
    let none = Callback([0; 0x20]);
    let at = r.block.as_mut_ptr() as usize;
    // SAFETY: the title's own constructor and initialiser on a block of the
    // right size and alignment.
    unsafe {
        let call: extern "C" fn(usize) = std::mem::transmute(image + BLOCK_NEW);
        call(at);
        let call: extern "C" fn(usize) = std::mem::transmute(image + BLOCK_INIT);
        call(at);
    }
    let mut put = |o: usize, v: &[u8]| r.block[o..o + v.len()].copy_from_slice(v);
    put(
        BLOCK_MODEL,
        &((index & 0xff_ffff) | 0x0b00_0000).to_le_bytes(),
    );
    // None of these four may be 0: the request is refused. The values are
    // those of the title's own traffic, but for the kind of car: 5 there
    // (ambient: the title takes it away as it likes), 7 (a script's, kept)
    // here.
    put(0x634, &0xcu32.to_le_bytes());
    put(BLOCK_KIND, &KIND_KEPT.to_le_bytes());
    put(0x644, &9u16.to_le_bytes());
    put(0x6e0, &[1]);
    put(BLOCK_AWAKE, &[1]);
    if drop {
        put(BLOCK_DROP, &[1]);
    }
    for (i, row) in rows.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            put(BLOCK_ROWS + i * 16 + j * 4, &v.to_le_bytes());
        }
    }
    for (j, v) in pos.iter().enumerate() {
        put(BLOCK_POS + j * 4, &v.to_le_bytes());
    }
    let c = none.0.as_ptr() as usize;
    // SAFETY: the title's own submit; it copies the request and callbacks.
    let id = unsafe {
        let submit: extern "C" fn(usize, usize, usize, usize) -> u32 =
            std::mem::transmute(image + SUBMIT);
        submit(c, c, &raw const *r as usize, c)
    };
    if id == u32::MAX {
        return None;
    }
    if let Ok(mut q) = REQUESTS.lock() {
        q.push(Asked { id, made: None });
    }
    Some(id)
}

/// The vehicle made for a request, once: `None` while the title still loads
/// it or sets it up, `(0, 0)` if it made none or took it away again.
fn made(id: u32) -> Option<Made> {
    let mut q = REQUESTS.lock().ok()?;
    let i = q.iter().position(|r| r.id == id)?;
    let ((veh, handle), at) = q[i].made?;
    let there = veh != 0 && alive(veh, handle);
    if there {
        let drawn = read::<usize>(veh + DRAWN).is_some_and(|p| p != 0);
        if at.elapsed() < if drawn { SETTLE } else { GIVE_UP } {
            return None;
        }
    }
    q.swap_remove(i);
    if !there && veh != 0 {
        note(format!(
            "request {id:#x}: the game took the car away again after {:.2} s",
            at.elapsed().as_secs_f32()
        ));
    }
    Some(if there { (veh, handle) } else { (0, 0) })
}

// ----- moving a vehicle -----

/// Puts the rotation rows into the record's and the body's matrices (the w
/// lanes, which hold the cell, stay).
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
pub unsafe fn set_rows(veh: usize, rows: &car::Rows) {
    let body = car::body(&am_memscan::SelfProcess, veh);
    // SAFETY: the caller's promise; three rows of 4 floats in each matrix.
    unsafe {
        for (i, row) in rows.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                ((veh + car::MATRIX + i * 16 + j * 4) as *mut f32).write_volatile(*v);
                if let Some(b) = body {
                    ((b + i * 16 + j * 4) as *mut f32).write_volatile(*v);
                }
            }
        }
    }
}

/// The game's velocity setters, checked in the code of build b99f876b:
/// * Native 0x91692e90e3664484 (handler 0x3c14f10, SET_ENTITY_VELOCITY)
///   goes 0x5daa7e0: the entity of the script handle (0x7ba630), its
///   physical component by the entity's handle ([`PHYSICAL_OF`]), then
///   [`SET_VELOCITY`]`(component, &[x, y, z, 0])`.
/// * Native 0x6c024422f1cac1ea (handler 0x3c12e90) does the same through
///   0x5daab90 with [`SET_SPIN`]: the angular velocity.
/// * The component's +8 is the entity (low 4 bits are marks). When the
///   entity's physics instance (+0x38) is in the world (+0x10 not 0), the
///   setter passes the velocity to 0x1e49d0, which first wakes the instance
///   with [`ACTIVATE`]`(instance, `[`ACTIVATE_WHY`]`)`: that returns the
///   live body's collider (instance +0x20), and 0 when the wake is refused
///   or only queued, in which case the velocity is dropped. The setter then
///   calls the component's own setter (its class +0x148; +0x150 for spin).
const PHYSICAL_OF: usize = 0x050b_b780;
const SET_VELOCITY: usize = 0x001e_3b80;
const SET_SPIN: usize = 0x016f_f9f0;
const ACTIVATE: usize = 0x053f_8750;
/// The static reason block the game's own velocity change wakes with.
const ACTIVATE_WHY: usize = 0x0ab4_40c8;

/// A vector as the setters read it (aligned loads).
#[repr(C, align(16))]
struct Vec4([f32; 4]);

/// What became of a velocity given to a car.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    /// Woken, and its velocity and spin set.
    Fed,
    /// The game refused to wake it, or queued the wake for later.
    Refused,
    /// It has no physical component or is not in the physics world.
    NoBody,
    /// Asleep where it should stand: left alone.
    Rest,
}

/// Wakes a car's physics body as the game does before a velocity change,
/// then gives it a velocity and spin through the game's setters, so its
/// own physics moves it: it collides, and its wheels roll on the ground.
///
/// # Safety
/// `veh` is a live vehicle with handle `handle`, on the main thread.
pub unsafe fn feed(veh: usize, handle: u32, vel: [f32; 3], spin: [f32; 3]) -> Feed {
    let image = IMAGE.load(Ordering::Acquire);
    let Some(inst) = read::<usize>(veh + car::PHYSICS).filter(|&i| i != 0) else {
        return Feed::NoBody;
    };
    if read::<u32>(inst + INSTANCE_LEVEL).is_none_or(|l| l == 0) {
        return Feed::NoBody;
    }
    let finite = |v: [f32; 3]| v.map(|x| if x.is_finite() { x } else { 0.0 });
    let (vel, spin) = (finite(vel), finite(spin));
    // SAFETY: the game's own functions as its natives call them, on a live
    // car (the caller's promise); the component is checked to be this car's.
    unsafe {
        let of: extern "C" fn(u32) -> usize = std::mem::transmute(image + PHYSICAL_OF);
        let comp = of(handle);
        if comp == 0 || read::<usize>(comp + 8).is_none_or(|e| e & !0xf != veh) {
            return Feed::NoBody;
        }
        let wake: extern "C" fn(usize, usize) -> usize = std::mem::transmute(image + ACTIVATE);
        if wake(inst, image + ACTIVATE_WHY) == 0 {
            return Feed::Refused;
        }
        let set: extern "C" fn(usize, *const Vec4) = std::mem::transmute(image + SET_VELOCITY);
        set(comp, &Vec4([vel[0], vel[1], vel[2], 0.0]));
        let set: extern "C" fn(usize, *const Vec4) = std::mem::transmute(image + SET_SPIN);
        set(comp, &Vec4([spin[0], spin[1], spin[2], 0.0]));
    }
    Feed::Fed
}

/// The game's vehicle part (component slot 0xc) by the car's handle:
/// `fn(handle) -> part`, 0 when the handle is not a vehicle's (the type
/// bits 0x3e0000 must be 0x40000).
const VEHICLE_PART: usize = 0x04ec_2d10;
/// Thought to be the front wheels' angle (f32, radians, positive left) in
/// that part, but probably not: nothing in the code proves it, and in the
/// game (#181's test) it jumped between -0.76 and +0.76 on parked cars with
/// nobody in them. So nothing is written there unless asked for.
const PART_STEER: usize = 0x148;

/// Whether remote cars' front wheels are turned through [`PART_STEER`]:
/// off unless `AMERICANM_CAR_STEER=1`.
fn steering() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("AMERICANM_CAR_STEER").is_ok_and(|v| v.trim() == "1"))
}

/// Where a car's front-wheel angle is, and what it is now.
///
/// # Safety
/// `handle` is a live vehicle's, on the main thread.
unsafe fn wheel_angle(handle: u32) -> Option<(usize, f32)> {
    let image = IMAGE.load(Ordering::Acquire);
    // SAFETY: the game's own lookup; it checks the handle's type itself.
    let part = unsafe {
        let of: extern "C" fn(u32) -> usize = std::mem::transmute(image + VEHICLE_PART);
        of(handle)
    };
    if part < 0x1_0000 {
        return None;
    }
    let at = part + PART_STEER;
    Some((at, read::<f32>(at)?))
}

/// Turns a car's front wheels to `angle` radians.
///
/// # Safety
/// `handle` is a live vehicle's, on the main thread.
unsafe fn set_steer(handle: u32, angle: f32) -> bool {
    if !steering() || !angle.is_finite() {
        return false;
    }
    // SAFETY: the caller's promise.
    let Some((at, _)) = (unsafe { wheel_angle(handle) }) else {
        return false;
    };
    // SAFETY: a float of the live part, just read.
    unsafe { (at as *mut f32).write_volatile(angle) };
    true
}

/// Sets a car's linear and angular velocity: through the game's setters,
/// else straight into its body when it has one.
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
pub unsafe fn set_velocity(veh: usize, vel: [f32; 3], spin: [f32; 3]) -> bool {
    if let Some(handle) = read::<u32>(veh + HANDLE)
        // SAFETY: the caller's promise.
        && unsafe { feed(veh, handle, vel, spin) } == Feed::Fed
    {
        return true;
    }
    // SAFETY: the caller's promise.
    unsafe { write_velocity(veh, vel, spin) }
}

/// Writes the velocity straight into the body (none: `false`).
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
unsafe fn write_velocity(veh: usize, vel: [f32; 3], spin: [f32; 3]) -> bool {
    let Some(b) = car::body(&am_memscan::SelfProcess, veh) else {
        return false;
    };
    // SAFETY: the caller's promise; the body's velocity vectors.
    unsafe {
        for i in 0..3 {
            ((b + car::BODY_VELOCITY + i * 4) as *mut f32).write_volatile(vel[i]);
            ((b + car::BODY_SPIN + i * 4) as *mut f32).write_volatile(spin[i]);
        }
    }
    true
}

/// The title's wake: gives a physics instance a live body at once,
/// `fn(instance, options)`. The three option bytes set marks on the new body;
/// 0 sets none.
const WAKE: usize = 0x050a_04c0;
/// The instance's shape in the world (0 while it is not in it), without
/// which the title never wakes it.
const INSTANCE_LEVEL: usize = 0x10;

/// Gives a sleeping car a live physics body (one that stands still, or was
/// teleported, has none).
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
unsafe fn wake(veh: usize) {
    let image = IMAGE.load(Ordering::Acquire);
    let Some(inst) = read::<usize>(veh + car::PHYSICS).filter(|&i| i != 0) else {
        return;
    };
    if read::<u32>(inst + INSTANCE_LEVEL).is_none_or(|l| l == 0)
        || car::body(&am_memscan::SelfProcess, veh).is_some()
    {
        return;
    }
    // SAFETY: the title's own function, with the checks it makes itself; the
    // car is live (the caller's promise).
    unsafe {
        let call: extern "C" fn(usize, *const u8) = std::mem::transmute(image + WAKE);
        call(inst, [0u8; 4].as_ptr());
    }
}

/// Waking a shown car.
#[derive(Default)]
pub struct Wakes {
    /// When it was last asked, and how often without effect.
    at: Option<std::time::Instant>,
    failed: u32,
}

/// How long the title gets to wake a car, and how often it is tried before
/// the car is placed every frame instead.
const WAKE_TIME: std::time::Duration = std::time::Duration::from_millis(150);
const WAKE_TRIES: u32 = 5;

/// Moves a vehicle towards a network state the way the game moves a car
/// itself: its body is kept awake and given a velocity and spin that carry
/// it along its owner's motion and close the gap, so it collides and its
/// wheels roll. It is teleported only when far off (or turned far off). A
/// sleeping car is left alone while it should stand where it is. When the
/// game will not take the velocity, the car is placed (rotation set
/// outright) and woken as before.
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn follow(
    veh: usize,
    handle: u32,
    want: [f32; 3],
    vel: [f32; 3],
    rows: &car::Rows,
    turn: [f32; 3],
    wakes: &mut Wakes,
    teleport: &dyn Fn(usize, [f32; 3]),
) -> Option<Step> {
    let here = car::read(&am_memscan::SelfProcess, veh)?;
    let gap = car::dist(here.pos, want);
    let mut step = Step {
        gap,
        feed: Feed::Rest,
        snap: None,
        here: (here.pos, here.rows),
        after: (here.pos, here.rows),
        sent: ([0.0; 3], [0.0; 3]),
        woke: false,
    };
    let asleep = car::physics(&am_memscan::SelfProcess, veh) == Some(car::Physics::Asleep);
    if asleep && car::resting(gap, vel, &here.rows, rows) {
        return Some(step);
    }
    // SAFETY: the caller's promise.
    unsafe {
        let d = car::drive((here.pos, &here.rows), (want, rows), vel, turn);
        step.snap = d.snap;
        step.sent = (d.vel, d.spin);
        if d.snap.is_some() {
            set_rows(veh, rows);
            teleport(veh, want);
            step.after = (want, *rows);
        }
        // The velocity wake below makes the instance active but gives it no
        // full body (instance +0x28): run 8 showed such a car keeping only
        // about 40% of its velocity, as a bare box sliding on the ground.
        // The title's own wake gives it the body; asked again while it has
        // none, at most every WAKE_TIME (it may take a few frames).
        if car::body(&am_memscan::SelfProcess, veh).is_none()
            && wakes.at.is_none_or(|t| t.elapsed() >= WAKE_TIME)
        {
            wakes.at = Some(std::time::Instant::now());
            wake(veh);
            step.woke = true;
        }
        step.feed = feed(veh, handle, d.vel, d.spin);
        if step.feed == Feed::Fed {
            wakes.failed = 0;
            return Some(step);
        }
        // Placed above: no gap left.
        let (left, at) = if d.snap.is_some() {
            (0.0, want)
        } else {
            (gap, here.pos)
        };
        follow_placed(veh, left, want, vel, rows, wakes, teleport, at);
        step.after = (want, *rows);
        Some(step)
    }
}

/// This frame of a shown car, for its status line: where the game had it
/// against its state, before anything was done, and what was done.
fn now_line(d: &Step, want: [f32; 3]) -> String {
    let (flat, height) = car::gaps(d.here.0, want);
    format!(
        "now at {:?}, {:.1} m from its state ({flat:.1} m flat, {height:+.1} m in height) {}",
        d.here.0,
        d.gap,
        match (d.snap, d.feed) {
            (Some(why), f) => format!("so put there ({why:?}), then {f:?}"),
            (None, f) => format!("{f:?}"),
        }
    )
}

/// Every vehicle in the pool within 30 m of `at` but `except`: record,
/// model, where and its physics, to tell which car is which on screen.
fn nearby(image: usize, at: [f32; 3], except: usize) -> String {
    let mem = &am_memscan::SelfProcess;
    let near: Vec<String> = live(image)
        .into_iter()
        .filter(|(v, _)| *v != except)
        .filter_map(|(v, _)| {
            let c = car::read(mem, v)?;
            (car::dist(c.pos, at) < 30.0).then(|| {
                format!(
                    "{v:#x} model {:08x} at [{:.1}, {:.1}, {:.1}] {:?}{}",
                    c.model,
                    c.pos[0],
                    c.pos[1],
                    c.pos[2],
                    car::physics(mem, v),
                    if car::body(mem, v).is_some() {
                        " full body"
                    } else {
                        ""
                    }
                )
            })
        })
        .collect();
    if near.is_empty() {
        "none".into()
    } else {
        near.join("; ")
    }
}

/// A shown car's last few seconds, for its status line.
fn window_line(w: &car::Window) -> String {
    let rates = match w.rates() {
        Some(([speed, turn], [sent_speed, sent_turn])) => format!(
            "the game moved it at {speed:.1} m/s and {turn:+.2} rad/s, given {sent_speed:.1} m/s and {sent_turn:+.2} rad/s"
        ),
        None => "no motion measured".into(),
    };
    format!(
        "{} frames: velocity taken {}, full body asked {}, put in place {} far + {} turned (largest gap {:.1} m), {rates} (frames after a snap left out)",
        w.frames, w.fed, w.woke, w.far, w.turned, w.worst
    )
}

/// What [`follow`] did to a car this frame.
pub struct Step {
    /// How far (m) it was from where it should be, before anything was done.
    pub gap: f32,
    pub feed: Feed,
    /// Whether, and why, it was put in place first.
    pub snap: Option<car::Snap>,
    /// Where the game had it, and where it was left.
    pub here: ([f32; 3], car::Rows),
    pub after: ([f32; 3], car::Rows),
    /// The velocity and spin given.
    pub sent: ([f32; 3], [f32; 3]),
    /// Whether the title was asked for its full body.
    pub woke: bool,
}

/// [`follow`] for a car the game will not give a velocity: placed and
/// woken, the rotation set outright.
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
#[allow(clippy::too_many_arguments)]
unsafe fn follow_placed(
    veh: usize,
    gap: f32,
    want: [f32; 3],
    vel: [f32; 3],
    rows: &car::Rows,
    wakes: &mut Wakes,
    teleport: &dyn Fn(usize, [f32; 3]),
    here: [f32; 3],
) {
    // SAFETY: the caller's promise.
    unsafe {
        if car::body(&am_memscan::SelfProcess, veh).is_none() {
            if wakes.failed < WAKE_TRIES {
                // A teleport in between would undo it.
                if wakes.at.is_some_and(|t| t.elapsed() < WAKE_TIME) {
                    return;
                }
                wakes.at = Some(std::time::Instant::now());
                wakes.failed += 1;
            }
            set_rows(veh, rows);
            teleport(veh, want);
            wake(veh);
        } else if gap > car::SNAP {
            teleport(veh, want);
            wake(veh);
        } else {
            wakes.failed = 0;
            write_velocity(veh, car::follow(want, here, vel), [0.0; 3]);
        }
        set_rows(veh, rows);
    }
}

// ----- networked cars -----

use am_protocol::{EntityId, EntityKind, PlayerId};

/// Another player's car shown in the local game.
struct Shown {
    record: usize,
    handle: u32,
    /// The player who simulates it (its driver, when one sits in it).
    owner: Option<PlayerId>,
    /// The newest state's sequence number, and when it was first seen.
    seq: u32,
    at: std::time::Instant,
    wakes: Wakes,
    /// Where its network state puts it now; a crash can shove the car
    /// itself away for a while.
    want: [f32; 3],
    /// The newest state's rotation, and how fast the car turns (rad/s,
    /// world) from the states before.
    rows: car::Rows,
    turn: [f32; 3],
    /// What it did since the last status line, and when the last frame was.
    window: car::Window,
    frame: std::time::Instant,
}

impl Shown {
    fn new(record: usize, handle: u32, owner: Option<PlayerId>, seq: u32, want: [f32; 3]) -> Self {
        let rows =
            car::read(&am_memscan::SelfProcess, record).map_or(car::rows([0.0; 3]), |c| c.rows);
        Shown {
            record,
            handle,
            owner,
            seq,
            at: std::time::Instant::now(),
            wakes: Wakes::default(),
            want,
            rows,
            turn: [0.0; 3],
            window: car::Window::default(),
            frame: std::time::Instant::now(),
        }
    }

    /// A network state came: how fast the car turns, from the one before.
    fn state(&mut self, seq: u32, rows: car::Rows, now: std::time::Instant) {
        if seq == self.seq {
            return;
        }
        let dt = now.duration_since(self.at).as_secs_f32();
        let w = car::turn_rate(&self.rows, &rows, dt);
        // Half of the new one: the states come unevenly.
        self.turn = std::array::from_fn(|i| 0.5 * (self.turn[i] + w[i]));
        self.seq = seq;
        self.at = now;
        self.rows = rows;
    }
}

#[derive(Default)]
struct Net {
    mirror: Option<(crate::scripts::SharedMirror, PlayerId)>,
    /// The local player's own cars as server entities.
    own: car::Own,
    shown: std::collections::HashMap<EntityId, Shown>,
    /// Cars no longer needed, kept far below the map to be used again.
    spare: Vec<(usize, u32)>,
    /// Cars asked for and not made yet: the request's id and when.
    waiting: std::collections::HashMap<EntityId, (u32, std::time::Instant)>,
    /// Requests whose entity went away meanwhile: the car becomes a spare.
    orphans: Vec<u32>,
    /// Our cars a server script moved (`MoveEntity`), to be put there.
    moves: Vec<(EntityId, [f32; 3])>,
    /// Creations tried per entity (one that keeps failing is let be).
    tries: std::collections::HashMap<EntityId, u32>,
    last_status: Option<std::time::Instant>,
    /// Our cars with nobody at the wheel, as last update.
    empty: std::collections::HashMap<EntityId, Empty>,
}

static NET: Mutex<Option<Net>> = Mutex::new(None);

fn net<R>(f: impl FnOnce(&mut Net) -> R) -> R {
    let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Net::default))
}

/// A server script moved a car we simulate: it is put there on the next
/// frame (and so is anyone in it).
pub fn move_own(id: EntityId, pos: [f32; 3]) {
    net(|n| n.moves.push((id, pos)));
}

/// Other players' cars shown here: (the player who drives them, game handle).
pub fn shown_handles() -> Vec<(Option<PlayerId>, u32)> {
    net(|n| n.shown.values().map(|s| (s.owner, s.handle)).collect())
}

/// Vehicle models in the model pool (the title loads and drops them with
/// parts of the map, so the list is read again when one is missing).
#[derive(Default)]
struct Models {
    /// Name hash -> index.
    known: std::collections::HashMap<u32, u32>,
    /// When the list was last read.
    read: Option<std::time::Instant>,
    reading: bool,
}

static MODELS: Mutex<Option<Models>> = Mutex::new(None);
/// How old the list may be to say that a model is not there.
const MODELS_FRESH: std::time::Duration = std::time::Duration::from_secs(10);

enum Model {
    Index(u32),
    /// Not in this game, or not in the pool now.
    Missing,
    /// The list is being read (off the main thread): ask again.
    Wait,
}

fn model(image: usize, hash: u32) -> Model {
    let mut g = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(Models::default);
    if let Some(i) = m.known.get(&hash) {
        if crate::remote::model_at(image, *i) == Some(hash) {
            return Model::Index(*i);
        }
        m.known.remove(&hash);
    }
    if m.reading {
        return Model::Wait;
    }
    if m.read.is_some_and(|t| t.elapsed() < MODELS_FRESH) {
        return Model::Missing;
    }
    m.reading = std::thread::Builder::new()
        .name("americanm-vehicle-models".into())
        .spawn(move || {
            let known: std::collections::HashMap<u32, u32> = crate::remote::model_census(image)
                .into_iter()
                .filter(|(_, t, _)| *t == crate::remote::MODEL_TYPE_VEHICLE)
                .map(|(h, _, i)| (h, i))
                .collect();
            if let Some(m) = MODELS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.known = known;
                m.read = Some(std::time::Instant::now());
                m.reading = false;
            }
        })
        .is_ok();
    Model::Wait
}

/// The model most cars around have: for one this game does not have.
fn common_model() -> Option<u32> {
    let mut counts = std::collections::HashMap::new();
    for (v, _) in live(IMAGE.load(Ordering::Acquire)) {
        if let Some(c) = car::read(&am_memscan::SelfProcess, v) {
            *counts.entry(c.model).or_insert(0) += 1;
        }
    }
    counts.into_iter().max_by_key(|(_, c)| *c).map(|(m, _)| m)
}

/// A session starts (`Some`: the server's entities and the local player's
/// id) or ends (`None`: every car shown goes).
pub fn set_session(mirror: Option<(crate::scripts::SharedMirror, PlayerId)>) {
    net(|n| {
        n.mirror = mirror;
        n.own.clear();
        n.tries.clear();
    });
}

/// One sync step for the local player's cars (any thread): what to send.
pub fn own_step(image: usize) -> Vec<car::Action> {
    let mem = &am_memscan::SelfProcess;
    let driven = crate::game_state::driven_vehicle(mem, image).and_then(|v| {
        let handle = read::<u32>(v + HANDLE)?;
        Some(((v, handle), car::read(mem, v)?))
    });
    net(|n| {
        let shown: Vec<usize> = n.shown.values().map(|s| s.record).collect();
        n.own.step(
            driven,
            |(v, h)| alive(v, h).then(|| car::read(mem, v)).flatten(),
            |v| shown.contains(&v),
        )
    })
}

/// The server's answer to a car registration; `false`: the car is gone
/// already (delete it on the server).
pub fn accepted(token: u32, id: EntityId) -> bool {
    net(|n| n.own.accepted(token, id))
}

/// An entity's owner changed: a car of ours another player now simulates
/// is shown from their states; one we showed that is ours now is sent.
pub fn owner_changed(id: EntityId, mine: bool) {
    net(|n| {
        if mine {
            if let Some(s) = n.shown.remove(&id) {
                n.own.adopt((s.record, s.handle), id);
            }
        } else if let Some(record) = n.own.record_of(id) {
            let handle = read::<u32>(record + HANDLE).unwrap_or(0);
            n.own.lost(id);
            let want = car::read(&am_memscan::SelfProcess, record).map_or([0.0; 3], |c| c.pos);
            n.shown
                .insert(id, Shown::new(record, handle, None, 0, want));
        }
    });
}

/// The server removed an entity (deleted, or out of scope).
pub fn removed(id: EntityId) {
    net(|n| n.own.lost(id));
}

/// Cars shown for others, and of ours registered.
pub fn summary() -> String {
    net(|n| {
        format!(
            "{} cars of others shown, {} of ours sent",
            n.shown.len(),
            n.own.ids().len()
        )
    })
}

/// How near (m) another player's car has to be to be made here.
const NEAR: f32 = 250.0;
const MAX_TRIES: u32 = 3;
/// How long the title may take to load and make a car.
const WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Where unused cars are kept.
const AWAY: [f32; 3] = [0.0, 0.0, -500.0];

/// On the game's main thread, every update: makes, moves and hides other
/// players' cars to match the server's entities.
pub fn tick(image: usize, settled: bool, teleport: &dyn Fn(usize, [f32; 3])) {
    let mem = &am_memscan::SelfProcess;
    let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
    let n = g.get_or_insert_with(Net::default);
    for (id, pos) in std::mem::take(&mut n.moves) {
        if let Some((record, handle)) = n.own.key_of(id)
            && alive(record, handle)
        {
            teleport(record, pos);
            // SAFETY: a live car of ours, on the main thread.
            unsafe { wake(record) };
            note(format!("car {id} moved by the server to {pos:?}"));
        }
    }
    // Every car the server has in our scope but those our game made (a
    // script's car we own is made here, then simulated by us).
    let mut owners = std::collections::HashMap::new();
    let wanted: Vec<(EntityId, u32, am_protocol::EntityState, bool)> = match &n.mirror {
        Some((m, me)) => {
            let m = m.lock().unwrap_or_else(|e| e.into_inner());
            m.all(Some(EntityKind::Vehicle))
                .into_iter()
                .filter_map(|id| {
                    let e = m.get(id)?;
                    owners.insert(id, e.owner);
                    Some((id, e.model, e.state, e.owner == Some(*me)))
                })
                .collect()
        }
        None => Vec::new(),
    };
    if wanted.is_empty() && n.shown.is_empty() && n.waiting.is_empty() && n.orphans.is_empty() {
        return;
    }
    let now = std::time::Instant::now();
    let here = crate::player::read(mem, image, &crate::player::B99F876B).map(|r| r.pos);
    let own_ids = n.own.ids();
    // Gone from the server (or from our scope): put away.
    let gone: Vec<EntityId> = n
        .shown
        .keys()
        .filter(|id| !wanted.iter().any(|(w, _, _, _)| w == *id))
        .copied()
        .collect();
    for id in gone {
        if let Some(s) = n.shown.remove(&id) {
            if alive(s.record, s.handle) {
                teleport(s.record, AWAY);
                n.spare.push((s.record, s.handle));
            }
            note(format!("car {id} gone"));
        }
    }
    let orphans = &mut n.orphans;
    n.waiting.retain(|id, (ask, _)| {
        let keep = wanted.iter().any(|(w, _, _, _)| w == id);
        if !keep {
            orphans.push(*ask);
        }
        keep
    });
    let spare = &mut n.spare;
    n.orphans.retain(|ask| match made(*ask) {
        Some((v, h)) => {
            if v != 0 {
                teleport(v, AWAY);
                spare.push((v, h));
            }
            false
        }
        None => true,
    });
    n.spare.retain(|(v, h)| alive(*v, *h));
    let status = n
        .last_status
        .is_none_or(|t| now.duration_since(t).as_secs() >= 3);
    if status {
        n.last_status = Some(now);
    }
    for (id, model, state, mine) in wanted {
        if own_ids.contains(&id) {
            if let Some(v) = n.own.record_of(id) {
                hold_if_driverless(image, id, v, &mut n.empty, teleport);
                if status
                    && let Some(h) = read::<u32>(v + HANDLE)
                    && alive(v, h)
                {
                    // SAFETY: a live car of ours, on the main thread.
                    let wheels = unsafe { wheel_angle(h) }.map(|(_, a)| a);
                    note(format!(
                        "own car {id}: at {:?}, physics {:?}, +0x148 of its part {wheels:?}",
                        car::read(mem, v).map(|c| c.pos),
                        car::physics(mem, v),
                    ));
                }
            }
            continue;
        }
        let rows = car::rows(state.rot);
        match n.shown.get_mut(&id) {
            Some(s) if alive(s.record, s.handle) => {
                s.owner = owners.get(&id).copied().flatten();
                s.state(state.seq, rows, now);
                let age = now.duration_since(s.at).as_secs_f32();
                let want = car::reckon(&state, age);
                // No states for a while: it stops where it was carried to.
                let (vel, turn) = if age < car::CARRY {
                    (state.vel, s.turn)
                } else {
                    ([0.0; 3], [0.0; 3])
                };
                s.want = want;
                // SAFETY: a live vehicle we show, on the main thread.
                let done = unsafe {
                    follow(
                        s.record,
                        s.handle,
                        want,
                        vel,
                        &rows,
                        turn,
                        &mut s.wakes,
                        teleport,
                    )
                };
                let dt = now.duration_since(s.frame).as_secs_f32();
                s.frame = now;
                if let Some(d) = &done {
                    s.window.frame(
                        d.here,
                        d.after,
                        dt,
                        d.gap,
                        d.snap,
                        matches!(d.feed, Feed::Fed | Feed::Rest),
                        d.sent,
                    );
                    s.window.woke += u32::from(d.woke);
                }
                let wheels = car::steer(vel, &rows, turn)
                    // SAFETY: as above.
                    .map(|a| (a, unsafe { set_steer(s.handle, a) }));
                if status {
                    note(format!(
                        "car {id} (record {:#x}, handle {:#x}): {}; {}; physics {:?}, full body {}; turning {:.2} rad/s by its states; wheels {}; other cars within 30 m: {}",
                        s.record,
                        s.handle,
                        match &done {
                            Some(d) => now_line(d, want),
                            None => "not read".into(),
                        },
                        window_line(&s.window),
                        car::physics(mem, s.record),
                        if car::body(mem, s.record).is_some() {
                            "yes"
                        } else {
                            "no"
                        },
                        s.turn[2],
                        match wheels {
                            Some((a, true)) => format!("at {a:+.2} rad"),
                            Some((a, false)) => format!("would be {a:+.2} rad (not written)"),
                            None => "left".into(),
                        },
                        nearby(image, want, s.record),
                    ));
                    s.window.reset();
                }
            }
            Some(_) => {
                // The title took it away: made again.
                n.shown.remove(&id);
                note(format!("car {id} was removed by the game"));
            }
            None => {
                let near = here.is_some_and(|h| car::dist(h, state.pos) < NEAR);
                let tries = n.tries.entry(id).or_insert(0);
                let got = match n.waiting.get(&id).copied() {
                    // Asked for: there yet?
                    Some((ask, since)) => match made(ask) {
                        Some(v) => {
                            n.waiting.remove(&id);
                            v
                        }
                        None => {
                            if now.duration_since(since) > WAIT {
                                n.waiting.remove(&id);
                                n.orphans.push(ask);
                                note(format!("car {id}: the game did not make it"));
                            }
                            continue;
                        }
                    },
                    None => {
                        if !settled || !near || *tries >= MAX_TRIES {
                            continue;
                        }
                        // A spare car of that model is used again.
                        match n
                            .spare
                            .iter()
                            .position(|(v, _)| car::read(mem, *v).is_some_and(|c| c.model == model))
                        {
                            Some(i) => n.spare.remove(i),
                            None => {
                                let index = match self::model(image, model) {
                                    Model::Index(i) => i,
                                    Model::Wait => continue,
                                    Model::Missing => {
                                        let other = common_model().map(|m| self::model(image, m));
                                        let Some(Model::Index(i)) = other else {
                                            continue;
                                        };
                                        note(format!(
                                            "car {id}: no model {model:08x} here; shown as another"
                                        ));
                                        i
                                    }
                                };
                                *tries += 1;
                                // SAFETY: main thread, world settled.
                                match unsafe { request(image, index, state.pos, rows, mine) } {
                                    Some(ask) => {
                                        n.waiting.insert(id, (ask, now));
                                    }
                                    None => note(format!("car {id}: refused by the game")),
                                }
                                continue;
                            }
                        }
                    }
                };
                let (record, handle) = got;
                if record == 0 {
                    note(format!("car {id}: not made"));
                    continue;
                }
                note(format!("car {id}: model {model:08x} -> {record:#x}"));
                // A teleport puts the car's body to sleep: only when needed (a
                // car used again; a new one was asked for there).
                let there = car::read(mem, record).map(|c| car::dist(c.pos, state.pos));
                if there.is_none_or(|d| d > car::SNAP) {
                    teleport(record, state.pos);
                }
                if mine {
                    n.own.adopt((record, handle), id);
                } else {
                    let owner = owners.get(&id).copied().flatten();
                    n.shown
                        .insert(id, Shown::new(record, handle, owner, state.seq, state.pos));
                }
            }
        }
    }
    let at = n
        .shown
        .values()
        .filter(|s| alive(s.record, s.handle))
        .filter_map(|s| {
            Some(ShownAt {
                pos: car::read(mem, s.record)?.pos,
                want: s.want,
                car: (s.record, s.handle),
                owner: s.owner?,
            })
        })
        .collect();
    if let Ok(mut s) = SHOWN_AT.lock() {
        *s = at;
    }
}

/// The title sometimes drives a car of ours off along the road by itself,
/// with nobody in it (one put down on a traffic lane, at random). It then
/// moves the car without a physics body; a body-less car otherwise only
/// falls (or stands asleep). Such a car is put back where it stood and
/// woken; one with a body that speeds up with nobody at the wheel is
/// stopped (pushed or hit, it only slows down).
fn hold_if_driverless(
    image: usize,
    id: EntityId,
    veh: usize,
    empty: &mut std::collections::HashMap<EntityId, Empty>,
    teleport: &dyn Fn(usize, [f32; 3]),
) {
    let mem = &am_memscan::SelfProcess;
    let handle = read::<u32>(veh + HANDLE).unwrap_or(0);
    let driven = crate::game_state::driver_of(mem, image, veh).is_some();
    let Some(c) = car::read(mem, veh).filter(|_| !driven && alive(veh, handle)) else {
        empty.remove(&id);
        return;
    };
    let body = car::body(mem, veh).is_some();
    let speed = c.vel[0].hypot(c.vel[1]);
    let last = empty.get(&id).copied();
    let mut now = Empty {
        rest: c.pos,
        rows: c.rows,
        speed,
    };
    let why = match last {
        // Without a body only falling is its own doing.
        Some(l) if !body => {
            now.rest = [l.rest[0], l.rest[1], c.pos[2]];
            now.rows = l.rows;
            if (c.pos[0] - l.rest[0]).hypot(c.pos[1] - l.rest[1]) > DRIVEN_OFF {
                teleport(veh, now.rest);
                // SAFETY: a live vehicle of ours, on the main thread.
                unsafe {
                    set_rows(veh, &l.rows);
                    wake(veh);
                }
                Some("moved with nobody in it; put back")
            } else {
                None
            }
        }
        Some(l) if speeds_up_alone(Some(l.speed), speed) => {
            // SAFETY: as above.
            unsafe { set_velocity(veh, [0.0, 0.0, c.vel[2]], [0.0; 3]) };
            now.speed = 0.0;
            Some("sped up with nobody in it; stopped")
        }
        Some(_) => None,
        // First seen: woken, so that it falls onto the ground (the title
        // sometimes leaves a new car hanging where it was put).
        None => {
            // SAFETY: as above.
            unsafe { wake(veh) };
            None
        }
    };
    empty.insert(id, now);
    if let Some(why) = why {
        static TOLD: Mutex<Vec<(EntityId, &str)>> = Mutex::new(Vec::new());
        let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
        if !told.contains(&(id, why)) {
            told.push((id, why));
            note(format!("car {id}: {why}"));
        }
    }
}

/// How far (m, flat) a car of ours with no body may get from where it
/// stood before it is put back.
const DRIVEN_OFF: f32 = 0.15;

/// A car of ours with nobody at the wheel, last update.
#[derive(Clone, Copy)]
struct Empty {
    /// Where it stands (with a body: where it is).
    rest: [f32; 3],
    rows: car::Rows,
    /// m/s, flat.
    speed: f32,
}

/// Faster than walking and faster than the update before.
fn speeds_up_alone(last: Option<f32>, now: f32) -> bool {
    now > 1.0 && last.is_some_and(|l| now > l + 0.01)
}

/// A car's record and handle.
pub type Car = (usize, u32);

/// One car shown for others this frame.
struct ShownAt {
    /// Where the game has it.
    pos: [f32; 3],
    /// Where its network state puts it.
    want: [f32; 3],
    car: Car,
    owner: PlayerId,
}

/// The cars shown for others this frame.
static SHOWN_AT: Mutex<Vec<ShownAt>> = Mutex::new(Vec::new());

/// Where the game has a car we show.
pub fn shown_pos(car: Car) -> Option<[f32; 3]> {
    let s = SHOWN_AT.lock().ok()?;
    s.iter().find(|c| c.car == car).map(|c| c.pos)
}

/// The car shown for others that `player`, at `pos`, drives: one they
/// simulate whose network state is within `reach` m of them. By the state,
/// not where the game has the car: a crash can shove the shown car away
/// from its driver for a while.
pub fn driven_by(player: PlayerId, pos: [f32; 3], reach: f32) -> Option<Car> {
    let flat = |c: &[f32; 3]| (c[0] - pos[0]).hypot(c[1] - pos[1]);
    let s = SHOWN_AT.lock().ok()?;
    s.iter()
        .filter(|c| {
            c.owner == player
                && flat(&c.want) < reach
                && (c.want[2] - pos[2]).abs() < reach
                && alive(c.car.0, c.car.1)
        })
        .min_by(|a, b| flat(&a.want).total_cmp(&flat(&b.want)))
        .map(|c| c.car)
}

/// The title's "put this character in that seat" (it takes them out of
/// another car first): `fn(&{character, car, seat})`.
const SEAT: usize = 0x046f_3d00;
/// A character's record of the car it is in, by handle (0: none).
const IN_CAR: usize = 0x04dd_7540;
/// Takes a character out of its car, standing: `fn(in_car, flags)`.
const LEAVE: usize = 0x0078_d0c0;
/// The flags [`SEAT`] itself leaves another car with.
const LEAVE_FLAGS: u64 = 0x4_0000_0038;

/// Puts a character in the driver's seat of a car.
///
/// # Safety
/// `ped` is a live character and `car` a live vehicle, on the main thread.
pub unsafe fn seat(ped: usize, car: usize) {
    #[repr(C)]
    struct Into {
        ped: usize,
        car: usize,
        seat: u32,
    }
    let image = IMAGE.load(Ordering::Acquire);
    // SAFETY: the title's own function and argument (the caller's promise).
    unsafe {
        let call: extern "C" fn(*const Into) = std::mem::transmute(image + SEAT);
        call(&Into { ped, car, seat: 0 });
    }
}

/// Takes a character out of its car.
///
/// # Safety
/// `ped` is a live character, on the main thread.
pub unsafe fn unseat(ped: usize) {
    let image = IMAGE.load(Ordering::Acquire);
    let Some(handle) = read::<u32>(ped + HANDLE) else {
        return;
    };
    // SAFETY: the title's own functions (the caller's promise).
    unsafe {
        let get: extern "C" fn(u32) -> usize = std::mem::transmute(image + IN_CAR);
        let at = get(handle);
        if at != 0 {
            let leave: extern "C" fn(usize, u64) = std::mem::transmute(image + LEAVE);
            leave(at, LEAVE_FLAGS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::speeds_up_alone;

    #[test]
    fn only_an_empty_car_speeding_up_is_stopped() {
        assert!(speeds_up_alone(Some(2.0), 2.5));
        // Hit and slowing down, rolling slowly, or just seen.
        assert!(!speeds_up_alone(Some(6.0), 5.5));
        assert!(!speeds_up_alone(Some(0.5), 0.8));
        assert!(!speeds_up_alone(None, 4.0));
    }
}
