//! Walk animation for the characters we move ourselves (other players).
//!
//! We place those characters every frame, so the game never sees them
//! asked to move: they slide in their standing pose. Two things make the
//! game play its own walk for them, both written every frame (this build,
//! b99f876b):
//!
//! - the character's desired move speed: three `{value, 0.5, kind, set}`
//!   records in its object, which the game turns into the speed parameter
//!   of the character's animation graph;
//! - three locomotion state values in that graph (1 standing, 2 moving),
//!   which the character's movement state machine switches on to leave
//!   its standing state.
//!
//! Either alone isn't enough: speed alone keeps the standing state, the
//! state alone walks at no speed (the standing pose).

/// Character handle to its object: `fn(handle: u32) -> *mut Object`.
const OBJECT_OF: usize = 0x04d9_f7c0;
/// Character handle to its animation instance: `fn(handle: u32) -> *mut`;
/// the parameter table is in the graph at +0x40.
const ANIMATION_OF: usize = 0x04e6_ea40;
const GRAPH: usize = 0x40;
/// In the graph: how many 16-slot groups the parameter table has, and
/// where they are. A group is 16 control bytes (top bit set: empty) and
/// 16 slots of `{key: u64, value: u32, _: u16, flags: u16}`.
const PARAM_GROUP_COUNT: usize = 0x2570;
const PARAM_GROUPS: usize = 0x2580;
const PARAM_GROUP_SIZE: usize = 0x110;
/// Groups we look through at most (a character has a few dozen).
const MAX_GROUPS: usize = 4096;

/// In the object: the desired move speed (m/s) and two derived values
/// (the same, scaled), each `{value: f32, 0.5, kind: u32, set: u32}`.
const DESIRED_SPEED: usize = 0x1490;
const DESIRED_SPEED_SCALED: [usize; 2] = [0x14c0, 0x14d0];
/// A plain f32 next to them, also the scaled speed.
const SPEED_SCALED: usize = 0x14a0;
/// The scaled values are this part of the speed (as the game has them).
const SCALE: f32 = 0.55;

/// The graph's locomotion state values (1 standing, 2 moving).
const LOCOMOTION_KEYS: [u64; 3] = [0xac15_dacc, 0xc303_d231, 0x8d02_39c3];

/// Below this horizontal speed (m/s) a character stands.
pub const MOVING: f32 = 0.2;

/// What to write for a character moving at `speed` (m/s, horizontal).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gait {
    speed: f32,
    scaled: f32,
    set: u32,
    state: u32,
}

fn gait(speed: f32) -> Gait {
    if speed.is_finite() && speed >= MOVING {
        let speed = speed.min(12.0);
        Gait {
            speed,
            scaled: speed * SCALE,
            set: 1,
            state: 2,
        }
    } else {
        Gait {
            speed: 0.0,
            scaled: 0.0,
            set: 0,
            state: 1,
        }
    }
}

/// Makes the character with record `ped` play the game's own walk at
/// `speed` (m/s), or stand when that's below [`MOVING`]. Returns false
/// when the character has no object or graph (not set up yet) or its
/// graph lacks one of the locomotion values.
///
/// # Safety
/// `ped` is a live character record we made, on the game's main thread
/// (the graph's table is written without its lock; the game's own
/// writers of these values run on that thread too).
pub unsafe fn walk(ped: usize, speed: f32) -> bool {
    let g = gait(speed);
    // SAFETY: the caller's promise; this build's lookups.
    unsafe {
        let handle = ((ped + 0x9c) as *const u32).read_volatile();
        let obj = object(ped);
        if obj == 0 {
            return false;
        }
        let record = |at: usize, value: f32, kind: Option<u32>| {
            ((obj + at) as *mut f32).write_volatile(value);
            if let Some(kind) = kind {
                ((obj + at + 8) as *mut u32).write_volatile(kind);
            }
            ((obj + at + 0xc) as *mut u32).write_volatile(g.set);
        };
        record(DESIRED_SPEED, g.speed, None);
        for at in DESIRED_SPEED_SCALED {
            record(at, g.scaled, Some(0));
        }
        ((obj + SPEED_SCALED) as *mut f32).write_volatile(g.scaled);
        let anim = crate::boot::call::<extern "C" fn(u32) -> usize>(ANIMATION_OF)(handle);
        if anim == 0 {
            return false;
        }
        let mut found = 0;
        for key in LOCOMOTION_KEYS {
            if let Some(slot) = param(anim + GRAPH, key) {
                ((slot + 8) as *mut u32).write_volatile(g.state);
                found += 1;
            }
        }
        found == LOCOMOTION_KEYS.len()
    }
}

