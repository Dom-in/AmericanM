//! The local player's health, read with the title's own function on the
//! main thread (build b99f876b only), for the threads that cannot call it.

use std::sync::atomic::{AtomicU32, Ordering};

/// The title's "health of an entity" (the entity record) -> f32.
const GET_HEALTH: usize = 0x62_de50;

/// The title's "set a character's health" (record, health, flags).
const SET_HEALTH: usize = 0x191_d9b0;

/// f32 NaN bits: nothing.
const NONE: u32 = 0x7fc0_0000;
/// The last reading (f32 bits); NaN when there is no player.
static HEALTH: AtomicU32 = AtomicU32::new(NONE);
/// A health to set at the next frame (f32 bits); NaN for none.
static SET: AtomicU32 = AtomicU32::new(NONE);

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
