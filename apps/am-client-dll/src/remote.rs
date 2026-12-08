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
//! world with 0x128ac60(character, 0, 0). The matrix is four rows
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
const MODEL_POOL: usize = 0x076d_5c98;
const MODEL_SLOT_SIZE: usize = 0x076d_5ca0;
const MODEL_SLOT_BITS: usize = 0x076d_5cc0;
/// Model indexes are 22 bits; all ones is "none".
const NO_MODEL: u32 = 0x3f_ffff;
/// Where we stop looking for a model (the pool is far smaller).
const MODEL_SCAN: u32 = 0x10_0000;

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

/// The model index of the character at `ped`: the pool slot holding one of
/// the pointers at the start of the character (its model info).
fn model_of(image: usize, ped: usize, notes: &mut Vec<String>) -> u32 {
    let (Some(pool), Some(size), Some(bits)) = (
        read::<usize>(image + MODEL_POOL),
        read::<u32>(image + MODEL_SLOT_SIZE),
        read::<usize>(image + MODEL_SLOT_BITS),
    ) else {
        notes.push("model pool unreadable".into());
        return NO_MODEL;
    };
    if pool == 0 || size == 0 || bits == 0 {
        notes.push(format!("model pool empty ({pool:#x}, {size}, {bits:#x})"));
        return NO_MODEL;
    }
    let mut fields = Vec::new();
    for off in (0x08..0x100).step_by(8) {
        if let Some(p) = read::<usize>(ped + off)
            && p > 0x10000
        {
            fields.push((off, p));
        }
    }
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
        if let Some((off, _)) = fields.iter().find(|(_, p)| *p == info) {
            notes.push(format!("local model index {i:#x} (field +{off:#x})"));
            return i;
        }
    }
    notes.push("local model not found in the model pool".into());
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
        ((at + 8) as *mut u16).write(6);
        // As the title's script spawn sets it (0 leaves the character
        // without a look).
        ((at + 0x60) as *mut u8).write(1);
        ((at + 0x64) as *mut u8).write(1);
        ((at + 0x69) as *mut u8).write(1);
        let create: extern "C" fn(usize) -> usize = std::mem::transmute(image + PED_CREATE);
        let ped = create(at);
        if ped != 0 {
            let add: extern "C" fn(usize, u32, u32) = std::mem::transmute(image + PED_ADD_TO_WORLD);
            add(ped, 0, 0);
        }
        ped
    }
}

/// On the game's main thread, every update once the world runs.
pub fn tick(teleport: impl Fn(usize, [f32; 3])) {
    let image = IMAGE.load(Ordering::Acquire);
    if image == 0 {
        return;
    }
    with(|s| {
        // AMERICANM_TEST_PED=1: four stand-in remote players around the local
        // one (1.5 m north, east, south, west), to see characters with one game.
        if test_ped()
            && let Some(r) =
                crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
        {
            for (i, (dx, dy)) in [(0.0, 1.5), (1.5, 0.0), (0.0, -1.5), (-1.5, 0.0)]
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
            s.model = Some(model_of(image, local, &mut s.notes));
        }
        let model = s.model.unwrap_or(NO_MODEL);
        if model == NO_MODEL {
            return;
        }
        let wanted: Vec<(u32, Target)> = s.wanted.iter().map(|(k, v)| (*k, *v)).collect();
        for (id, t) in wanted {
            match s.peds.get(&id) {
                Some(&ped) => teleport(ped, t.pos),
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
                    } else {
                        // Don't retry every frame.
                        s.model = Some(NO_MODEL);
                    }
                }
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
