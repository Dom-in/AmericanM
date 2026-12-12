//! The server's peds (a resource's `CreatePed`) as characters in our world
//! (build b99f876b), made with the title's own character spawn, as other
//! players' characters are ([`crate::remote::create`]).
//!
//! A ped stands where the server has it, facing its heading, and is put
//! back there when the server moves it. Until the game is asked to walk or
//! drive them, they only stand.

use std::collections::HashMap;
use std::sync::Mutex;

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
    notes: Vec<String>,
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
    if wanted.is_empty() && s.shown.is_empty() {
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
    if !settled {
        return;
    }
    let here = crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
        .map(|r| r.pos);
    let now = std::time::Instant::now();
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
        *tries += 1;
        // SAFETY: on the main thread with the world running and settled.
        let record = unsafe { crate::remote::create(image, index, &target(&state)) };
        if record == 0 {
            s.notes
                .push(format!("ped {id}: the game made no character"));
            continue;
        }
        s.notes.push(format!(
            "ped {id} made ({model:#010x}) at ({:.1}, {:.1}, {:.1})",
            state.pos[0], state.pos[1], state.pos[2]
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
