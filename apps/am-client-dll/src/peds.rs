//! The server's peds (a resource's `CreatePed`) as characters in our world
//! (build b99f876b), made with the title's own character spawn, as other
//! players' characters are ([`crate::remote::create`]).
//!
//! A ped stands where the server has it, facing its heading, and is put
//! back there when the server moves it. Until the game is asked to walk or
//! drive them, they only stand.
//!
//! A ped's character is only made once its model is loaded. Found on build
//! b99f876b, read from the game's own code (the character spawn 0x3b6a750
//! and its model request 0x5bafa20):
//! - A ped model request is a 0x18-byte block: a u16 request slot at +0,
//!   the model index at +4, a 12-byte look at +8 (from 0x75f0e0(&look,
//!   index, 0), with its byte 10 set to 1), 0 at +0x14 and the creation
//!   kind at +0x15.
//! - 0x7a0f90(block, &index, block + 8, &0u32, kind, 1, 1, &16 zero bytes)
//!   asks for the model and that look, between 0x5963500(0x1f) and
//!   0x5963510() (the loading priority). It fills the slot (bit 0x4000 for
//!   a ped model).
//! - 0x51e7ff0(block) is the game's own test that a request is loaded,
//!   called right after the request by 0x5bafa20 and by the population code
//!   (0x3b25440, 0x3b75440). For a ped model it ends in 0x32ac60(index,
//!   &look, 0), the same test 0x3b6a750 makes before making a character:
//!   when it fails, 0x3b6a750 loads the model there and then (0x59634c0),
//!   holding up the game.
//! - 0x5bafb50(block, &look) gives the look the request resolved to; the
//!   character is made in that look, so 0x3b6a750 finds it loaded.
//! - 0x5da07d0(block) ends the request (0x3b6a750 does so right after the
//!   character is made).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use am_protocol::{EntityId, EntityKind, EntityState, PlayerId};

/// How near the local player (m) a ped has to be to be made: farther out
/// the world isn't streamed in and a character isn't drawn.
const NEAR: f32 = 120.0;
/// Characters made for one ped before we give up on it being drawn.
const MAX_TRIES: u32 = 3;
/// How long after it is made a character must be drawn.
const DRAWN_WITHIN: std::time::Duration = std::time::Duration::from_secs(4);
/// Farther than this (m) from its state, a ped is put back.
const DRIFT: f32 = 0.75;
/// Where characters of peds that are gone are kept.
const AWAY: [f32; 3] = [0.0, 0.0, -500.0];
/// How long a model may take to load before we give up on it.
const LOAD_WITHIN: Duration = Duration::from_secs(60);

const REQUEST: usize = 0x007a_0f90;
const IS_LOADED: usize = 0x051e_7ff0;
const RESOLVED_LOOK: usize = 0x05ba_fb50;
const RELEASE: usize = 0x05da_07d0;
const DEFAULT_LOOK: usize = 0x0075_f0e0;
const PRIORITY_PUSH: usize = 0x0596_3500;
const PRIORITY_POP: usize = 0x0596_3510;
/// The loading priority the game's own ped model request uses.
const PRIORITY: u16 = 0x1f;
/// The creation kind [`crate::remote::create`] makes characters with.
const KIND_DRESSED: u8 = 0x22;

/// Where a model stands.
#[derive(Debug, PartialEq, Eq)]
enum Load {
    /// Asked for just now.
    Asked,
    Waiting,
    Loaded,
    /// Not loaded in time: given up now.
    GaveUp,
    /// The game took no request: given up now.
    Refused,
    /// Given up before.
    GivenUp,
}

/// The models asked for, each with its request (`R`: the game's request,
/// `()` in tests), and the ones given up.
struct Loads<R> {
    asked: HashMap<u32, (R, Instant)>,
    given_up: HashSet<u32>,
}

impl<R> Default for Loads<R> {
    fn default() -> Self {
        Self {
            asked: HashMap::new(),
            given_up: HashSet::new(),
        }
    }
}

