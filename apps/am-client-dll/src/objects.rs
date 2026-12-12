//! The server's objects (a resource's `CreateObject`) as objects in our
//! world (build b99f876b), made as the title makes its own.
//!
//! Found on build b99f876b:
//! * Entities of each type have a pool, pointed at by the globals from
//!   0xabbe7c0 on, one per entity type: 0xabbe7e0 holds type 4, the
//!   objects (props: benches, bins, lamps; class 0x633e180, which shares
//!   most of its functions with cars and characters). An object is laid
//!   out as they are: handle at +0x9c, matrix rows at +0x40.
//! * 0x68de80(desc, model index, entity type) fills a creation description
//!   (0xa0 bytes: the matrix at +0, the model index at +0x4c, the type at
//!   +0x60, the population kind at +0x8c); 0x343680(desc) makes the object
//!   from it and returns it. The title's own spawn (0x19a2c20) clears bit 0
//!   of +0x91 before that call.
//! * Models are asked for with the native handler at 0x4461060 (hash
//!   0x9db903cf05d701c5, the title's REQUEST_MODEL). It passes its one
//!   argument, the model's name, to 0x1947800(name, 0), which finds the
//!   model with 0xbf810 (the name hash table at 0x76d5cd0), makes a
//!   model resource (0x16f7450: resource type 0xf, vtable 0x6622f10; it
//!   queues the streaming request through 0x7a0f90) and gives it to the
//!   running script's handler (the thread's +0x378, from 0xa54d90). The
//!   names in that table are the eight bytes at a model info's +0x60:
//!   SET_MODEL_AS_NO_LONGER_NEEDED (0x4460770 -> 0x4482280) passes a
//!   trailer's `[info+0x60]` back into the same lookup. The handler
//!   returns nothing; a model is loaded once its info holds its drawing.
//! * The title's DELETE_OBJECT (handler 0x44615f0 -> 0x44801b0) finds the
//!   object and calls 0x160150(manager, object), with the manager from the
//!   global at 0xab6c900 (the one the title's own object spawn, 0x29e9ed0,
//!   uses). That drops the manager's record of a script object if there is
//!   one, then hands the object to 0x437110, which marks it (+0x37 bit 0)
//!   and queues it to be destroyed.
//!
//! An object stands where the server has it, turned as it has it, and is
//! put back there when it is moved away (by the server or knocked over
//! here). When the server's object goes, ours is deleted.

use std::collections::HashMap;
use std::sync::Mutex;

use am_memscan::Memory;
use am_protocol::{EntityId, EntityKind, EntityState, PlayerId};

/// How near the local player (m) an object has to be to be made.
const NEAR: f32 = 150.0;
/// Objects made for one server object before we give up on it.
const MAX_TRIES: u32 = 3;
/// How long after it is made an object must be drawn.
const DRAWN_WITHIN: std::time::Duration = std::time::Duration::from_secs(4);
/// Farther than this (m) from its state, an object is put back.
const DRIFT: f32 = 0.25;
/// Where objects are put when they cannot be deleted.
const AWAY: [f32; 3] = [0.0, 0.0, -500.0];
/// How often a model that is not loaded yet is asked for again.
const ASK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// The title's REQUEST_MODEL handler and its hash (checked before use).
const REQUEST_MODEL: usize = 0x0446_1060;
const REQUEST_MODEL_HASH: u64 = 0x9db9_03cf_05d7_01c5;
/// The model's name as the title's model natives take it.
const MODEL_NAME: usize = 0x60;
/// Deletes an object: `fn(manager, object)`.
const DELETE: usize = 0x0016_0150;
/// Holds the object manager `DELETE` takes.
const OBJECT_MANAGER: usize = 0x0ab6_c900;

const DESC_INIT: usize = 0x0068_de80;
const CREATE: usize = 0x0034_3680;
/// Puts a new entity in the world: `fn(entity, 0, 0)`, as for characters
/// ([`crate::remote`]).
const ADD_TO_WORLD: usize = 0x0128_ac60;
const ENTITY_TYPE_OBJECT: u32 = 4;
const DESC_POSITION: usize = 0x30;
const DESC_POPULATION: usize = 0x8c;
/// A script's own, which the title leaves alone (the default, 0xd, is
/// ambient: counted against a budget and taken away as the title likes).
const POPULATION_SCRIPT: u16 = 7;
const DESC_FLAGS: usize = 0x91;
const HANDLE: usize = 0x9c;
/// Model types (a model info's +0x99) of things that are not objects.
const MODEL_TYPE_VEHICLE: u8 = 5;
const MODEL_TYPE_PED: u8 = 6;
const MODEL_DRAWING: usize = 0xa8;

