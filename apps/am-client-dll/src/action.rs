//! Jumps, climbs, vaults and falls of the local player, read so they can be
//! sent with its state (build b99f876b).
//!
//! Read every frame on the main thread, from the character's object (the
//! one [`crate::anim::object`] gives):
//!
//! - Jumps, from the game's own jump state. Found with the action trace in
//!   game (2026-12-13, five jumps, identical each time): +0x1708 goes 0 -> 2
//!   one frame after the jump button and back to 0 on the landing frame
//!   (the whole jump, wind-up included); +0x1b8c goes 0 -> 1 when the feet
//!   leave the ground and back to 0 on the same landing frame. The height
//!   we read hardly shows a jump (about 0.15 m, starting 1 s after the
//!   press at 6 frames a second), so it is not used for jumps.
//! - Falls, from the height: down faster than [`FALL_DOWN`] m/s with no
//!   jump first; it ends when the height stops changing.
//! - Vaults and climbs, from the "action request": when one starts, the
//!   game fills flags (+0x1b10), conditions (+0x1b28), a variant (+0x1b30)
//!   and a stage (+0x1b38) for a frame or two, with the point it aims at
//!   (the top of the fence or ledge) at +0x1730. Between actions they are
//!   zero; a plain jump does not set them.
//!
//! Next to the request, +0x1b48 keeps the kind of the last action (-1
//! before any). It is only logged, to learn the kinds; it stayed -1 through
//! jumps, falls and respawns.
//!
//! A respawn puts the character a little above the ground and drops it
//! (seen: 1.5 m up in one frame): a teleport, a respawn, a revive or a move
//! faster than a jump make the reading settle for [`SETTLE`] first.
//!
//! `AMERICANM_ACTION_TRACE=1` logs, for 3 s after each jump button press
//! and while in the air, every frame's reading and the small values that
//! change in the character's record, its object and its animation graph.
//!
//! Other players' actions arrive with their states and are logged by the
//! remote module. Starting the same action on their characters is still to
//! be found: the game's task natives take a 16-byte entity reference (not a
//! plain handle) and give the task through 0x1a5f680 with a script task id
//! in r8d, but which of those natives is the jump or the climb is not
//! known on this build (their hashes differ from GTA V's). Writing the
//! request or the kind into a remote character's object starts nothing.

use std::sync::Mutex;

use am_protocol::{action, pose};

/// In the character object: the jump state (2 for the whole jump, else 0)
/// and "in the air" (1 from lift-off to landing, else 0), both u32.
const JUMPING: usize = 0x1708;
const JUMPING_ON: u32 = 2;
const IN_AIR: usize = 0x1b8c;
/// The request's flags (u32; 0 between actions).
const REQUEST_FLAGS: usize = 0x1b10;
/// The point the request aims at (x, y, z), in the world.
const REQUEST_TARGET: usize = 0x1730;
/// The kind of the last action (i32, -1 before any).
const LAST_KIND: usize = 0x1b48;

/// Downward speed (m/s) that is a fall when no jump came first.
pub const FALL_DOWN: f32 = -4.0;
/// A fall is over once the height changes slower than this (m/s).
const LANDED: f32 = 0.5;
/// The first frames of a fall can read a small speed: never landed sooner.
const MIN_AIR: f32 = 0.25;
/// The longest a jump or a fall lasts (s), in case its end is missed.
const MAX_JUMP: f32 = 10.0;
const MAX_FALL: f32 = 20.0;
/// How long a climb or vault shows as climbing (s).
const CLIMB_FOR: f32 = 1.2;
/// A request aiming lower than this above the feet (m) is a vault (over a
/// fence), higher a climb (onto a ledge).
const VAULT_BELOW: f32 = 1.3;
/// Farther than this in one frame (m) is a teleport, not a move.
const TELEPORT: f32 = 4.0;
/// Faster than this up (m/s) is a placement. The game's respawn puts the
/// character 1.5 m up in one frame (seen on 2026-12-13), which at 8 frames
/// a second is 12 m/s.
const PLACED_UP: f32 = 9.0;
/// After a teleport, a respawn or the first frame, the character settles
/// (drops onto the ground) for this long (s): no action is read then.
pub const SETTLE: f32 = 1.0;
/// Frames further apart than this (s) count as this long.
const MAX_DT: f32 = 0.25;

/// What the character is doing in the air.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Air {
    Ground,
    Jump { age: f32 },
    Fall { age: f32 },
    Climb { age: f32 },
}

