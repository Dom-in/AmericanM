//! The local player's health, read with the title's own function on the
//! main thread (build b99f876b only), for the threads that cannot call it.

use std::sync::atomic::{AtomicU32, Ordering};

/// The title's "health of an entity" (the entity record) -> f32.
const GET_HEALTH: usize = 0x62_de50;

/// The title's "set a character's health" (record, health, flags).
const SET_HEALTH: usize = 0x191_d9b0;

/// The title's "put the local player back at a place" (a parameter block):
/// what it runs when it brings a dead player back. It restores the
/// character and moves it there.
const RESPAWN_AT: usize = 0x294_0880;

/// The parameter block of [`RESPAWN_AT`]: the place at +0, the heading
/// (degrees) at +0x34, options at +0x38 (bit 0 always set by the title).
/// Pointers at +0x20 and +0x28 stay null.
#[repr(C, align(16))]
struct RespawnAt {
    pos: [f32; 4],
    unknown: [f32; 4],
    refs: [usize; 2],
    zone: u32,
    heading: f32,
    options: u32,
    rest: [u8; 0x48],
}

/// A place to bring the player back to at the next frame.
static REVIVE: std::sync::Mutex<Option<([f32; 3], f32)>> = std::sync::Mutex::new(None);

/// f32 NaN bits: nothing.
const NONE: u32 = 0x7fc0_0000;
/// The last reading (f32 bits); NaN when there is no player.
static HEALTH: AtomicU32 = AtomicU32::new(NONE);
/// A health to set at the next frame (f32 bits); NaN for none.
static SET: AtomicU32 = AtomicU32::new(NONE);

/// Any entity's health ([`GET_HEALTH`] looks the entity's health part up
/// by its handle at +0x9c, as GET_ENTITY_HEALTH does).
///
/// # Safety
/// The title's main thread; `record` is a live entity of image `image`.
pub unsafe fn of(image: usize, record: usize) -> f32 {
    // SAFETY: the caller's promise.
    unsafe { std::mem::transmute::<usize, extern "C" fn(usize) -> f32>(image + GET_HEALTH)(record) }
}

/// Reads the local player's health now.
///
/// # Safety
/// The title's main thread, image `image` of build b99f876b.
pub unsafe fn tick(image: usize) {
    // SAFETY: the caller's promise; the global holds the player's record.
    let h = unsafe {
        let ped = ((image + crate::boot::LOCAL_PLAYER) as *const usize).read_volatile();
        if ped == 0 {
            f32::NAN
        } else {
            std::mem::transmute::<usize, extern "C" fn(usize) -> f32>(image + GET_HEALTH)(ped)
        }
    };
    HEALTH.store(h.to_bits(), Ordering::Relaxed);
    let revive = REVIVE.lock().ok().and_then(|mut r| r.take());
    if let Some((pos, heading)) = revive {
        let mut p = RespawnAt {
            pos: [pos[0], pos[1], pos[2], 0.0],
            unknown: [0.0; 4],
            refs: [0; 2],
            zone: 0,
            heading,
            options: 1,
            rest: [0; 0x48],
        };
        // SAFETY: the caller's promise; the block is laid out as the title
        // builds its own, aligned, and lives through the call.
        unsafe {
            std::mem::transmute::<usize, extern "C" fn(*mut RespawnAt)>(image + RESPAWN_AT)(&mut p);
        }
    }
    let want = f32::from_bits(SET.swap(NONE, Ordering::Relaxed));
    if want.is_finite() && h.is_finite() && h > 0.0 {
        // SAFETY: as above; a live player (its health was read).
        unsafe {
            let ped = ((image + crate::boot::LOCAL_PLAYER) as *const usize).read_volatile();
            std::mem::transmute::<usize, extern "C" fn(usize, f32, u32)>(image + SET_HEALTH)(
                ped, want, 0,
            );
        }
    }
}

/// The local player's health at the last frame, if there is a player.
pub fn get() -> Option<f32> {
    let h = f32::from_bits(HEALTH.load(Ordering::Relaxed));
    h.is_finite().then_some(h)
}

/// Sets the local player's health at the next frame (a script's
/// `SetEntityHealth`). A dead player stays dead: the game does not bring a
/// character back for its health.
pub fn set(health: f32) {
    if health.is_finite() {
        SET.store(health.max(0.0).to_bits(), Ordering::Relaxed);
    }
}

/// Brings the local player back at `pos` facing `heading` at the next frame,
/// dead or alive (a script's `NetworkResurrectLocalPlayer`).
pub fn revive(pos: [f32; 3], heading: f32) {
    if pos.iter().all(|v| v.is_finite())
        && heading.is_finite()
        && let Ok(mut r) = REVIVE.lock()
    {
        *r = Some((pos, heading));
    }
}

/// How long a player lies dead before the automatic respawn.
pub const AUTO_RESPAWN_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// The resources that turned the automatic respawn off.
static AUTO_OFF: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// `resource` turns the automatic respawn off (`on` false) or back on (also
/// when it stops). It is on while no resource has it off.
pub fn want_auto_respawn(resource: &str, on: bool) {
    let mut off = AUTO_OFF.lock().unwrap_or_else(|e| e.into_inner());
    off.retain(|r| r != resource);
    if !on {
        off.push(resource.to_owned());
    }
}

/// Whether a dead player comes back at the spawn point by itself.
pub fn auto_respawn() -> bool {
    AUTO_OFF.lock().map(|o| o.is_empty()).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_respawn_is_on_until_a_resource_turns_it_off() {
        assert!(auto_respawn());
        want_auto_respawn("a", false);
        want_auto_respawn("b", false);
        assert!(!auto_respawn());
        want_auto_respawn("a", true);
        assert!(!auto_respawn());
        want_auto_respawn("b", true);
        assert!(auto_respawn());
    }
}