impl<R> Loads<R> {
    /// Where `model` stands at `now`: asks for it with `ask` the first
    /// time, then waits for `loaded`, and gives it up once (ending its
    /// request with `release`) when it is not loaded within [`LOAD_WITHIN`].
    fn step(
        &mut self,
        model: u32,
        now: Instant,
        ask: impl FnOnce() -> Option<R>,
        loaded: impl Fn(&R) -> bool,
        release: impl FnOnce(R),
    ) -> Load {
        if self.given_up.contains(&model) {
            return Load::GivenUp;
        }
        let Some((r, since)) = self.asked.get(&model) else {
            let Some(r) = ask() else {
                self.given_up.insert(model);
                return Load::Refused;
            };
            let state = if loaded(&r) {
                Load::Loaded
            } else {
                Load::Asked
            };
            self.asked.insert(model, (r, now));
            return state;
        };
        if loaded(r) {
            Load::Loaded
        } else if now.duration_since(*since) >= LOAD_WITHIN {
            if let Some((r, _)) = self.asked.remove(&model) {
                release(r);
            }
            self.given_up.insert(model);
            Load::GaveUp
        } else {
            Load::Waiting
        }
    }

    /// The request for `model`, if it was asked for and not given up.
    fn request(&self, model: u32) -> Option<&R> {
        self.asked.get(&model).map(|(r, _)| r)
    }

    /// Ends the requests of models no longer `needed`.
    fn keep(&mut self, needed: &HashSet<u32>, mut release: impl FnMut(u32, R)) {
        let done: Vec<u32> = self
            .asked
            .keys()
            .filter(|m| !needed.contains(m))
            .copied()
            .collect();
        for m in done {
            if let Some((r, _)) = self.asked.remove(&m) {
                release(m, r);
            }
        }
    }
}

/// A ped model request (see the module's notes), boxed so it never moves
/// while the game has it.
#[repr(C, align(8))]
struct Block([u8; 0x18]);

/// Asks for the ped model at pool `index`, as 0x5bafa20 does but without
/// waiting for it. `None` when the game took no request.
///
/// # Safety
/// On the game's main thread, with the world running.
unsafe fn ask(image: usize, index: u32) -> Option<Box<Block>> {
    #[repr(C, align(16))]
    struct Zero16([u8; 16]);
    let mut block = Box::new(Block([0; 0x18]));
    let mut look = [0u8; 12];
    // SAFETY: this build's functions, called as 0x5bafa20 calls them.
    unsafe {
        let default_look: extern "C" fn(*mut u8, u32, usize) =
            std::mem::transmute(image + DEFAULT_LOOK);
        default_look(look.as_mut_ptr(), index, 0);
        let b = &mut block.0;
        b[4..8].copy_from_slice(&index.to_le_bytes());
        b[8..20].copy_from_slice(&look);
        b[0x12] = 1;
        b[0x15] = KIND_DRESSED;
        let push: extern "C" fn(u16) = std::mem::transmute(image + PRIORITY_PUSH);
        let pop: extern "C" fn() = std::mem::transmute(image + PRIORITY_POP);
        let request: extern "C" fn(
            *mut Block,
            *const u32,
            *const u8,
            *const u32,
            u8,
            u8,
            u8,
            *const Zero16,
        ) = std::mem::transmute(image + REQUEST);
        let zero = 0u32;
        let zero16 = Zero16([0; 16]);
        let at: *mut Block = &mut *block;
        push(PRIORITY);
        request(
            at,
            &index,
            (at as *const u8).add(8),
            &zero,
            KIND_DRESSED,
            1,
            1,
            &zero16,
        );
        pop();
    }
    (slot(&block) & 0x3fff != 0).then_some(block)
}

/// The request slot the game gave `block`.
fn slot(block: &Block) -> u16 {
    u16::from_le_bytes([block.0[0], block.0[1]])
}

/// # Safety
/// On the game's main thread; `block` came from [`ask`].
unsafe fn loaded(image: usize, block: &Block) -> bool {
    // SAFETY: the caller's promise.
    unsafe {
        let f: extern "C" fn(*const Block) -> u8 = std::mem::transmute(image + IS_LOADED);
        f(block) != 0
    }
}

/// # Safety
/// On the game's main thread; `block` came from [`ask`].
unsafe fn resolved_look(image: usize, block: &Block) -> [u8; 12] {
    #[repr(C, align(8))]
    struct Look([u8; 12]);
    let mut look = Look([0; 12]);
    // SAFETY: the caller's promise.
    unsafe {
        let f: extern "C" fn(*const Block, *mut Look) = std::mem::transmute(image + RESOLVED_LOOK);
        f(block, &mut look);
    }
    look.0
}

