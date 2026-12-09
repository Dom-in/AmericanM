//! Vehicles in the local game (build b99f876b): the pool, making one, and
//! moving one to follow another player's car.
//!
//! Found on build b99f876b:
//! * The vehicle pool header is pointed at by the global at 0xabbe7d0
//!   (storage at +0, element size at +8, capacity at +0xc, per-slot flag
//!   words at +0x28, the in-use mask at +0x30). A record's handle is at
//!   +0x9c.
//! * The title makes the vehicles that arrive in its world from a creation
//!   block: at 0xc2fa66 it calls 0x2363cb0(block), which returns the
//!   vehicle, and then 0xa7e7e0(scene, vehicle, block, -1) to finish it
//!   (the scene is the global at 0x99aad30). In the block: the model
//!   index at +0x630 (low 24 bits; flags above), the rotation rows at
//!   +0x650, +0x660, +0x670 and the world position at +0x680.
//!
//! Making our own: a copy of a block the title used, with its lists
//! emptied (`template`), the model and place changed.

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
const FINISH: usize = 0x00a7_e7e0;
const SCENE: usize = 0x099a_ad30;
const BLOCK_LEN: usize = 0x800;
const BLOCK_MODEL: usize = 0x630;
const BLOCK_ROWS: usize = 0x650;
const BLOCK_POS: usize = 0x680;
/// Lists in the block (pointer, size, count words): emptied in a copy, as
/// the title's create takes their contents.
const BLOCK_LISTS: std::ops::Range<usize> = 0x130..0x150;

static IMAGE: AtomicUsize = AtomicUsize::new(0);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn note(s: String) {
    // Also straight to a file: an experiment can take the game down.
    if let Some(home) = std::env::var_os("AMERICANM_HOME") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(
            std::path::Path::new(&home)
                .join("logs")
                .join("vehicles.txt"),
        ) {
            let _ = writeln!(f, "{s}");
        }
    }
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
pub fn live(image: usize) -> Vec<(usize, u32)> {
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

/// Whether the record still is the vehicle with that handle.
pub fn alive(veh: usize, handle: u32) -> bool {
    read::<u8>(veh + ENTITY_TYPE) == Some(ENTITY_TYPE_VEHICLE)
        && read::<u32>(veh + HANDLE) == Some(handle)
}

// ----- the creation block template -----

#[repr(C, align(16))]
struct Block([u8; BLOCK_LEN]);

/// A copy of the first block the title used (lists emptied).
static TEMPLATE: Mutex<Option<Box<Block>>> = Mutex::new(None);
static SPAWNS: AtomicUsize = AtomicUsize::new(0);

extern "C" fn spawn_spy(block: usize) -> usize {
    let image = IMAGE.load(Ordering::Acquire);
    // SAFETY: the call the title was making, with its own argument.
    let made = unsafe {
        let original: extern "C" fn(usize) -> usize = std::mem::transmute(image + CREATE);
        original(block)
    };
    let n = SPAWNS.fetch_add(1, Ordering::Relaxed);
    if made != 0
        && let Ok(mut t) = TEMPLATE.lock()
        && t.is_none()
    {
        let mut b = Box::new(Block([0; BLOCK_LEN]));
        if am_memscan::SelfProcess.read(block, &mut b.0) {
            let ptrs: Vec<String> = (0..BLOCK_LEN / 8)
                .filter_map(|i| {
                    let v = u64::from_le_bytes(b.0[i * 8..i * 8 + 8].try_into().ok()?);
                    (v > 0x1_0000 && v >> 47 == 0 && v & 7 == 0 && read::<u8>(v as usize).is_some())
                        .then(|| format!("+{:#x}={v:#x}", i * 8))
                })
                .collect();
            b.0[BLOCK_LISTS].fill(0);
            note(format!(
                "spawn {n}: block {block:#x} -> {made:#x}; model word {:#x}; pointers {}",
                u32::from_le_bytes(
                    b.0[BLOCK_MODEL..BLOCK_MODEL + 4]
                        .try_into()
                        .unwrap_or([0; 4])
                ),
                ptrs.join(" ")
            ));
            *t = Some(b);
        }
    }
    made
}

/// Watches the title's vehicle creation for a block to copy. At start,
/// before the title runs.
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
        Ok(()) => "vehicles: creation watched".into(),
        Err(e) => format!("vehicles: creation not watched: {e:?}"),
    }
}