/// The local player's movement, frame by frame.
#[derive(Debug, Clone)]
pub struct Detector {
    pos: Option<[f32; 3]>,
    vz: f32,
    air: Air,
    request: bool,
    jumping: bool,
    /// Seconds still to settle (see [`SETTLE`]).
    quiet: f32,
}

impl Default for Detector {
    fn default() -> Self {
        Self {
            pos: None,
            vz: 0.0,
            air: Air::Ground,
            request: false,
            jumping: false,
            quiet: 0.0,
        }
    }
}

/// One frame's reading of the local character.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Frame {
    /// Seconds since the last frame.
    pub dt: f32,
    /// The character's position (m).
    pub pos: [f32; 3],
    /// The request's flags, and how high above the feet it aims (m; None
    /// when it has no point).
    pub request: u32,
    pub aim: Option<f32>,
    /// The game's jump state is on, and its feet are off the ground.
    pub jumping: bool,
    pub in_air: bool,
}

impl Detector {
    /// The character was put somewhere (a respawn, a teleport): it settles
    /// for [`SETTLE`] before actions are read again.
    pub fn settle(&mut self) {
        self.quiet = SETTLE;
        self.air = Air::Ground;
        self.vz = 0.0;
    }

    /// For traces: the vertical speed, the time still to settle and the
    /// state in the air.
    pub fn describe(&self) -> String {
        format!("vz {:.2} quiet {:.2} {:?}", self.vz, self.quiet, self.air)
    }

    /// Takes one frame; returns the action that started in it, if any.
    pub fn frame(&mut self, f: Frame) -> Option<u8> {
        if !(f.dt > 0.0 && f.pos.iter().all(|v| v.is_finite())) {
            return None;
        }
        let dt = f.dt.min(MAX_DT);
        let z = f.pos[2];
        let request = f.request != 0;
        let placed = match self.pos {
            Some(p) => {
                let moved = (0..3)
                    .map(|i| (f.pos[i] - p[i]).powi(2))
                    .sum::<f32>()
                    .sqrt();
                moved > TELEPORT || (z - p[2]) / dt > PLACED_UP
            }
            None => true,
        };
        let vz = self.pos.map_or(0.0, |p| (z - p[2]) / dt);
        self.pos = Some(f.pos);
        if placed {
            self.settle();
        }
        let new_jump = f.jumping && !self.jumping;
        self.jumping = f.jumping;
        let new_request = request && !self.request;
        self.request = request;
        if self.quiet > 0.0 {
            self.quiet -= dt;
            return None;
        }
        // At 60 frames a second, half the way to the new reading (one odd
        // frame is not a fall); at 30 or fewer, all of it.
        self.vz += (vz - self.vz) * (dt * 30.0).min(1.0);
        let vz = self.vz;
        if new_request {
            self.air = Air::Climb { age: 0.0 };
            return Some(match f.aim {
                Some(h) if h < VAULT_BELOW => action::VAULT,
                _ => action::CLIMB,
            });
        }
        match &mut self.air {
            Air::Ground | Air::Fall { .. } if new_jump => {
                self.air = Air::Jump { age: 0.0 };
                Some(action::JUMP)
            }
            Air::Ground => {
                if vz < FALL_DOWN {
                    self.air = Air::Fall { age: 0.0 };
                    return Some(action::FALL);
                }
                None
            }
            Air::Jump { age } => {
                *age += dt;
                if (!f.jumping && !f.in_air) || *age >= MAX_JUMP {
                    self.air = Air::Ground;
                    return Some(action::LAND);
                }
                None
            }
            Air::Fall { age } => {
                *age += dt;
                if (*age >= MIN_AIR && vz.abs() < LANDED) || *age >= MAX_FALL {
                    self.air = Air::Ground;
                    return Some(action::LAND);
                }
                None
            }
            Air::Climb { age } => {
                *age += dt;
                if *age >= CLIMB_FOR {
                    self.air = Air::Ground;
                }
                None
            }
        }
    }

    /// Whether the character is in the air or climbing now.
    pub fn acting(&self) -> bool {
        self.air != Air::Ground
    }

    /// The [`pose`] bits for now.
    pub fn pose(&self) -> u8 {
        match self.air {
            Air::Ground => 0,
            Air::Jump { .. } | Air::Fall { .. } => pose::IN_AIR,
            Air::Climb { .. } => pose::CLIMBING,
        }
    }
}