/// # Safety
/// On the game's main thread; `block` came from [`ask`].
unsafe fn release(image: usize, block: &mut Block) {
    // SAFETY: the caller's promise.
    unsafe {
        let f: extern "C" fn(*mut Block) = std::mem::transmute(image + RELEASE);
        f(block);
    }
}

struct Shown {
    record: usize,
    /// The character's handle when made: once the record holds another,
    /// the game deleted ours and made someone else there.
    handle: Option<u32>,
    made: std::time::Instant,
    checked: bool,
    /// The heading (degrees) last given to it.
    heading: f32,
}

#[derive(Default)]
struct State {
    mirror: Option<crate::scripts::SharedMirror>,
    shown: HashMap<EntityId, Shown>,
    tries: HashMap<EntityId, u32>,
    /// Model name hash -> pool index (`None`: not in this game).
    models: HashMap<u32, Option<u32>>,
    /// Model requests, by pool index.
    loads: Loads<Box<Block>>,
    notes: Vec<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The session's entities, or none (left the server).
pub fn set_session(mirror: Option<(crate::scripts::SharedMirror, PlayerId)>) {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(State::default);
    s.mirror = mirror.map(|(m, _)| m);
    // A new session tries every model again (requests still open are
    // ended by `tick`, on the main thread, once no ped needs them).
    s.loads.given_up.clear();
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    STATE
        .lock()
        .ok()
        .and_then(|mut g| g.as_mut().map(|s| std::mem::take(&mut s.notes)))
        .unwrap_or_default()
}

/// Whether the character at `ped` is drawn (its flag at +0x34).
fn drawn(ped: usize) -> bool {
    use am_memscan::Memory;
    let mut b = [0u8; 1];
    am_memscan::SelfProcess.read(ped + 0x34, &mut b) && b[0] & 0x20 != 0
}

fn target(state: &EntityState) -> crate::remote::Target {
    crate::remote::Target {
        pos: state.pos,
        vel: [0.0; 3],
        heading: state.rot[2].to_radians(),
    }
}

/// On the game's main thread, every update once the world runs: makes,
/// moves and hides characters to match the server's peds.
pub fn tick(image: usize, settled: bool, teleport: &dyn Fn(usize, [f32; 3])) {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(State::default);
    let wanted: Vec<(EntityId, u32, EntityState)> = match &s.mirror {
        Some(m) => {
            let m = m.lock().unwrap_or_else(|e| e.into_inner());
            m.all(Some(EntityKind::Ped))
                .into_iter()
                .filter_map(|id| m.get(id).map(|e| (id, e.model, e.state)))
                .collect()
        }
        None => Vec::new(),
    };
    if wanted.is_empty() && s.shown.is_empty() && s.loads.asked.is_empty() {
        return;
    }
    // Gone from the server or out of scope.
    let gone: Vec<EntityId> = s
        .shown
        .keys()
        .filter(|id| !wanted.iter().any(|(w, _, _)| w == *id))
        .copied()
        .collect();
    for id in gone {
        if let Some(p) = s.shown.remove(&id) {
            if handle_of(p.record) == p.handle {
                teleport(p.record, AWAY);
            }
            s.notes.push(format!("ped {id} gone"));
        }
        s.tries.remove(&id);
    }
    let here = settled
        .then(|| {
            crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
                .map(|r| r.pos)
        })
        .flatten();
    // A model is asked for while a ped of it has a character or may get
    // one: near the player, with tries left.
    let needed: HashSet<u32> = wanted
        .iter()
        .filter(|(id, _, state)| {
            s.shown.contains_key(id)
                || (here.is_some_and(|h| dist(h, state.pos) < NEAR)
                    && s.tries.get(id).copied().unwrap_or(0) < MAX_TRIES)
        })
        .filter_map(|(_, model, _)| s.models.get(model).copied().flatten())
        .collect();
    // SAFETY: on the main thread; the requests came from `ask`.
    s.loads
        .keep(&needed, |_, mut b| unsafe { release(image, &mut b) });
    if !settled {
        return;
    }
    let now = Instant::now();
    for (id, model, state) in wanted {
        if let Some(p) = s.shown.get(&id)
            && handle_of(p.record) != p.handle
        {
            s.shown.remove(&id);
            s.notes.push(format!(
                "ped {id}: the game deleted its character; made again"
            ));
        }
        if let Some(p) = s.shown.get_mut(&id) {
            if !p.checked && now.duration_since(p.made) >= DRAWN_WITHIN {
                p.checked = true;
                if !drawn(p.record) {
                    teleport(p.record, AWAY);
                    s.shown.remove(&id);
                    s.notes.push(format!("ped {id} was not drawn; made again"));
                    continue;
                }
            }
            if p.heading != state.rot[2] {
                // SAFETY: a character we made, still ours (handle checked).
                unsafe { crate::remote::face(p.record, state.rot[2].to_radians()) };
                p.heading = state.rot[2];
            }
            let at = position(p.record);
            if at.is_none_or(|a| dist(a, state.pos) > DRIFT) {
                teleport(p.record, state.pos);
                // More than a nudge: the server moved it.
                if at.is_some_and(|a| dist(a, state.pos) > 2.0) {
                    s.notes.push(format!("ped {id} moved to {:?}", state.pos));
                }
            }
            continue;
        }
        let near = here.is_some_and(|h| dist(h, state.pos) < NEAR);
        let tries = s.tries.entry(id).or_insert(0);
        if !near || *tries >= MAX_TRIES {
            continue;
        }
        let index = *s.models.entry(model).or_insert_with(|| {
            crate::remote::model_census(image)
                .into_iter()
                .find(|(name, _, _)| *name == model)
                .map(|(_, _, i)| i)
        });
        let Some(index) = index else {
            *tries = MAX_TRIES;
            s.notes
                .push(format!("ped {id}: no model {model:#010x} in this game"));
            continue;
        };
        // SAFETY (all three): on the main thread with the world running and
        // settled; the requests came from `ask`.
        let load = s.loads.step(
            index,
            now,
            || unsafe { ask(image, index) },
            |b| unsafe { loaded(image, b) },
            |mut b| unsafe { release(image, &mut b) },
        );
        match load {
            Load::Asked => {
                let slot = s.loads.request(index).map(|b| slot(b)).unwrap_or(0);
                s.notes.push(format!(
                    "ped {id}: asked for model {model:#010x} (index {index:#x}, request slot {slot:#06x})"
                ));
                continue;
            }
            Load::Waiting | Load::GivenUp => continue,
            Load::GaveUp => {
                s.notes.push(format!(
                    "model {model:#010x} not loaded within {} s; given up",
                    LOAD_WITHIN.as_secs()
                ));
                continue;
            }
            Load::Refused => {
                s.notes.push(format!(
                    "model {model:#010x}: the game took no request; given up"
                ));
                continue;
            }
            Load::Loaded => {}
        }
        let (look, waited) = match s.loads.asked.get(&index) {
            // SAFETY: as above.
            Some((b, since)) => (
                Some(unsafe { resolved_look(image, b) }),
                now.duration_since(*since),
            ),
            None => (None, Duration::ZERO),
        };
        *tries += 1;
        // SAFETY: on the main thread with the world running and settled.
        let record = unsafe { crate::remote::create(image, index, look.as_ref(), &target(&state)) };
        if record == 0 {
            s.notes
                .push(format!("ped {id}: the game made no character"));
            continue;
        }
        s.notes.push(format!(
            "ped {id} made ({model:#010x}, loaded {:.1} s after asking) at ({:.1}, {:.1}, {:.1})",
            waited.as_secs_f32(),
            state.pos[0],
            state.pos[1],
            state.pos[2]
        ));
        // A record another ped still had: that one is gone.
        s.shown.retain(|_, p| p.record != record);
        s.shown.insert(
            id,
            Shown {
                record,
                handle: handle_of(record),
                made: now,
                checked: false,
                heading: state.rot[2],
            },
        );
    }
}

/// Where the character at `ped` is in the world: its matrix's position row
/// (+0x70) is inside a 32 m cell, whose number is the row's fourth lane.
fn position(ped: usize) -> Option<[f32; 3]> {
    use am_memscan::Memory;
    let mut b = [0u8; 16];
    if !am_memscan::SelfProcess.read(ped + 0x70, &mut b) {
        return None;
    }
    let word = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
    let local = [0, 1, 2].map(|i| f32::from_bits(word(i)));
    local
        .iter()
        .all(|v| v.is_finite())
        .then(|| crate::player::world(local, word(3), crate::car::CELL))
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// The handle of the character at `ped` (+0x9c).
fn handle_of(ped: usize) -> Option<u32> {
    use am_memscan::Memory;
    let mut b = [0u8; 4];
    am_memscan::SelfProcess
        .read(ped + 0x9c, &mut b)
        .then(|| u32::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_model_is_asked_for_once_and_waited_for_until_loaded() {
        let mut loads = Loads::<()>::default();
        let t0 = Instant::now();
        let asks = Cell::new(0);
        let ask = || {
            asks.set(asks.get() + 1);
            Some(())
        };
        let no_release = |_| panic!("released");
        assert_eq!(loads.step(7, t0, ask, |_| false, no_release), Load::Asked);
        for s in [1, 10, 59] {
            let at = t0 + Duration::from_secs(s);
            assert_eq!(loads.step(7, at, ask, |_| false, no_release), Load::Waiting);
        }
        let at = t0 + Duration::from_secs(59);
        assert_eq!(loads.step(7, at, ask, |_| true, no_release), Load::Loaded);
        assert_eq!(asks.get(), 1);
        assert!(loads.request(7).is_some());
    }

    #[test]
    fn a_model_loaded_already_is_ready_at_once() {
        let mut loads = Loads::<()>::default();
        let state = loads.step(7, Instant::now(), || Some(()), |_| true, |_| ());
        assert_eq!(state, Load::Loaded);
    }

    #[test]
    fn a_model_that_never_loads_is_given_up_once() {
        let mut loads = Loads::<()>::default();
        let t0 = Instant::now();
        let asks = Cell::new(0);
        let releases = Cell::new(0);
        let ask = || {
            asks.set(asks.get() + 1);
            Some(())
        };
        let release = |_| releases.set(releases.get() + 1);
        loads.step(7, t0, ask, |_| false, release);
        let late = t0 + LOAD_WITHIN;
        assert_eq!(loads.step(7, late, ask, |_| false, release), Load::GaveUp);
        for s in [1, 100] {
            let at = late + Duration::from_secs(s);
            assert_eq!(loads.step(7, at, ask, |_| true, release), Load::GivenUp);
        }
        assert_eq!((asks.get(), releases.get()), (1, 1));
        assert!(loads.request(7).is_none());
        // Other models are not held up.
        assert_eq!(loads.step(8, late, ask, |_| false, release), Load::Asked);
    }

    #[test]
    fn a_model_the_game_takes_no_request_for_is_not_asked_again() {
        let mut loads = Loads::<()>::default();
        let t0 = Instant::now();
        let asks = Cell::new(0);
        let ask = || {
            asks.set(asks.get() + 1);
            None
        };
        assert_eq!(loads.step(7, t0, ask, |_| true, |_| ()), Load::Refused);
        assert_eq!(loads.step(7, t0, ask, |_| true, |_| ()), Load::GivenUp);
        assert_eq!(asks.get(), 1);
    }

    #[test]
    fn requests_end_when_no_ped_needs_their_model() {
        let mut loads = Loads::<u32>::default();
        let t0 = Instant::now();
        for m in [1, 2, 3] {
            loads.step(m, t0, || Some(m * 10), |_| false, |_| ());
        }
        let mut ended = Vec::new();
        loads.keep(&HashSet::from([2]), |m, r| ended.push((m, r)));
        ended.sort();
        assert_eq!(ended, vec![(1, 10), (3, 30)]);
        assert!(loads.request(2).is_some());
        // Asked again later from the start, with a new wait.
        let at = t0 + LOAD_WITHIN;
        assert_eq!(
            loads.step(1, at, || Some(11), |_| false, |_| ()),
            Load::Asked
        );
    }

    #[test]
    fn the_request_block_is_the_size_the_game_allocates() {
        assert_eq!(std::mem::size_of::<Block>(), 0x18);
    }
}
