//! Other players, shown as characters in our world (build b99f876b).
//!
//! The session task stores each remote player's latest state with
//! [`set`]; the game's main thread calls [`tick`] from the boot hook, which
//! creates one character per remote player (the local player's own model)
//! and moves it to the latest state.
//!
//! Found on build b99f876b: the title's own character spawn (used when a
//! character arrives over its network) fills a creation block with
//! 0x9ac2e0(block, &model_index, &matrix), sets its kind fields and calls
//! 0x3b6a750(block), which returns the character, then puts it in the
//! world with 0x128ac60(character, 0, 0) and sets it up with
//! 0x2a6520(character, &out, 2). The kind byte at +8 must be 0x22
//! ("dressed"): then 0x3b6a750 gives the character the model's default
//! look and requests its assets; with any other kind it has no look and
//! is never drawn. The matrix is four rows
//! of four floats: right, forward, up and the world position. A model
//! index is the slot of the model's info in the model pool (base at
//! 0x76d5c98, slot size at 0x76d5ca0, slot-in-use bits at 0x76d5cc0).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use am_memscan::Memory;

const PED_PARAMS_INIT: usize = 0x009a_c2e0;
const PED_CREATE: usize = 0x03b6_a750;
/// What the title's spawn calls next with (character, 0, 0): puts it in the
/// world (until then it exists but is not drawn).
const PED_ADD_TO_WORLD: usize = 0x0128_ac60;
/// What the title's spawn calls after that with (character, &out, 2).
const PED_SETUP: usize = 0x002a_6520;
/// Creation kind: a character dressed in its model's default look.
const KIND_DRESSED: u8 = 0x22;
const MODEL_POOL: usize = 0x076d_5c98;
const MODEL_SLOT_SIZE: usize = 0x076d_5ca0;
const MODEL_SLOT_BITS: usize = 0x076d_5cc0;
/// Model indexes are 22 bits; all ones is "none".
const NO_MODEL: u32 = 0x3f_ffff;
/// Where we stop looking for a model (the pool is far smaller).
const MODEL_SCAN: u32 = 0x10_0000;
/// Where a model info keeps its name hash.
const MODEL_NAME: usize = 0x60;
/// The player model whose characters are drawn when made by us (the other
/// player model in this build, 0x01403c17 flags at +0x58 instead of
/// 0x01403c8f, makes characters that never are).
const REMOTE_MODEL_NAME: u32 = 0x3f95_9856;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub pos: [f32; 3],
    pub heading: f32,
}

struct State {
    /// Latest state of every remote player the server listed last.
    wanted: HashMap<u32, Target>,
    /// Characters we made, per remote player.
    peds: HashMap<u32, usize>,
    /// Where each character was last put (teleporting every frame keeps a
    /// character from being drawn, so it moves only when its player did).
    placed: HashMap<u32, [f32; 3]>,
    /// Characters whose state is yet to be checked (whether they are drawn),
    /// with their player and when they were made.
    fresh: Vec<(u32, usize, std::time::Instant)>,
    /// Characters made per remote player (one that isn't drawn is made again).
    tries: HashMap<u32, u32>,
    /// The local player's model index, once found (`NO_MODEL`: not found).
    model: Option<u32>,
    notes: Vec<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static IMAGE: AtomicUsize = AtomicUsize::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(|| State {
        wanted: HashMap::new(),
        peds: HashMap::new(),
        placed: HashMap::new(),
        fresh: Vec::new(),
        tries: HashMap::new(),
        model: None,
        notes: Vec::new(),
    });
    f(s)
}

/// The remote players the server listed, replacing the last list.
pub fn set(players: impl IntoIterator<Item = (u32, Target)>) {
    let list: HashMap<u32, Target> = players.into_iter().collect();
    with(|s| s.wanted = list);
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    with(|s| std::mem::take(&mut s.notes))
}

pub fn install(image: usize) {
    IMAGE.store(image, Ordering::Release);
}

fn read<T: Copy + Default>(at: usize) -> Option<T> {
    let mut b = vec![0u8; std::mem::size_of::<T>()];
    if !am_memscan::SelfProcess.read(at, &mut b) {
        return None;
    }
    // SAFETY: `b` holds size_of::<T>() bytes; T is plain data.
    Some(unsafe { (b.as_ptr() as *const T).read_unaligned() })
}

