//! A test player without a second game: a character the game's own AI
//! walks and runs between points (real steps, turns, slopes), read each
//! frame as another player's state would be and handed to the remote
//! module, which shows its copy 2 m to the side. How far the copy is from
//! the character, after the offset, is how far other players' characters
//! are from where they really are (the debug menu's stand-ins, "an AI
//! player and its copy"; `AMERICANM_TEST_PED=npc`).

use std::sync::Mutex;

use crate::remote::Target;

/// The game's task functions (build b99f876b): a new task, "go to a point
/// and stand", the movement task that runs a move task, a new event, the
/// "give this task" event and handing an event to a character by handle.
const TASK_NEW: usize = 0x0130_ca10;
const GO_TO_POINT: usize = 0x038d_07d0;
const CONTROL_MOVEMENT: usize = 0x00a7_32d0;
const EVENT_NEW: usize = 0x0087_1a00;
const GIVE_TASK: usize = 0x0139_1aa0;
const ADD_EVENT: usize = 0x0101_0140;
/// The movement task's "keep running the move task" byte.
const CONTROL_KEEP: usize = 0x4d8;
/// The task slot a character's main task goes in.
const PRIMARY: u32 = 3;
/// A character's handle in its record.
const HANDLE: usize = 0x9c;

/// Where the copy is shown, beside the character (m, east).
const BESIDE: f32 = 2.0;
/// The points walked to: on a circle of this radius, a new one this often.
const RADIUS: f32 = 9.0;
const LEG: std::time::Duration = std::time::Duration::from_secs(6);

struct Npc {
    ped: usize,
    centre: [f32; 3],
    leg: u32,
    ordered: std::time::Instant,
    last: Option<([f32; 3], std::time::Instant)>,
    vel: [f32; 3],
    logged: std::time::Instant,
    gaps: Vec<f32>,
    /// The copy's last position and its distance walked since the log.
    copy_at: Option<[f32; 3]>,
    copy_walked: f32,
}

static NPC: Mutex<Option<Npc>> = Mutex::new(None);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(s: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(format!("npc: {}", s.trim_start_matches("npc: ")));
    }
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

#[repr(C, align(16))]
struct Vec4([f32; 4]);

/// Orders the character to go to `to`: walking at a move ratio of 1, running
/// at 2.
///
/// # Safety
/// `ped` is a live character, on the main thread.
pub unsafe fn go_to(image: usize, ped: usize, to: [f32; 3], ratio: f32) -> bool {
    // SAFETY: the caller's promise (a live record).
    let handle = unsafe { ((ped + HANDLE) as *const u32).read_volatile() };
    let f = |rva: usize| image + rva;
    // SAFETY: the game's own functions, called as the game calls them.
    unsafe {
        let new_task: extern "C" fn() -> usize = std::mem::transmute(f(TASK_NEW));
        let mover = new_task();
        let control = new_task();
        if mover == 0 || control == 0 {
            return false;
        }
        let target = Vec4([to[0], to[1], to[2], 0.0]);
        let go: extern "C" fn(usize, f32, f32, *const Vec4, f32, f32, u8) -> usize =
            std::mem::transmute(f(GO_TO_POINT));
        go(mover, ratio, 1.0, &target, 0.25, 1.0, 1);
        let ctl: extern "C" fn(usize, usize, usize, usize, usize, usize) -> usize =
            std::mem::transmute(f(CONTROL_MOVEMENT));
        ctl(control, 0, 0, 0, 0, mover);
        ((control + CONTROL_KEEP) as *mut u8).write(1);
        let new_event: extern "C" fn() -> usize = std::mem::transmute(f(EVENT_NEW));
        let ev = new_event();
        if ev == 0 {
            return false;
        }
        let give: extern "C" fn(usize, u32, usize, u8, u8, u8) -> usize =
            std::mem::transmute(f(GIVE_TASK));
        give(ev, PRIMARY, control, 0, 0, 0);
        let add: extern "C" fn(u32, usize, u8, u8) = std::mem::transmute(f(ADD_EVENT));
        add(handle, ev, 1, 1);
    }
    true
}

/// The character, once made.
pub fn ped() -> Option<usize> {
    NPC.lock().ok()?.as_ref().map(|n| n.ped)
}