/// A name for the log.
pub fn name(a: u8) -> &'static str {
    match a {
        action::JUMP => "jump",
        action::CLIMB => "climb",
        action::LAND => "land",
        action::FALL => "fall",
        action::VAULT => "vault",
        action::NONE => "none",
        _ => "unknown",
    }
}

#[derive(Default)]
struct Watch {
    detector: Detector,
    last: Option<std::time::Instant>,
    kind: Option<i32>,
    /// The jump button's press count last frame (`input::accepts`).
    presses: Option<u32>,
    /// Actions not yet handed to the sender, and the pose now.
    started: Vec<u8>,
    pose: u8,
    trace: Trace,
    notes: Vec<String>,
}

/// `AMERICANM_ACTION_TRACE=1`: what changed frame by frame.
#[derive(Default)]
struct Trace {
    /// Seconds still to log.
    left: f32,
    frame: u64,
    /// Last frame's record, object and graph values.
    record: Vec<u32>,
    object: Vec<u32>,
    graph: std::collections::HashMap<u64, u32>,
}

/// How much of the character record and object the trace compares (bytes;
/// the object is 0x6ef0 long in this build).
const TRACE_RECORD: usize = 0x2000;
const TRACE_OBJECT: usize = 0x6ef0;
/// How long the trace logs after a jump press (s).
const TRACE_FOR: f32 = 3.0;

fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AMERICANM_ACTION_TRACE").is_some_and(|v| v == "1"))
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Watch) -> R) -> R {
    let mut g = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Watch::default))
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    with(|w| std::mem::take(&mut w.notes))
}

/// For the sender: the actions started since the last call, oldest first,
/// and the pose now.
pub fn take() -> (Vec<u8>, u8) {
    with(|w| (std::mem::take(&mut w.started), w.pose))
}

/// The game or a script put the player somewhere (a respawn, a revive, a
/// teleport): the drop onto the ground that follows is no jump or fall.
pub fn settle() {
    with(|w| {
        w.detector.settle();
        w.pose = 0;
    });
}

/// `len` bytes at `at` as u32 words; empty if unreadable.
fn words(at: usize, len: usize) -> Vec<u32> {
    use am_memscan::Memory;
    let mut b = vec![0u8; len];
    if at == 0 || !am_memscan::SelfProcess.read(at, &mut b) {
        return Vec::new();
    }
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect()
}

/// Words that changed between two reads, both small (flags, states,
/// counts), as `+off:old>new`; at most 40.
fn small_changes(old: &[u32], new: &[u32]) -> Vec<String> {
    let small = |v: u32| v < 0x100 || v == u32::MAX;
    if old.len() != new.len() {
        return Vec::new();
    }
    old.iter()
        .zip(new)
        .enumerate()
        .filter(|(_, (o, n))| o != n && small(**o) && small(**n))
        .take(40)
        .map(|(i, (o, n))| format!("+{:x}:{}>{}", i * 4, *o as i32, *n as i32))
        .collect()
}