struct Shown {
    record: usize,
    /// The object's handle when made: once the record holds another, the
    /// game deleted ours and made something else there.
    handle: Option<u32>,
    made: std::time::Instant,
    checked: bool,
    /// The rotation last given to it.
    rot: [f32; 3],
}

#[derive(Default)]
struct State {
    mirror: Option<crate::scripts::SharedMirror>,
    shown: HashMap<EntityId, Shown>,
    tries: HashMap<EntityId, u32>,
    /// Model name hash -> pool index (`None`: not an object in this game).
    models: HashMap<u32, Option<u32>>,
    /// Models asked for and not loaded yet.
    asks: Asks,
    /// Whether the title's REQUEST_MODEL is where we expect it (checked
    /// once).
    can_ask: Option<bool>,
    notes: Vec<String>,
}

/// The models we asked the title for, by name hash: when first and when
/// last.
#[derive(Default)]
struct Asks(HashMap<u32, (std::time::Instant, std::time::Instant)>);

impl Asks {
    /// Whether to ask for `model` now (`Some(true)` the first time): once
    /// every [`ASK_EVERY`] until it is loaded.
    fn due(&mut self, model: u32, now: std::time::Instant) -> Option<bool> {
        match self.0.get_mut(&model) {
            None => {
                self.0.insert(model, (now, now));
                Some(true)
            }
            Some((_, last)) if now.duration_since(*last) >= ASK_EVERY => {
                *last = now;
                Some(false)
            }
            Some(_) => None,
        }
    }

    /// `model` is loaded: how long after we first asked, if we did.
    fn loaded(&mut self, model: u32, now: std::time::Instant) -> Option<std::time::Duration> {
        self.0
            .remove(&model)
            .map(|(first, _)| now.duration_since(first))
    }
}

/// Asks the title to load the model named `name` (eight bytes, as its
/// model info holds them at +0x60), on a script thread: the request goes
/// to a worker, as a native call waits for a script to run.
fn ask(name: u64) {
    static WORKER: std::sync::OnceLock<Option<std::sync::mpsc::Sender<u64>>> =
        std::sync::OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<u64>();
        std::thread::Builder::new()
            .name("americanm-model-requests".into())
            .spawn(move || {
                for name in rx {
                    if crate::natives::call(REQUEST_MODEL, &[name]).is_none() {
                        note(format!(
                            "no script ran the request for model {:#010x}",
                            name as u32
                        ));
                    }
                }
            })
            .ok()
            .map(|_| tx)
    });
    if let Some(tx) = worker {
        let _ = tx.send(name);
    }
}

fn note(text: String) {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(State::default).notes.push(text);
}

/// Deletes the object at `e`, as the title's DELETE_OBJECT does. False if
/// there is no object manager yet.
///
/// # Safety
/// `e` is a live object of ours, on the game's main thread.
unsafe fn delete(image: usize, e: usize) -> bool {
    let Some(manager) = read::<usize>(image + OBJECT_MANAGER).filter(|m| *m != 0) else {
        return false;
    };
    // SAFETY: this build's function, called as its DELETE_OBJECT calls it.
    unsafe {
        let f: extern "C" fn(usize, usize) = std::mem::transmute(image + DELETE);
        f(manager, e);
    }
    true
}