/// One frame: makes the character the first time (6 m in front of the
/// player), gives it its next point when due, and returns its state as a
/// player's would be sent, moved [`BESIDE`].
///
/// # Safety
/// On the main thread with the world running.
pub unsafe fn step(image: usize, model: u32, player: &crate::player::Reading) -> Option<Target> {
    let mut g = NPC.lock().ok()?;
    let now = std::time::Instant::now();
    if g.is_none() {
        let (sh, ch) = player.heading.sin_cos();
        let at = [
            player.pos[0] - sh * 6.0,
            player.pos[1] + ch * 6.0,
            player.pos[2],
        ];
        let t = Target {
            pos: at,
            vel: [0.0; 3],
            heading: player.heading,
        };
        // SAFETY: the caller's promise.
        let ped = unsafe { crate::remote::create(image, model, None, &t) };
        note(format!("character {ped:#x} at {at:?}"));
        if ped == 0 {
            return None;
        }
        *g = Some(Npc {
            ped,
            centre: at,
            leg: 0,
            // The first order a little after it is made.
            ordered: now - LEG + std::time::Duration::from_secs(2),
            last: None,
            vel: [0.0; 3],
            logged: now,
            gaps: Vec::new(),
            copy_at: None,
            copy_walked: 0.0,
        });
    }
    let n = g.as_mut()?;
    if now.duration_since(n.ordered) >= LEG {
        n.ordered = now;
        n.leg += 1;
        let a = n.leg as f32 * 2.1;
        let to = [
            n.centre[0] + RADIUS * a.cos(),
            n.centre[1] + RADIUS * a.sin(),
            n.centre[2],
        ];
        let ratio = [1.0, 2.0, 3.0][n.leg as usize % 3];
        // SAFETY: a character we made, on the main thread.
        let ok = unsafe { go_to(image, n.ped, to, ratio) };
        note(format!(
            "npc: to ({:.1}, {:.1}) {}{}",
            to[0],
            to[1],
            if ratio > 1.0 { "running" } else { "walking" },
            if ok { "" } else { " (not given)" }
        ));
    }
    let r = crate::player::read_at(&am_memscan::SelfProcess, n.ped, &crate::player::B99F876B)?;
    // Velocity from positions 0.1 s or more apart, as the client sends it.
    match n.last {
        Some((p, t)) if now.duration_since(t).as_secs_f32() >= 0.1 => {
            let dt = now.duration_since(t).as_secs_f32();
            n.vel = std::array::from_fn(|i| (r.pos[i] - p[i]) / dt);
            n.last = Some((r.pos, now));
        }
        None => n.last = Some((r.pos, now)),
        _ => {}
    }
    Some(Target {
        pos: [r.pos[0] + BESIDE, r.pos[1], r.pos[2]],
        vel: n.vel,
        heading: r.heading,
    })
}

/// Compares the copy with the character (after the offset); logs the gaps
/// every 5 s: the median and the largest.
pub fn compare(copy: usize, npc: usize) {
    let l = &crate::player::B99F876B;
    let mem = &am_memscan::SelfProcess;
    let (Some(c), Some(p)) = (
        crate::player::read_at(mem, copy, l),
        crate::player::read_at(mem, npc, l),
    ) else {
        return;
    };
    let gap = (c.pos[0] - BESIDE - p.pos[0]).hypot(c.pos[1] - p.pos[1]);
    let Ok(mut g) = NPC.lock() else {
        return;
    };
    let Some(n) = g.as_mut() else {
        return;
    };
    n.gaps.push(gap);
    if let Some(a) = n.copy_at {
        n.copy_walked += (c.pos[0] - a[0]).hypot(c.pos[1] - a[1]);
    }
    n.copy_at = Some(c.pos);
    if n.logged.elapsed() >= std::time::Duration::from_secs(5) {
        n.logged = std::time::Instant::now();
        let mut v = std::mem::take(&mut n.gaps);
        v.sort_by(f32::total_cmp);
        if let (Some(mid), Some(max)) = (v.get(v.len() / 2), v.last()) {
            let speed = n.vel[0].hypot(n.vel[1]);
            let copy = std::mem::take(&mut n.copy_walked) / 5.0;
            note(format!(
                "copy behind by {mid:.2} m (median), {max:.2} m at most; npc at {speed:.1} m/s, copy averaged {copy:.1} m/s, height gap {:.2}",
                c.pos[2] - p.pos[2]
            ));
        }
    }
}