/// Every frame on the main thread: reads the local character.
///
/// # Safety
/// `ped` is the local player's live character record (or 0), on the main
/// thread.
pub unsafe fn watch(ped: usize, pos: [f32; 3]) {
    if ped == 0 {
        return;
    }
    // SAFETY: the caller's promise.
    let obj = unsafe { crate::anim::object(ped) };
    // SAFETY: fields of this build's character object.
    let (request, target, kind, jumping, in_air) = unsafe {
        if obj == 0 {
            (0, [0.0; 3], None, false, false)
        } else {
            let f = |o: usize| ((obj + o) as *const f32).read_volatile();
            let u = |o: usize| ((obj + o) as *const u32).read_volatile();
            (
                u(REQUEST_FLAGS),
                [
                    f(REQUEST_TARGET),
                    f(REQUEST_TARGET + 4),
                    f(REQUEST_TARGET + 8),
                ],
                Some(((obj + LAST_KIND) as *const i32).read_volatile()),
                u(JUMPING) == JUMPING_ON,
                u(IN_AIR) == 1,
            )
        }
    };
    // The jump button: pad A (keys included), counted by the pad hook.
    let presses = crate::input::accepts();
    let on_foot = crate::input::context() == crate::input::Context::OnFoot;
    let trace = tracing();
    // SAFETY: the caller's promise (the trace only reads).
    let graph = if trace {
        unsafe { crate::anim::graph_values(ped) }
    } else {
        Vec::new()
    };
    let now = std::time::Instant::now();
    with(|w| {
        let dt = w.last.map_or(0.0, |l| now.duration_since(l).as_secs_f32());
        w.last = Some(now);
        let jump_pressed = on_foot && w.presses.is_some_and(|p| p != presses);
        w.presses = Some(presses);
        if kind != w.kind {
            if let (Some(old), Some(new)) = (w.kind, kind) {
                w.notes.push(format!(
                    "local action kind {old} -> {new} at z {:.2}",
                    pos[2]
                ));
            }
            w.kind = kind;
        }
        let aim = aim_height(target, pos);
        let started = w.detector.frame(Frame {
            dt,
            pos,
            request,
            aim,
            jumping,
            in_air,
        });
        w.pose = w.detector.pose();
        if let Some(a) = started {
            w.notes.push(format!(
                "local {} at ({:.1}, {:.1}, {:.2}), request {request:#x}, aim {aim:?}, kind {kind:?}",
                name(a),
                pos[0],
                pos[1],
                pos[2]
            ));
            w.started.push(a);
            // Nobody takes them before a session starts.
            if w.started.len() > 16 {
                w.started.remove(0);
            }
        }
        if !trace {
            return;
        }
        let t = &mut w.trace;
        t.frame += 1;
        if jump_pressed {
            t.left = TRACE_FOR;
        }
        if w.detector.acting() {
            t.left = t.left.max(0.5);
        }
        let record = words(ped, TRACE_RECORD);
        let object = words(obj, TRACE_OBJECT);
        let graph: std::collections::HashMap<u64, u32> = graph.into_iter().collect();
        if t.left > 0.0 {
            t.left -= dt;
            let frame = t.frame;
            w.notes.push(format!(
                "trace {frame}: dt {dt:.3} z {:.3} {} request {request:#x} kind {kind:?} jumping {jumping} in air {in_air} pressed {jump_pressed} buttons {:#06x} on foot {on_foot}",
                pos[2],
                w.detector.describe(),
                crate::input::last_buttons()
            ));
            for (what, old, new) in [
                ("record", &t.record, &record),
                ("object", &t.object, &object),
            ] {
                let c = small_changes(old, new);
                if !c.is_empty() {
                    w.notes
                        .push(format!("trace {frame} {what}: {}", c.join(" ")));
                }
            }
            let mut g: Vec<String> = graph
                .iter()
                .filter_map(|(k, v)| {
                    let o = t.graph.get(k)?;
                    (o != v).then(|| format!("{k:x}:{o:#x}>{v:#x}"))
                })
                .take(40)
                .collect();
            g.sort();
            if !g.is_empty() {
                w.notes
                    .push(format!("trace {frame} graph: {}", g.join(" ")));
            }
        }
        t.record = record;
        t.object = object;
        t.graph = graph;
    });
}