/// The model pool's slots in use, as (index, model info).
fn models(image: usize, notes: &mut Vec<String>) -> Vec<(u32, usize)> {
    let (Some(pool), Some(size), Some(bits)) = (
        read::<usize>(image + MODEL_POOL),
        read::<u32>(image + MODEL_SLOT_SIZE),
        read::<usize>(image + MODEL_SLOT_BITS),
    ) else {
        notes.push("model pool unreadable".into());
        return Vec::new();
    };
    if pool == 0 || size == 0 || bits == 0 {
        notes.push(format!("model pool empty ({pool:#x}, {size}, {bits:#x})"));
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0..MODEL_SCAN {
        let Some(byte) = read::<u8>(bits + (i / 8) as usize) else {
            break;
        };
        if byte >> (i % 8) & 1 == 0 {
            continue;
        }
        let Some(info) = read::<usize>(pool + i as usize * size as usize) else {
            break;
        };
        out.push((i, info));
    }
    out
}

/// The model for other players' characters: the one named
/// `REMOTE_MODEL_NAME`, else the local player's own (the pool slot holding
/// one of the pointers at the start of the character at `ped`).
fn remote_model(image: usize, ped: usize, notes: &mut Vec<String>) -> u32 {
    let all = models(image, notes);
    if let Some((i, _)) = all
        .iter()
        .find(|(_, info)| read::<u32>(info + MODEL_NAME) == Some(REMOTE_MODEL_NAME))
    {
        notes.push(format!("model for other players: {i:#x} (by name)"));
        return *i;
    }
    let mut fields = Vec::new();
    for off in (0x08..0x100).step_by(8) {
        if let Some(p) = read::<usize>(ped + off)
            && p > 0x10000
        {
            fields.push((off, p));
        }
    }
    for (i, info) in all {
        if let Some((off, _)) = fields.iter().find(|(_, p)| *p == info) {
            notes.push(format!(
                "model for other players: the local one, {i:#x} (field +{off:#x})"
            ));
            return i;
        }
    }
    notes.push("no model for other players in the model pool".into());
    NO_MODEL
}

#[repr(C, align(16))]
struct Matrix([f32; 16]);

fn matrix(t: &Target) -> Matrix {
    let (s, c) = t.heading.sin_cos();
    let [x, y, z] = t.pos;
    Matrix([
        c, s, 0.0, 0.0, // right
        -s, c, 0.0, 0.0, // forward
        0.0, 0.0, 1.0, 0.0, // up
        x, y, z, 1.0, // position
    ])
}

#[repr(C, align(16))]
struct Params([u8; 0x200]);

/// # Safety
/// On the game's main thread, with the world running.
unsafe fn create(image: usize, model: u32, t: &Target) -> usize {
    let mut p = Params([0; 0x200]);
    let at = p.0.as_mut_ptr() as usize;
    let m = matrix(t);
    // SAFETY: this build's functions, called as its own spawn calls them.
    unsafe {
        let init: extern "C" fn(usize, *const u32, *const Matrix) -> usize =
            std::mem::transmute(image + PED_PARAMS_INIT);
        init(at, &model, &m);
        (at as *mut u16).write(1);
        ((at + 4) as *mut u32).write(7);
        ((at + 8) as *mut u8).write(KIND_DRESSED);
        ((at + 0x60) as *mut u8).write(1);
        ((at + 0x64) as *mut u8).write(1);
        ((at + 0x69) as *mut u8).write(1);
        let create: extern "C" fn(usize) -> usize = std::mem::transmute(image + PED_CREATE);
        let ped = create(at);
        if ped != 0 {
            let add: extern "C" fn(usize, u32, u32) = std::mem::transmute(image + PED_ADD_TO_WORLD);
            add(ped, 0, 0);
            #[repr(C, align(16))]
            struct Out([u8; 16]);
            let mut out = Out([0; 16]);
            let setup: extern "C" fn(usize, *mut Out, u32) -> usize =
                std::mem::transmute(image + PED_SETUP);
            setup(ped, &mut out, 2);
        }
        ped
    }
}

/// How near the local player (m) another player has to be to get a
/// character: farther out the world isn't streamed in and it isn't drawn.
const NEAR: f32 = 120.0;
/// Characters made for one player before we give up on it being drawn.
const MAX_TRIES: u32 = 3;

/// On the game's main thread, every update once the world runs. `settled`:
/// the world around the local player has streamed in (characters made
/// before that aren't drawn), so new characters may be made.
pub fn tick(settled: bool, teleport: impl Fn(usize, [f32; 3])) {
    let image = IMAGE.load(Ordering::Acquire);
    if image == 0 {
        return;
    }
    with(|s| {
        // AMERICANM_TEST_PED=1: four stand-in remote players around the local
        // one (3 m north, east, south, west), to see characters with one game.
        if test_ped()
            && let Some(r) =
                crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
        {
            for (i, (dx, dy)) in [(0.0, 3.0), (3.0, 0.0), (0.0, -3.0), (-3.0, 0.0)]
                .into_iter()
                .enumerate()
            {
                let pos = [r.pos[0] + dx, r.pos[1] + dy, r.pos[2]];
                s.wanted.insert(
                    TEST_ID - i as u32,
                    Target {
                        pos,
                        heading: r.heading,
                    },
                );
            }
        }
        if s.wanted.is_empty() && s.peds.is_empty() {
            return;
        }
        if s.model.is_none() {
            let local = read::<usize>(image + crate::boot::LOCAL_PLAYER).unwrap_or(0);
            if local == 0 {
                return;
            }
            let found = remote_model(image, local, &mut s.notes);
            // AMERICANM_PED_MODEL=<hex>: the model for other players (testing).
            let over = std::env::var("AMERICANM_PED_MODEL")
                .ok()
                .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok());
            s.model = Some(over.unwrap_or(found));
        }
        let model = s.model.unwrap_or(NO_MODEL);
        if model == NO_MODEL {
            return;
        }
        // Where the local player is: the world is only streamed in around it.
        let here = crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
            .map(|r| r.pos);
        let near = |p: [f32; 3]| {
            here.is_some_and(|h| (0..3).map(|i| (h[i] - p[i]).powi(2)).sum::<f32>() < NEAR * NEAR)
        };
        let wanted: Vec<(u32, Target)> = s.wanted.iter().map(|(k, v)| (*k, *v)).collect();
        for (id, t) in wanted {
            match s.peds.get(&id) {
                // Stand-ins stay where they were made (AMERICANM_TEST_PED).
                Some(_) if id > TEST_ID - 4 => {}
                Some(&ped) => {
                    let moved = s
                        .placed
                        .get(&id)
                        .is_none_or(|p| (0..3).any(|i| (p[i] - t.pos[i]).abs() > 0.05));
                    if moved {
                        teleport(ped, t.pos);
                        s.placed.insert(id, t.pos);
                    }
                }
                // Not before the world around the player has streamed in,
                // not out of it, and not past the tries.
                None if !settled
                    || !near(t.pos)
                    || s.tries.get(&id).copied().unwrap_or(0) >= MAX_TRIES => {}
                None => {
                    // SAFETY: main thread, world running (the caller's promise).
                    let ped = unsafe { create(image, model, &t) };
                    s.notes.push(format!(
                        "player {id}: character {} at ({:.1}, {:.1}, {:.1})",
                        if ped == 0 {
                            "not made".to_string()
                        } else {
                            format!("{ped:#x}")
                        },
                        t.pos[0],
                        t.pos[1],
                        t.pos[2]
                    ));
                    if ped != 0 {
                        s.peds.insert(id, ped);
                        s.placed.insert(id, t.pos);
                        *s.tries.entry(id).or_insert(0) += 1;
                        s.fresh.push((id, ped, std::time::Instant::now()));
                    } else {
                        // Don't retry every frame.
                        s.model = Some(NO_MODEL);
                    }
                }
            }
        }
        // 5 s after it was made, whether a character is drawn (drawn ones have
        // +0x33 = 1, bit 0x20 at +0x34 and +0x94 = 0x20). One that isn't goes
        // below the map and is made again, a few times at most.
        let now = std::time::Instant::now();
        let (due, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut s.fresh)
            .into_iter()
            .partition(|(_, _, t)| now.duration_since(*t) > std::time::Duration::from_secs(5));
        s.fresh = wait;
        for (id, ped, _) in due {
            let b = |o: usize| read::<u8>(ped + o).unwrap_or(0);
            let drawn = b(0x34) & 0x20 != 0;
            s.notes.push(format!(
                "character {ped:#x} {}: +31 {:02x} +33 {:02x} +34 {:02x} +94 {:02x}",
                if drawn { "drawn" } else { "not drawn" },
                b(0x31),
                b(0x33),
                b(0x34),
                b(0x94),
            ));
            if !drawn && s.peds.get(&id) == Some(&ped) {
                teleport(ped, [0.0, 0.0, -500.0]);
                s.peds.remove(&id);
                s.placed.remove(&id);
            }
        }
        // Players who left: their character goes far below the map until
        // we can delete it.
        let gone: Vec<u32> = s
            .peds
            .keys()
            .filter(|k| !s.wanted.contains_key(k))
            .copied()
            .collect();
        for id in gone {
            s.placed.remove(&id);
            s.tries.remove(&id);
            if let Some(ped) = s.peds.remove(&id) {
                teleport(ped, [0.0, 0.0, -500.0]);
                s.notes.push(format!("player {id} left: character hidden"));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_faces_the_heading() {
        let m = matrix(&Target {
            pos: [1.0, 2.0, 3.0],
            heading: std::f32::consts::FRAC_PI_2,
        });
        // Heading is read back as atan2(-forward.x, forward.y).
        let h = (-m.0[4]).atan2(m.0[5]);
        assert!((h - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert_eq!(&m.0[12..15], &[1.0, 2.0, 3.0]);
    }
}

/// The first stand-in player's id (counting down; no server gives these out).
const TEST_ID: u32 = u32::MAX;

fn test_ped() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AMERICANM_TEST_PED").is_some_and(|v| v == "1"))
}