/// The object of the character with record `ped` (0: none yet).
///
/// # Safety
/// `ped` is a live character record, on the game's main thread.
pub unsafe fn object(ped: usize) -> usize {
    // SAFETY: the caller's promise; this build's lookup.
    unsafe {
        let handle = ((ped + 0x9c) as *const u32).read_volatile();
        crate::boot::call::<extern "C" fn(u32) -> usize>(OBJECT_OF)(handle)
    }
}

/// The slot of `key` in a graph's parameter table, if it has one.
///
/// # Safety
/// `graph` is a live animation graph, on the main thread.
unsafe fn param(graph: usize, key: u64) -> Option<usize> {
    // SAFETY: the caller's promise; the table's layout in this build.
    unsafe {
        let groups = ((graph + PARAM_GROUP_COUNT) as *const u32).read_volatile() as usize;
        let base = ((graph + PARAM_GROUPS) as *const usize).read_volatile();
        if base == 0 || groups == 0 || groups > MAX_GROUPS {
            return None;
        }
        for gi in 0..groups {
            let group = base + gi * PARAM_GROUP_SIZE;
            for s in 0..16 {
                let used = ((group + s) as *const u8).read_volatile() & 0x80 == 0;
                let slot = group + 0x10 + s * 16;
                if used && (slot as *const u64).read_volatile() == key {
                    return Some(slot);
                }
            }
        }
    }
    None
}

/// Every parameter of the graph of the character with record `ped`, as
/// (key, value as u32); empty when it has no graph yet (for traces).
///
/// # Safety
/// As [`walk`].
pub unsafe fn graph_values(ped: usize) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    // SAFETY: the caller's promise; this build's lookup and table layout.
    unsafe {
        let handle = ((ped + 0x9c) as *const u32).read_volatile();
        let anim = crate::boot::call::<extern "C" fn(u32) -> usize>(ANIMATION_OF)(handle);
        if anim == 0 {
            return out;
        }
        let graph = anim + GRAPH;
        let groups = ((graph + PARAM_GROUP_COUNT) as *const u32).read_volatile() as usize;
        let base = ((graph + PARAM_GROUPS) as *const usize).read_volatile();
        if base == 0 || groups == 0 || groups > MAX_GROUPS {
            return out;
        }
        for gi in 0..groups {
            let group = base + gi * PARAM_GROUP_SIZE;
            for s in 0..16 {
                let used = ((group + s) as *const u8).read_volatile() & 0x80 == 0;
                let slot = group + 0x10 + s * 16;
                if used {
                    out.push((
                        (slot as *const u64).read_volatile(),
                        ((slot + 8) as *const u32).read_volatile(),
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_or_bad_speeds_stand() {
        for s in [0.0, 0.1, -3.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                gait(s),
                Gait {
                    speed: 0.0,
                    scaled: 0.0,
                    set: 0,
                    state: 1
                }
            );
        }
    }

    #[test]
    fn moving_sets_speed_and_state() {
        let g = gait(1.5);
        assert_eq!((g.speed, g.set, g.state), (1.5, 1, 2));
        assert!((g.scaled - 0.825).abs() < 1e-6);
        assert_eq!(gait(40.0).speed, 12.0);
    }
}