/// Deletes an object we made, if the game hasn't already (then its record
/// holds another handle); without an object manager it is moved away.
fn take_away(image: usize, o: &Shown, teleport: &dyn Fn(usize, [f32; 3])) -> &'static str {
    if handle_of(o.record) != o.handle {
        return "the game had deleted it";
    }
    // SAFETY: an object we made, still ours (handle checked), on the main
    // thread (tick's caller).
    if unsafe { delete(image, o.record) } {
        "deleted"
    } else {
        teleport(o.record, AWAY);
        "moved away: no object manager"
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The session's entities, or none (left the server).
pub fn set_session(mirror: Option<(crate::scripts::SharedMirror, PlayerId)>) {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(State::default);
    s.mirror = mirror.map(|(m, _)| m);
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    STATE
        .lock()
        .ok()
        .and_then(|mut g| g.as_mut().map(|s| std::mem::take(&mut s.notes)))
        .unwrap_or_default()
}

fn read<T: Copy>(at: usize) -> Option<T> {
    let mut b = vec![0u8; std::mem::size_of::<T>()];
    // SAFETY: `b` holds exactly one `T`, read unaligned.
    am_memscan::SelfProcess
        .read(at, &mut b)
        .then(|| unsafe { (b.as_ptr() as *const T).read_unaligned() })
}

/// Whether the entity at `e` is drawn (its flag at +0x34).
fn drawn(e: usize) -> bool {
    read::<u8>(e + 0x34).is_some_and(|b| b & 0x20 != 0)
}

fn handle_of(e: usize) -> Option<u32> {
    read::<u32>(e + HANDLE)
}

/// The right, forward and up rows for `rot` (pitch, roll and yaw in
/// degrees, as the server keeps them), in FiveM's default order: turned by
/// the yaw, then the pitch, then the roll (Rz · Rx · Ry).
fn rows(rot: [f32; 3]) -> [[f32; 4]; 3] {
    let [(sp, cp), (sr, cr), (sy, cy)] = rot.map(|a| a.to_radians().sin_cos());
    [
        [
            cy * cr - sy * sp * sr,
            sy * cr + cy * sp * sr,
            -cp * sr,
            0.0,
        ],
        [-sy * cp, cy * cp, sp, 0.0],
        [cy * sr + sy * sp * cr, sy * sr - cy * sp * cr, cp * cr, 0.0],
    ]
}

#[repr(C, align(16))]
struct Desc([u8; 0xc0]);

/// Makes an object of model `index` (the model pool's slot) at `pos`.
///
/// # Safety
/// On the game's main thread, with the world running, and the model loaded.
unsafe fn create(image: usize, index: u32, pos: [f32; 3], rot: [f32; 3]) -> usize {
    let mut d = Desc([0; 0xc0]);
    let at = d.0.as_mut_ptr() as usize;
    // SAFETY: this build's functions, called as its own spawn calls them,
    // on a description of the size its spawn gives one.
    unsafe {
        let init: extern "C" fn(usize, u32, u32) -> usize = std::mem::transmute(image + DESC_INIT);
        init(at, index, ENTITY_TYPE_OBJECT);
        for (r, row) in rows(rot).iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                ((at + r * 16 + j * 4) as *mut f32).write(*v);
            }
        }
        for (j, v) in pos.iter().enumerate() {
            ((at + DESC_POSITION + j * 4) as *mut f32).write(*v);
        }
        ((at + DESC_POPULATION) as *mut u16).write(POPULATION_SCRIPT);
        let flags = (at + DESC_FLAGS) as *mut u8;
        flags.write(flags.read() & !1);
        let create: extern "C" fn(usize) -> usize = std::mem::transmute(image + CREATE);
        create(at)
    }
}

/// Turns the object at `e` to `rot` (degrees): the rotation rows of its
/// matrix at +0x40.
///
/// # Safety
/// `e` is a live entity, on the main thread.
unsafe fn face(e: usize, rot: [f32; 3]) {
    let m = (e + 0x40) as *mut f32;
    // SAFETY: the caller's promise; the matrix is 16 floats at +0x40.
    unsafe {
        for (r, row) in rows(rot).iter().enumerate() {
            for (j, v) in row.iter().take(3).enumerate() {
                m.add(r * 4 + j).write_volatile(*v);
            }
        }
    }
}

