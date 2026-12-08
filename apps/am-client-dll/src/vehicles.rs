//! Vehicles made by us in the game (build b99f876b only), for the server's
//! entities (#17). Experimental: `AMERICANM_VEHICLE_TEST=1` makes one car
//! next to the player once the world has settled.
//!
//! Found on build b99f876b: the title's own vehicle spawn (when a vehicle
//! arrives over its network) calls the vehicle factory 0xf3e640(model
//! index, x), which takes a slot in the vehicle pool (pointer at
//! 0xabbe8c8, 0x100-byte entities with type 2 at +0x30) and builds the
//! vehicle class the model's vehicle type asks for. It then registers the
//! vehicle with 0xf3dfb0(*0x99aad30, vehicle) and sets it up with
//! 0x2a6520(vehicle, &out, 2), as characters are.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use am_memscan::Memory;

const VEHICLE_POOL: usize = 0x0abb_e8c8;
const FACTORY: usize = 0x00f3_e640;
const SCENE: usize = 0x099a_ad30;
const SCENE_ADD: usize = 0x00f3_dfb0;
const SETUP: usize = 0x002a_6520;
/// What the character spawn uses to put an entity in the world.
const ADD_TO_WORLD: usize = 0x0128_ac60;
/// The title's create-from-description (room check, factory, register,
/// set up, then the description applied).
const CREATE_FROM_DESC: usize = 0x00f3_de40;
/// What the title's spawn calls next: (scene, vehicle, description, id).
const FINISH: usize = 0x00a7_e7e0;
const ENTITY_TYPE_VEHICLE: u8 = 2;

static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static DONE: AtomicBool = AtomicBool::new(false);