pub fn have_template() -> bool {
    TEMPLATE.lock().is_ok_and(|t| t.is_some())
}

/// Makes a vehicle of model `index` (the model pool's slot) at `pos` with
/// rotation `rows`, from the template. `finish`: also the title's finishing
/// step. On the game's main thread.
///
/// # Safety
/// Main thread, world running, the model loaded.
pub unsafe fn create(
    image: usize,
    index: Option<u32>,
    pos: [f32; 3],
    rows: car::Rows,
    finish: bool,
) -> usize {
    let Some(mut b) = TEMPLATE
        .lock()
        .ok()
        .and_then(|t| t.as_ref().map(|t| Box::new(Block(t.0))))
    else {
        return 0;
    };
    if let Some(index) = index {
        let w = u32::from_le_bytes(
            b.0[BLOCK_MODEL..BLOCK_MODEL + 4]
                .try_into()
                .unwrap_or([0; 4]),
        );
        let w = (w & 0xff00_0000) | (index & 0x00ff_ffff);
        b.0[BLOCK_MODEL..BLOCK_MODEL + 4].copy_from_slice(&w.to_le_bytes());
    }
    for (i, row) in rows.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            let at = BLOCK_ROWS + i * 16 + j * 4;
            b.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    for (j, v) in pos.iter().enumerate() {
        let at = BLOCK_POS + j * 4;
        b.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    let at = b.0.as_mut_ptr() as usize;
    // SAFETY: the title's own create and finish, with a block shaped like
    // the ones it uses (the caller's promise covers the rest).
    unsafe {
        let make: extern "C" fn(usize) -> usize = std::mem::transmute(image + CREATE);
        let veh = make(at);
        let scene = read::<usize>(image + SCENE).unwrap_or(0);
        if veh != 0 && finish && scene != 0 {
            let fin: extern "C" fn(usize, usize, usize, u32) = std::mem::transmute(image + FINISH);
            fin(scene, veh, at, u32::MAX);
        }
        // The block is kept alive: the title may keep pointers into it.
        std::mem::forget(b);
        veh
    }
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

/// Sets the body's linear and angular velocity.
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
pub unsafe fn set_velocity(veh: usize, vel: [f32; 3], spin: [f32; 3]) -> bool {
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

/// Moves a vehicle towards a network state: a teleport when far, else a
/// velocity that closes the gap; the rotation is set outright.
///
/// # Safety
/// `veh` is a live vehicle, on the main thread.
pub unsafe fn follow(
    veh: usize,
    want: [f32; 3],
    vel: [f32; 3],
    rows: &car::Rows,
    teleport: &dyn Fn(usize, [f32; 3]),
) -> Option<f32> {
    let here = car::read(&am_memscan::SelfProcess, veh)?;
    let gap = car::dist(here.pos, want);
    // SAFETY: the caller's promise.
    unsafe {
        if gap > car::SNAP {
            teleport(veh, want);
            set_velocity(veh, vel, [0.0; 3]);
        } else {
            set_velocity(veh, car::follow(want, here.pos, vel), [0.0; 3]);
        }
        set_rows(veh, rows);
    }
    Some(gap)
}

// ----- the experiment (AMERICANM_VEHICLE_TEST) -----

struct Test {
    started: Option<std::time::Instant>,
    veh: Option<(usize, u32)>,
    centre: [f32; 3],
    last_log: Option<std::time::Instant>,
    teleported: bool,
}

static TEST: Mutex<Test> = Mutex::new(Test {
    started: None,
    veh: None,
    centre: [0.0; 3],
    last_log: None,
    teleported: false,
});

/// `AMERICANM_VEHICLE_TEST`: `make` makes a car from the template 6 m in
/// front of the player (`make-nofinish`: without the finishing step);
/// `parked` takes the nearest car in the pool instead. Then it is
/// teleported 2 m up after 5 s and driven round a 10 m circle from 10 s to
/// 30 s, as a remote car would be. On the main thread.
pub fn test_tick(image: usize, settled: bool, teleport: &dyn Fn(usize, [f32; 3])) {
    let Ok(mode) = std::env::var("AMERICANM_VEHICLE_TEST") else {
        return;
    };
    if !settled {
        return;
    }
    let Ok(mut t) = TEST.lock() else { return };
    let now = std::time::Instant::now();
    let Some(me) = crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
    else {
        return;
    };
    if t.started.is_none() {
        let first = *t.last_log.get_or_insert(now);
        // Some time for traffic to arrive (and a template with it).
        if now.duration_since(first).as_secs() < 8 {
            return;
        }
        t.started = Some(now);
        let (s, c) = me.heading.sin_cos();
        let at = [me.pos[0] - s * 6.0, me.pos[1] + c * 6.0, me.pos[2] + 0.5];
        t.centre = at;
        let cars = live(image);
        note(format!(
            "test {mode}: {} vehicles in the pool, template {}, {} spawns seen; player at {:?}",
            cars.len(),
            have_template(),
            SPAWNS.load(Ordering::Relaxed),
            me.pos
        ));
        if mode.starts_with("make") {
            let rows = car::rows([0.0, 0.0, me.heading.to_degrees() + 90.0]);
            // SAFETY: main thread, world settled; the template's own model.
            let veh = unsafe { create(image, None, at, rows, mode == "make") };
            let handle = read::<u32>(veh + HANDLE).unwrap_or(0);
            note(format!(
                "test: made {veh:#x} handle {handle:#x}; {} vehicles now; state {:?}",
                live(image).len(),
                car::read(&am_memscan::SelfProcess, veh)
            ));
            if veh != 0 {
                t.veh = Some((veh, handle));
            }
        } else {
            let near = cars
                .iter()
                .filter_map(|(v, h)| Some((*v, *h, car::read(&am_memscan::SelfProcess, *v)?)))
                .min_by(|a, b| car::dist(a.2.pos, me.pos).total_cmp(&car::dist(b.2.pos, me.pos)));
            if let Some((v, h, c)) = near {
                note(format!(
                    "test: nearest car {v:#x} handle {h:#x} model {:08x} at {:?}, {:.1} m",
                    c.model,
                    c.pos,
                    car::dist(c.pos, me.pos)
                ));
                t.centre = c.pos;
                t.veh = Some((v, h));
            }
        }
        return;
    }
    let Some((veh, handle)) = t.veh else { return };
    let s = now.duration_since(t.started.unwrap_or(now)).as_secs_f32();
    if !alive(veh, handle) {
        if t.last_log.is_some() {
            note(format!("test: car gone at {s:.1} s"));
            t.last_log = None;
        }
        return;
    }
    let state = car::read(&am_memscan::SelfProcess, veh);
    if t.last_log
        .is_none_or(|l| now.duration_since(l).as_secs_f32() >= 1.0)
    {
        t.last_log = Some(now);
        let body = car::body(&am_memscan::SelfProcess, veh);
        note(format!(
            "test {s:.1} s: car at {:?} vel {:?} body {body:x?}",
            state.map(|c| c.pos),
            state.map(|c| c.vel)
        ));
    }
    if s >= 5.0 && !t.teleported {
        t.teleported = true;
        let up = [t.centre[0], t.centre[1], t.centre[2] + 2.0];
        teleport(veh, up);
        note(format!(
            "test: teleported to {up:?}: now {:?}",
            car::read(&am_memscan::SelfProcess, veh).map(|c| c.pos)
        ));
    }
    if (10.0..30.0).contains(&s) {
        // 10 m circle at 6 m/s round the start.
        let (r, v) = (10.0f32, 6.0f32);
        let a = (s - 10.0) * v / r;
        let (sa, ca) = a.sin_cos();
        let want = [t.centre[0] + r * ca, t.centre[1] + r * sa, t.centre[2]];
        let vel = [-v * sa, v * ca, 0.0];
        // Facing along the circle: heading = atan2(-vx, vy).
        let heading = (-vel[0]).atan2(vel[1]).to_degrees();
        let z = state.map_or(want[2], |c| c.pos[2]);
        let want = [want[0], want[1], z];
        let vel = [vel[0], vel[1], state.map_or(0.0, |c| c.vel[2])];
        // SAFETY: a live vehicle (checked above), main thread.
        let gap = unsafe { follow(veh, want, vel, &car::rows([0.0, 0.0, heading]), teleport) };
        if (s - s.floor()) < 0.02 {
            note(format!("test drive {s:.1} s: gap {gap:?}"));
        }
    }
}

// ----- networked cars -----

use am_protocol::{EntityId, EntityKind, PlayerId};

/// Another player's car shown in the local game.
struct Shown {
    record: usize,
    handle: u32,
    /// The newest state's sequence number, and when it was first seen.
    seq: u32,
    at: std::time::Instant,
}

#[derive(Default)]
struct Net {
    mirror: Option<(crate::scripts::SharedMirror, PlayerId)>,
    /// The local player's own cars as server entities.
    own: car::Own,
    shown: std::collections::HashMap<EntityId, Shown>,
    /// Cars no longer needed, kept far below the map to be used again.
    spare: Vec<(usize, u32)>,
    /// Creations tried per entity (one that keeps failing is let be).
    tries: std::collections::HashMap<EntityId, u32>,
    last_status: Option<std::time::Instant>,
}

static NET: Mutex<Option<Net>> = Mutex::new(None);

fn net<R>(f: impl FnOnce(&mut Net) -> R) -> R {
    let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Net::default))
}

/// Vehicle models in the model pool: name hash -> index (filled once, off
/// the main thread).
static MODELS: std::sync::OnceLock<std::collections::HashMap<u32, u32>> =
    std::sync::OnceLock::new();
static MODELS_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn model_index(image: usize, hash: u32) -> Option<u32> {
    if let Some(m) = MODELS.get() {
        return m.get(&hash).copied();
    }
    if !MODELS_ASKED.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new()
            .name("americanm-vehicle-models".into())
            .spawn(move || {
                let all: std::collections::HashMap<u32, u32> = crate::remote::model_census(image)
                    .into_iter()
                    .filter(|(_, t, _)| *t == crate::remote::MODEL_TYPE_VEHICLE)
                    .map(|(h, _, i)| (h, i))
                    .collect();
                note(format!("{} vehicle models known", all.len()));
                let _ = MODELS.set(all);
            });
    }
    None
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
            n.shown.insert(
                id,
                Shown {
                    record,
                    handle,
                    seq: 0,
                    at: std::time::Instant::now(),
                },
            );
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
/// Where unused cars are kept.
const AWAY: [f32; 3] = [0.0, 0.0, -500.0];

/// On the game's main thread, every update: makes, moves and hides other
/// players' cars to match the server's entities.
pub fn tick(image: usize, settled: bool, teleport: &dyn Fn(usize, [f32; 3])) {
    let mem = &am_memscan::SelfProcess;
    let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
    let n = g.get_or_insert_with(Net::default);
    // Every car the server has in our scope but those our game made (a
    // script's car we own is made here, then simulated by us).
    let wanted: Vec<(EntityId, u32, am_protocol::EntityState, bool)> = match &n.mirror {
        Some((m, me)) => {
            let m = m.lock().unwrap_or_else(|e| e.into_inner());
            m.all(Some(EntityKind::Vehicle))
                .into_iter()
                .filter_map(|id| {
                    let e = m.get(id)?;
                    Some((id, e.model, e.state, e.owner == Some(*me)))
                })
                .collect()
        }
        None => Vec::new(),
    };
    if wanted.is_empty() && n.shown.is_empty() {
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
    n.spare.retain(|(v, h)| alive(*v, *h));
    let status = n
        .last_status
        .is_none_or(|t| now.duration_since(t).as_secs() >= 5);
    if status {
        n.last_status = Some(now);
    }
    for (id, model, state, mine) in wanted {
        if own_ids.contains(&id) {
            continue;
        }
        let rows = car::rows(state.rot);
        match n.shown.get_mut(&id) {
            Some(s) if alive(s.record, s.handle) => {
                if state.seq != s.seq {
                    s.seq = state.seq;
                    s.at = now;
                }
                let want = car::reckon(&state, now.duration_since(s.at).as_secs_f32());
                // SAFETY: a live vehicle we show, on the main thread.
                let gap = unsafe { follow(s.record, want, state.vel, &rows, teleport) };
                if status {
                    note(format!(
                        "car {id} shown at {:?}, {:.1} m from its state",
                        car::read(mem, s.record).map(|c| c.pos),
                        gap.unwrap_or(f32::NAN)
                    ));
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
                // Making a car from the copied block still takes the game down
                // (a read of null+0xc at 0xf3f7ec, in the step that applies
                // the block's parts): only with AMERICANM_VEHICLE_CREATE=1,
                // for working on it.
                let off = std::env::var_os("AMERICANM_VEHICLE_CREATE").is_none_or(|v| v != "1");
                if off || !settled || !near || *tries >= MAX_TRIES || !have_template() {
                    continue;
                }
                // Only a model some car in the world has now is surely loaded;
                // else the most common one (until models can be requested).
                let cars = live(image);
                let models: Vec<u32> = cars
                    .iter()
                    .filter_map(|(v, _)| car::read(mem, *v).map(|c| c.model))
                    .collect();
                let pick = if models.contains(&model) {
                    model
                } else {
                    let mut counts = std::collections::HashMap::new();
                    for m in &models {
                        *counts.entry(*m).or_insert(0) += 1;
                    }
                    match counts.into_iter().max_by_key(|(_, c)| *c) {
                        Some((m, _)) => m,
                        None => continue,
                    }
                };
                let Some(index) = model_index(image, pick) else {
                    continue;
                };
                *tries += 1;
                // A spare car of that model is used again.
                let reuse = n
                    .spare
                    .iter()
                    .position(|(v, _)| car::read(mem, *v).is_some_and(|c| c.model == pick));
                let (record, handle) = match reuse {
                    Some(i) => n.spare.remove(i),
                    None => {
                        // SAFETY: main thread, world settled, a loaded model.
                        let v = unsafe { create(image, Some(index), state.pos, rows, true) };
                        (v, read::<u32>(v + HANDLE).unwrap_or(0))
                    }
                };
                note(format!(
                    "car {id}: model {model:08x}{} -> {}",
                    if pick == model {
                        String::new()
                    } else {
                        format!(" (not loaded here; shown as {pick:08x})")
                    },
                    if record == 0 {
                        "not made".to_string()
                    } else {
                        format!("{record:#x}")
                    }
                ));
                if record != 0 && mine {
                    teleport(record, state.pos);
                    n.own.adopt((record, handle), id);
                } else if record != 0 {
                    teleport(record, state.pos);
                    n.shown.insert(
                        id,
                        Shown {
                            record,
                            handle,
                            seq: state.seq,
                            at: now,
                        },
                    );
                }
            }
        }
    }
    let at: Vec<[f32; 3]> = n
        .shown
        .values()
        .filter_map(|s| car::read(mem, s.record).map(|c| c.pos))
        .collect();
    if let Ok(mut s) = SHOWN_AT.lock() {
        *s = at;
    }
}

/// Where the cars shown for others were this frame.
static SHOWN_AT: Mutex<Vec<[f32; 3]>> = Mutex::new(Vec::new());

/// Whether a player at `pos` sits in a car shown for another player
/// (within 3 m of one, on the ground plane).
pub fn in_shown_car(pos: [f32; 3]) -> bool {
    SHOWN_AT.lock().is_ok_and(|s| {
        s.iter()
            .any(|c| (c[0] - pos[0]).hypot(c[1] - pos[1]) < 3.0 && (c[2] - pos[2]).abs() < 3.0)
    })
}