/// How high above `pos` (m) a request's point is; None when it has none
/// (zero, not finite or far away).
fn aim_height(target: [f32; 3], pos: [f32; 3]) -> Option<f32> {
    let usable = target.iter().all(|v| v.is_finite())
        && target.iter().any(|v| *v != 0.0)
        && (0..3).all(|i| (target[i] - pos[i]).abs() < 10.0);
    usable.then(|| target[2] - pos[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame 160 ms after the last (6 frames a second, as in game).
    const DT: f32 = 0.16;

    fn frame(z: f32, jumping: bool, in_air: bool) -> Frame {
        Frame {
            dt: DT,
            pos: [0.0, 0.0, z],
            jumping,
            in_air,
            ..Default::default()
        }
    }

    fn run(d: &mut Detector, frames: impl IntoIterator<Item = Frame>) -> Vec<u8> {
        frames.into_iter().filter_map(|f| d.frame(f)).collect()
    }

    /// Standing, no flags.
    fn stand(z: f32, n: usize) -> Vec<Frame> {
        vec![frame(z, false, false); n]
    }

    /// A jump as the trace saw it (2026-12-13): the jump state on a frame
    /// after the press, a wind-up of about 7 frames, lift-off (in the air)
    /// and about 0.15 m up, then both off on the landing frame.
    fn seen_jump() -> Vec<Frame> {
        let mut out = vec![frame(4.90, false, false)];
        out.extend(vec![frame(4.90, true, false); 6]);
        for z in [4.92, 4.96, 5.01, 5.05, 5.06, 5.05, 5.02, 4.97, 4.93] {
            out.push(frame(z, true, true));
        }
        out.extend(stand(4.90, 5));
        out
    }

    /// A ready detector (past the first second's settling).
    fn ready(z: f32) -> Detector {
        let mut d = Detector::default();
        run(&mut d, stand(z, 10));
        d
    }

    #[test]
    fn a_jump_is_the_games_jump_state() {
        let mut d = ready(4.90);
        let jump = seen_jump();
        let got: Vec<(usize, u8)> = jump
            .iter()
            .enumerate()
            .filter_map(|(i, f)| d.frame(*f).map(|a| (i, a)))
            .collect();
        // Jump when the state comes on, land when it goes off.
        assert_eq!(got, [(1, action::JUMP), (16, action::LAND)]);
        assert_eq!(d.pose(), 0);
        // In the air through the wind-up and the flight.
        let mut d = ready(4.90);
        run(&mut d, jump[..10].iter().copied());
        assert_eq!(d.pose(), pose::IN_AIR);
    }

    #[test]
    fn heights_alone_are_no_jump() {
        let mut d = ready(4.90);
        // The same rise and fall without the game's jump state.
        let hump: Vec<Frame> = seen_jump()
            .into_iter()
            .map(|f| frame(f.pos[2], false, false))
            .collect();
        assert!(run(&mut d, hump).is_empty());
        // Up stairs, and put 50 m higher.
        let stairs: Vec<Frame> = (0..20)
            .map(|i| frame(4.9 + 0.2 * i as f32, false, false))
            .collect();
        assert!(run(&mut d, stairs).is_empty());
        assert!(run(&mut d, stand(60.0, 10)).is_empty());
        assert_eq!(d.pose(), 0);
    }

    fn drop_from(z0: f32, z1: f32, jumping: bool) -> Vec<Frame> {
        let mut out = Vec::new();
        let mut t = 0.0f32;
        while z0 - 4.9 * t * t > z1 {
            t += DT;
            let z = (z0 - 4.9 * t * t).max(z1);
            out.push(frame(z, jumping, true));
        }
        out.extend(stand(z1, 5));
        out
    }

    #[test]
    fn walking_off_a_roof_is_a_fall() {
        let mut d = ready(20.0);
        // In the air, but no jump state: a fall, from the height.
        assert_eq!(
            run(&mut d, drop_from(20.0, 5.0, false)),
            [action::FALL, action::LAND]
        );
    }

    #[test]
    fn jumping_off_a_roof_is_one_jump() {
        let mut d = ready(20.0);
        let mut frames = vec![frame(20.0, true, false)];
        frames.extend(drop_from(20.0, 5.0, true));
        assert_eq!(run(&mut d, frames), [action::JUMP, action::LAND]);
    }

    #[test]
    fn a_respawn_drop_is_nothing() {
        // As seen in game: lying at 4.9, put at 6.44 by the respawn, then
        // dropped back onto the ground.
        let mut d = ready(4.9);
        let drop: Vec<Frame> = [6.44, 6.3, 5.9, 5.3, 4.9, 4.9, 4.9, 4.9, 4.9]
            .into_iter()
            .map(|z| frame(z, false, true))
            .collect();
        assert!(run(&mut d, drop).is_empty());
        // Told of the respawn: even the jump state is ignored while it
        // settles.
        let mut d = ready(4.9);
        d.settle();
        let got = run(&mut d, [frame(5.3, true, true), frame(4.9, false, false)]);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(d.pose(), 0);
    }

    #[test]
    fn a_request_is_a_vault_or_a_climb_once() {
        let mut d = ready(10.0);
        let at = |request, aim| Frame {
            dt: DT,
            pos: [0.0, 0.0, 10.0],
            request,
            aim,
            ..Default::default()
        };
        assert_eq!(d.frame(at(0x140, Some(0.9))), Some(action::VAULT));
        // Still set the next frame: the same one.
        assert_eq!(d.frame(at(0x140, Some(0.9))), None);
        assert_eq!(d.pose(), pose::CLIMBING);
        assert_eq!(d.frame(at(0, None)), None);
        assert_eq!(d.frame(at(0x160, Some(2.1))), Some(action::CLIMB));
        assert_eq!(d.frame(at(0, None)), None);
        assert_eq!(d.frame(at(0x100, None)), Some(action::CLIMB));
    }

    #[test]
    fn aim_is_relative_and_checked() {
        assert_eq!(aim_height([1.0, 2.0, 11.5], [1.0, 2.5, 10.0]), Some(1.5));
        for t in [[0.0; 3], [f32::NAN, 0.0, 0.0], [500.0, 0.0, 0.0]] {
            assert_eq!(aim_height(t, [1.0; 3]), None);
        }
    }
}