fn note(s: String) {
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

/// The vehicles in the pool now (entity addresses).
pub fn live(image: usize) -> Vec<usize> {
    let Some(pool) = read::<usize>(image + VEHICLE_POOL).filter(|p| *p != 0) else {
        return Vec::new();
    };
    let (Some(storage), Some(size), Some(cap), Some(flags), Some(occupied)) = (
        read::<usize>(pool),
        read::<u32>(pool + 8),
        read::<u32>(pool + 0xc),
        read::<usize>(pool + 0x28),
        read::<u32>(pool + 0x30),
    ) else {
        return Vec::new();
    };
    if storage == 0 || flags == 0 || occupied == 0 || !(0x80..=0x1000).contains(&size) {
        return Vec::new();
    }
    (0..cap.min(0x1_0000) as usize)
        .filter(|i| read::<u32>(flags + i * 4).is_some_and(|f| f & occupied == occupied))
        .map(|i| storage + i * size as usize)
        .filter(|v| read::<u8>(v + 0x30) == Some(ENTITY_TYPE_VEHICLE))
        .collect()
}

/// The experiment: once, a copy of a car already in the world (so its
/// model is loaded), put at `at`. On the game's main thread.
pub fn test_tick(
    image: usize,
    settled: bool,
    at: Option<[f32; 3]>,
    teleport: impl Fn(usize, [f32; 3]),
) {
    if !settled || DONE.load(Ordering::Relaxed) {
        return;
    }
    let Some(arg) = std::env::var("AMERICANM_VEHICLE_TEST")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
    else {
        DONE.store(true, Ordering::Relaxed);
        return;
    };
    let Some(at) = at else { return };
    DONE.store(true, Ordering::Relaxed);
    let cars = live(image);
    let Some(&sample) = cars.first() else {
        note("vehicle test: no vehicle in the pool to copy".into());
        return;
    };
    let Some(info) = read::<usize>(sample + 0x20) else {
        note("vehicle test: sample has no model".into());
        return;
    };
    let Some(index) = crate::remote::model_index_of(image, info) else {
        note(format!(
            "vehicle test: model info {info:#x} not in the pool"
        ));
        return;
    };
    note(format!(
        "vehicle test: {} vehicles in the pool; copying model index {index} ({:08x}), arg {arg}",
        cars.len(),
        read::<u32>(info + 0x60).unwrap_or(0)
    ));
    let via_desc = std::env::var_os("AMERICANM_VEHICLE_DESC").is_some();
    #[repr(C, align(16))]
    struct Desc([u8; 0x800]);
    let mut desc = Desc([0; 0x800]);
    let veh = if via_desc {
        let d = desc.0.as_mut_ptr() as usize;
        // SAFETY: our own zeroed block, then the title's create path with it.
        unsafe {
            ((d + 0x630) as *mut u32).write(index);
            ((d + 0x634) as *mut u32).write(arg);
            ((d + 0x690) as *mut u8).write(1);
            let create: extern "C" fn(usize) -> usize =
                std::mem::transmute(image + CREATE_FROM_DESC);
            let veh = create(d);
            let scene = read::<usize>(image + SCENE).unwrap_or(0);
            if veh != 0 && scene != 0 && std::env::var_os("AMERICANM_VEHICLE_FINISH").is_some() {
                let finish: extern "C" fn(usize, usize, usize, u32) =
                    std::mem::transmute(image + FINISH);
                finish(scene, veh, d, u32::MAX);
                note("vehicle test: finished as the title does".into());
            }
            veh
        }
    } else {
        // SAFETY: this build's functions, called as its own vehicle spawn calls
        // them, on the main thread.
        let veh = unsafe {
            let factory: extern "C" fn(u32, u32) -> usize = std::mem::transmute(image + FACTORY);
            factory(index, arg)
        };
        veh
    };
    if veh == 0 {
        note("vehicle test: the factory gave nothing".into());
        return;
    }
    note(format!(
        "vehicle test: made {veh:#x} (type {:?})",
        read::<u8>(veh + 0x30)
    ));
    // SAFETY: as above, with the vehicle the factory just made.
    if !via_desc {
        unsafe {
            let scene = read::<usize>(image + SCENE).unwrap_or(0);
            if scene != 0 {
                let add: extern "C" fn(usize, usize) = std::mem::transmute(image + SCENE_ADD);
                add(scene, veh);
            }
            #[repr(C, align(16))]
            struct Out([u8; 16]);
            let mut out = Out([0; 16]);
            let setup: extern "C" fn(usize, *mut Out, u32) -> usize =
                std::mem::transmute(image + SETUP);
            setup(veh, &mut out, 2);
            note("vehicle test: set up".into());
        }
    }
    // SAFETY: as above.
    unsafe {
        if std::env::var_os("AMERICANM_VEHICLE_ADD").is_some() {
            let add: extern "C" fn(usize, u32, u32) = std::mem::transmute(image + ADD_TO_WORLD);
            add(veh, 0, 0);
            note("vehicle test: added to the world".into());
        }
    }
    teleport(veh, [at[0] + 4.0, at[1] + 4.0, at[2] + 0.5]);
    note(format!(
        "vehicle test: placed at ({:.1}, {:.1}, {:.1}); {} vehicles now",
        at[0] + 4.0,
        at[1] + 4.0,
        at[2] + 0.5,
        live(image).len()
    ));
}

/// The title's spawn calls the create-from-description path here with the
/// description in rcx (`AMERICANM_VEHICLE_DUMP=1`: the first ones are saved
/// to logs/vehicle-desc-N.bin, to see what a real description holds).
const SPAWN_CALL_SITE: usize = 0x00c2_fa66;
const SPAWN_CALL_TARGET: usize = 0x0236_3cb0;
const DESC_LEN: usize = 0x700;
static DUMPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static IMAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

extern "C" fn spawn_spy(desc: usize) -> usize {
    let image = IMAGE.load(Ordering::Acquire);
    let n = DUMPS.fetch_add(1, Ordering::Relaxed);
    if n < 8
        && let Some(home) = std::env::var_os("AMERICANM_HOME")
    {
        let mut b = vec![0u8; DESC_LEN];
        if am_memscan::SelfProcess.read(desc, &mut b) {
            let _ = std::fs::write(
                std::path::Path::new(&home)
                    .join("logs")
                    .join(format!("vehicle-desc-{n}.bin")),
                &b,
            );
        }
    }
    // SAFETY: the call the title was making, with its own argument.
    let made = unsafe {
        let original: extern "C" fn(usize) -> usize =
            std::mem::transmute(image + SPAWN_CALL_TARGET);
        original(desc)
    };
    if n == 20 && std::env::var_os("AMERICANM_VEHICLE_CLONE").is_some() {
        clone_at_spawn(image, desc);
    }
    made
}

/// Installs the description dump when asked for. At start, before the
/// title runs its code.
pub fn install_dump(image: usize) -> Option<String> {
    std::env::var_os("AMERICANM_VEHICLE_DUMP")?;
    IMAGE.store(image, Ordering::Release);
    // SAFETY: this build's call site, patched before the title runs it.
    Some(
        match unsafe {
            crate::hook::redirect_call(
                image + SPAWN_CALL_SITE,
                image + SPAWN_CALL_TARGET,
                spawn_spy as *const () as usize,
            )
        } {
            Ok(()) => "vehicle descriptions are saved as vehicles spawn".into(),
            Err(e) => format!("vehicle description dump off: {e:?}"),
        },
    )
}

/// A second vehicle from the title's own description (its pointers are
/// valid during the call), moved next to the spawn point.
fn clone_at_spawn(image: usize, desc: usize) {
    let [x, y, z] = [-1816.5f32, -2000.5, 5.0];
    let pos_at = desc + 0x680;
    // SAFETY: the title's description, valid during its spawn call; its
    // position is put back before the title goes on with it.
    unsafe {
        let before = (pos_at as *const [f32; 4]).read_unaligned();
        (pos_at as *mut [f32; 4]).write_unaligned([x, y, z, before[3]]);
        let create: extern "C" fn(usize) -> usize = std::mem::transmute(image + SPAWN_CALL_TARGET);
        let veh = create(desc);
        note(format!("vehicle clone: made {veh:#x} at ({x}, {y}, {z})"));
        let scene = read::<usize>(image + SCENE).unwrap_or(0);
        if veh != 0 && scene != 0 {
            let finish: extern "C" fn(usize, usize, usize, u32) =
                std::mem::transmute(image + FINISH);
            finish(scene, veh, desc, u32::MAX);
            note("vehicle clone: finished".into());
        }
        (pos_at as *mut [f32; 4]).write_unaligned(before);
    }
}