/// Where the entity at `e` is in the world: its matrix's position row
/// (+0x70) is inside a 32 m cell, whose number is the row's fourth lane.
fn position(e: usize) -> Option<[f32; 3]> {
    let words = read::<[u32; 4]>(e + 0x70)?;
    let local = [0, 1, 2].map(|i| f32::from_bits(words[i]));
    local
        .iter()
        .all(|v| v.is_finite())
        .then(|| crate::player::world(local, words[3], crate::car::CELL))
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// The model pool index of the object model named `hash`, if this game has
/// one.
fn model_index(image: usize, hash: u32) -> Option<u32> {
    crate::remote::model_census(image)
        .into_iter()
        .find(|(name, ty, _)| *name == hash && *ty != MODEL_TYPE_VEHICLE && *ty != MODEL_TYPE_PED)
        .map(|(_, _, i)| i)
}

/// Whether the model in slot `index` is loaded: its info holds its drawing
/// at +0xa8 only then (5774 of 38907 object models, near the start).
fn loaded(image: usize, index: u32) -> bool {
    crate::remote::model_info(image, index)
        .and_then(|info| read::<usize>(info + MODEL_DRAWING))
        .is_some_and(|d| d != 0)
}

/// On the game's main thread, every update once the world runs: makes,
/// moves and hides objects to match the server's.
pub fn tick(image: usize, settled: bool, teleport: &dyn Fn(usize, [f32; 3])) {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(State::default);
    let wanted: Vec<(EntityId, u32, EntityState)> = match &s.mirror {
        Some(m) => {
            let m = m.lock().unwrap_or_else(|e| e.into_inner());
            m.all(Some(EntityKind::Object))
                .into_iter()
                .filter_map(|id| m.get(id).map(|e| (id, e.model, e.state)))
                .collect()
        }
        None => Vec::new(),
    };
    if wanted.is_empty() && s.shown.is_empty() {
        return;
    }
    let gone: Vec<EntityId> = s
        .shown
        .keys()
        .filter(|id| !wanted.iter().any(|(w, _, _)| w == *id))
        .copied()
        .collect();
    for id in gone {
        if let Some(o) = s.shown.remove(&id) {
            let how = take_away(image, &o, teleport);
            s.notes.push(format!("object {id} gone ({how})"));
        }
        s.tries.remove(&id);
    }
    if !settled {
        return;
    }
    let here = crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
        .map(|r| r.pos);
    let now = std::time::Instant::now();
    for (id, model, state) in wanted {
        let rot = state.rot;
        if let Some(o) = s.shown.get(&id)
            && handle_of(o.record) != o.handle
        {
            s.shown.remove(&id);
            s.notes
                .push(format!("object {id}: the game deleted it; made again"));
        }
        if let Some(o) = s.shown.get_mut(&id) {
            if !o.checked && now.duration_since(o.made) >= DRAWN_WITHIN {
                o.checked = true;
                if !drawn(o.record) {
                    if let Some(o) = s.shown.remove(&id) {
                        let how = take_away(image, &o, teleport);
                        s.notes
                            .push(format!("object {id} was not drawn ({how}); made again"));
                    }
                    continue;
                }
                s.notes.push(format!("object {id} drawn"));
            }
            let at = position(o.record);
            let moved = at.is_none_or(|a| dist(a, state.pos) > DRIFT);
            if moved || o.rot != rot {
                // SAFETY: an object we made, still ours (handle checked).
                unsafe { face(o.record, rot) };
                o.rot = rot;
            }
            if moved {
                teleport(o.record, state.pos);
                if at.is_some_and(|a| dist(a, state.pos) > 2.0) {
                    s.notes
                        .push(format!("object {id} moved to {:?}", state.pos));
                }
            }
            continue;
        }
        let near = here.is_some_and(|h| dist(h, state.pos) < NEAR);
        let tries = s.tries.entry(id).or_insert(0);
        if !near || *tries >= MAX_TRIES {
            continue;
        }
        let index = *s
            .models
            .entry(model)
            .or_insert_with(|| model_index(image, model));
        let Some(index) = index else {
            *tries = MAX_TRIES;
            s.notes.push(format!(
                "object {id}: no object model {model:#010x} in this game"
            ));
            continue;
        };
        if !loaded(image, index) {
            let can_ask = *s.can_ask.get_or_insert_with(|| {
                crate::natives::hash_at(REQUEST_MODEL) == Some(REQUEST_MODEL_HASH)
            });
            let name = crate::remote::model_info(image, index)
                .and_then(|info| read::<u64>(info + MODEL_NAME));
            match (can_ask, name) {
                (true, Some(name)) => {
                    if let Some(first) = s.asks.due(model, now) {
                        ask(name);
                        if first {
                            s.notes.push(format!(
                                "object {id}: model {model:#010x} not loaded; asked the game for it"
                            ));
                        }
                    }
                }
                _ => {
                    if s.asks.due(model, now) == Some(true) {
                        s.notes.push(format!(
                            "object {id}: model {model:#010x} not loaded, and the game's model request is not as expected"
                        ));
                    }
                }
            }
            continue;
        }
        if let Some(took) = s.asks.loaded(model, now) {
            s.notes.push(format!(
                "model {model:#010x} loaded {:.1} s after we asked",
                took.as_secs_f32()
            ));
        }
        *tries += 1;
        // SAFETY: on the main thread with the world running and settled.
        let record = unsafe { create(image, index, state.pos, rot) };
        if record == 0 {
            s.notes
                .push(format!("object {id}: the game made no object"));
            continue;
        }
        // SAFETY: the object just made, on the main thread, as the title's
        // own spawn (0x2e7c210) adds the objects it makes.
        unsafe {
            let add: extern "C" fn(usize, u32, u32) = std::mem::transmute(image + ADD_TO_WORLD);
            add(record, 0, 0);
        }
        teleport(record, state.pos);
        // SAFETY: the object just made.
        unsafe { face(record, rot) };
        s.notes.push(format!(
            "object {id} made ({model:#010x}, slot {index:#x}) at ({:.1}, {:.1}, {:.1})",
            state.pos[0], state.pos[1], state.pos[2],
        ));
        s.shown.retain(|_, o| o.record != record);
        s.shown.insert(
            id,
            Shown {
                record,
                handle: handle_of(record),
                made: now,
                checked: false,
                rot,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_asked_for_every_two_seconds_until_loaded() {
        let t0 = std::time::Instant::now();
        let s = std::time::Duration::from_secs;
        let mut asks = Asks::default();
        assert_eq!(asks.due(7, t0), Some(true));
        // Not again right away, nor for another model's sake.
        assert_eq!(asks.due(7, t0 + s(1)), None);
        assert_eq!(asks.due(8, t0 + s(1)), Some(true));
        assert_eq!(asks.due(7, t0 + s(2)), Some(false));
        assert_eq!(asks.due(7, t0 + s(3)), None);
        assert_eq!(asks.due(7, t0 + s(4)), Some(false));
        // Loaded: how long it took from the first ask, once.
        assert_eq!(asks.loaded(7, t0 + s(5)), Some(s(5)));
        assert_eq!(asks.loaded(7, t0 + s(6)), None);
        // Gone from memory later: asked for afresh.
        assert_eq!(asks.due(7, t0 + s(7)), Some(true));
        // A model that was loaded all along was never asked for.
        assert_eq!(asks.loaded(9, t0), None);
    }

    fn near(a: [f32; 4], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
    }

    #[test]
    fn rows_turn_with_yaw_pitch_and_roll() {
        let [r, f, u] = rows([0.0; 3]);
        assert!(near(r, [1.0, 0.0, 0.0]) && near(f, [0.0, 1.0, 0.0]) && near(u, [0.0, 0.0, 1.0]));
        // Yaw 90: facing west (-x), right is north.
        let [r, f, u] = rows([0.0, 0.0, 90.0]);
        assert!(near(r, [0.0, 1.0, 0.0]) && near(f, [-1.0, 0.0, 0.0]) && near(u, [0.0, 0.0, 1.0]));
        // Pitch 90: the front points up.
        let [_, f, u] = rows([90.0, 0.0, 0.0]);
        assert!(near(f, [0.0, 0.0, 1.0]) && near(u, [0.0, -1.0, 0.0]));
        // Roll 90: the right side points down.
        let [r, f, _] = rows([0.0, 90.0, 0.0]);
        assert!(near(r, [0.0, 0.0, -1.0]) && near(f, [0.0, 1.0, 0.0]));
        // Every rotation keeps the rows at right angles and unit length.
        let [r, f, u] = rows([30.0, -20.0, 135.0]);
        let dot = |a: [f32; 4], b: [f32; 4]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
        assert!(dot(r, f).abs() < 1e-6 && dot(f, u).abs() < 1e-6 && dot(r, u).abs() < 1e-6);
        assert!((dot(f, f) - 1.0).abs() < 1e-6);
    }
}
