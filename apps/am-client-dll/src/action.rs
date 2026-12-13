//! Jumps, climbs, vaults and falls of the local player, read so they can be
//! sent with its state (build b99f876b).
//!
//! Three things are read every frame on the main thread:
//!
//! - The jump button. The position we read does not follow a jump's full
//!   height: in game (2026-12-13, five jumps) it rose only about 0.15 m
//!   over 0.6 s and came back, at 0.3-0.5 m/s. So a jump is the jump button
//!   (pad A, or its keys) pressed on foot, followed within [`ARM_FOR`] s by
//!   a rise of [`JUMP_RISE`] m. It lands when the height is back down (or
//!   settles higher, on a ledge). A rise faster than [`JUMP_UP`] m/s
//!   without the button is a jump too (a script's or the game's).
//! - The height alone for falls: down faster than [`FALL_DOWN`] m/s with
//!   no jump first; it ends when the height stops changing.
//! - The "action request" in the character's object. Found on this build
//!   by comparing the object frame by frame in game: when a vault or a
//!   climb starts, the game fills flags (+0x1b10), conditions (+0x1b28), a
//!   variant (+0x1b30) and a stage (+0x1b38) for a frame or two, with the
//!   point the action aims at (the top of the fence or ledge) at +0x1730.
//!   Between actions they are zero. A plain jump does not set them.
//!
//! Next to the request, +0x1b48 keeps the kind of the last action (-1
//! before any). It is only logged, to learn the kinds. In two game tests
//! (2026-12-13: falls, respawns, five real jumps) it stayed -1 and the
//! request 0: both belong to vaults and climbs, not jumps.
//!
//! A respawn puts the character a little above the ground and drops it
//! (seen: 1.5 m up in one frame): moves faster than a jump, a teleport, a
//! respawn or a revive make the reading settle for [`SETTLE`] first.
//!
//! `AMERICANM_ACTION_TRACE=1` logs, for 3 s after each jump press and
//! while in the air, every frame's reading and the small values that change
//! in the character's record, its object and its animation graph: the data
//! to find the game's own jump state.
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

/// In the character object: the request's flags (u32; 0 between actions).
const REQUEST_FLAGS: usize = 0x1b10;
/// The point the request aims at (x, y, z), in the world.
const REQUEST_TARGET: usize = 0x1730;
/// The kind of the last action (i32, -1 before any).
const LAST_KIND: usize = 0x1b48;

/// After the jump button, a rise of this much (m) within this long (s) is
/// the jump.
pub const JUMP_RISE: f32 = 0.04;
pub const ARM_FOR: f32 = 0.6;
/// Upward speed (m/s) that is a jump without the button: walking up stairs
/// stays well below.
pub const JUMP_UP: f32 = 2.5;
/// Downward speed (m/s) that is a fall when no jump came first.
pub const FALL_DOWN: f32 = -4.0;
/// In the air, back on the ground once the height changes slower than this
/// (m/s) ...
const LANDED: f32 = 0.5;
/// ... and it is back within this of where it left (m), or it went down
/// faster than [`FELL`] m/s, or the jump is [`LEDGE_AFTER`] s old (a jump
/// onto a ledge).
const BACK_DOWN: f32 = 0.03;
const FELL: f32 = -1.0;
const LEDGE_AFTER: f32 = 0.8;
/// The first frames of a jump can read a small speed: never landed sooner.
const MIN_AIR: f32 = 0.25;
/// The longest a jump lasts (s); a fall lasts until it lands.
const MAX_JUMP: f32 = 1.5;
const MAX_FALL: f32 = 20.0;
/// How long a climb or vault shows as climbing (s).
const CLIMB_FOR: f32 = 1.2;
/// A request aiming lower than this above the feet (m) is a vault (over a
/// fence), higher a climb (onto a ledge).
const VAULT_BELOW: f32 = 1.3;
/// Farther than this in one frame (m) is a teleport, not a move.
const TELEPORT: f32 = 4.0;
/// Faster than this up (m/s) is a placement, not a jump. The game's respawn
/// puts the character 1.5 m up in one frame (seen on 2026-12-13), which at
/// 8 frames a second is 12 m/s.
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
    /// `base`: the height it left from.
    Jump {
        age: f32,
        fell: bool,
        base: f32,
    },
    Fall {
        age: f32,
    },
    Climb {
        age: f32,
    },
}

/// The local player's movement, frame by frame.
#[derive(Debug, Clone)]
pub struct Detector {
    pos: Option<[f32; 3]>,
    vz: f32,
    air: Air,
    request: bool,
    /// Seconds still to settle (see [`SETTLE`]).
    quiet: f32,
    /// The jump button was pressed: how long ago (s), and the height then.
    armed: Option<(f32, f32)>,
}

impl Default for Detector {
    fn default() -> Self {
        Self {
            pos: None,
            vz: 0.0,
            air: Air::Ground,
            request: false,
            quiet: 0.0,
            armed: None,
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
    /// The jump button was pressed (on foot) since the last frame.
    pub jump_pressed: bool,
}

impl Detector {
    /// The character was put somewhere (a respawn, a teleport): it settles
    /// for [`SETTLE`] before actions are read again.
    pub fn settle(&mut self) {
        self.quiet = SETTLE;
        self.air = Air::Ground;
        self.vz = 0.0;
        self.armed = None;
    }

    /// For traces: the vertical speed, the time still to settle and the
    /// state in the air.
    pub fn describe(&self) -> String {
        format!(
            "vz {:.2} quiet {:.2} {:?} armed {:?}",
            self.vz, self.quiet, self.air, self.armed
        )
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
        let last_z = self.pos.map_or(z, |p| p[2]);
        let vz = (z - last_z) / dt;
        self.pos = Some(f.pos);
        if placed {
            self.settle();
        }
        if self.quiet > 0.0 {
            self.quiet -= dt;
            self.request = request;
            return None;
        }
        // At 60 frames a second, half the way to the new reading (one odd
        // frame is not a jump); at 30 or fewer (8 under the layer), all of
        // it, or a jump's first frames would be averaged away.
        self.vz += (vz - self.vz) * (dt * 30.0).min(1.0);
        let vz = self.vz;
        let new_request = request && !self.request;
        self.request = request;
        if new_request {
            self.armed = None;
            self.air = Air::Climb { age: 0.0 };
            return Some(match f.aim {
                Some(h) if h < VAULT_BELOW => action::VAULT,
                _ => action::CLIMB,
            });
        }
        match &mut self.air {
            Air::Ground => {
                if f.jump_pressed {
                    self.armed = Some((0.0, last_z));
                }
                let pressed_jump = match &mut self.armed {
                    Some((age, base)) => {
                        let base = *base;
                        *age += dt;
                        if z - base >= JUMP_RISE {
                            Some(base)
                        } else {
                            if *age > ARM_FOR {
                                self.armed = None;
                            }
                            None
                        }
                    }
                    None => None,
                };
                let base = pressed_jump.or((vz > JUMP_UP).then_some(last_z));
                if let Some(base) = base {
                    self.armed = None;
                    self.air = Air::Jump {
                        age: 0.0,
                        fell: false,
                        base,
                    };
                    return Some(action::JUMP);
                }
                if vz < FALL_DOWN {
                    self.armed = None;
                    self.air = Air::Fall { age: 0.0 };
                    return Some(action::FALL);
                }
                None
            }
            Air::Jump { age, fell, base } => {
                *age += dt;
                if vz < FELL {
                    *fell = true;
                }
                let down = z <= *base + BACK_DOWN;
                let landed =
                    *age >= MIN_AIR && vz.abs() < LANDED && (*fell || down || *age >= LEDGE_AFTER);
                if landed || *age >= MAX_JUMP {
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
    let (request, target, kind) = unsafe {
        if obj == 0 {
            (0, [0.0; 3], None)
        } else {
            let f = |o: usize| ((obj + o) as *const f32).read_volatile();
            (
                ((obj + REQUEST_FLAGS) as *const u32).read_volatile(),
                [
                    f(REQUEST_TARGET),
                    f(REQUEST_TARGET + 4),
                    f(REQUEST_TARGET + 8),
                ],
                Some(((obj + LAST_KIND) as *const i32).read_volatile()),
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
            jump_pressed,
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
                "trace {frame}: dt {dt:.3} z {:.3} {} request {request:#x} kind {kind:?} pressed {jump_pressed} buttons {:#06x} on foot {on_foot}",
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

    const DT: f32 = 1.0 / 60.0;

    fn run(d: &mut Detector, zs: impl IntoIterator<Item = f32>) -> Vec<u8> {
        zs.into_iter()
            .filter_map(|z| {
                d.frame(Frame {
                    dt: DT,
                    pos: [0.0, 0.0, z],
                    request: 0,
                    aim: None,
                    jump_pressed: false,
                })
            })
            .collect()
    }

    /// Heights of a jump from `z0`: up at 4.5 m/s, down by gravity, to the
    /// ground `land` metres higher, then a second standing there.
    fn jump(z0: f32, land: f32) -> Vec<f32> {
        let mut out = Vec::new();
        let mut t = 0.0f32;
        loop {
            t += DT;
            let z = z0 + 4.5 * t - 4.9 * t * t;
            if t > 0.3 && z <= z0 + land {
                break;
            }
            out.push(z);
        }
        out.extend(std::iter::repeat_n(z0 + land, 60));
        out
    }

    #[test]
    fn a_jump_starts_and_lands_once() {
        let mut d = Detector::default();
        let mut zs = vec![10.0; 70];
        zs.extend(jump(10.0, 0.0));
        assert_eq!(run(&mut d, zs), [action::JUMP, action::LAND]);
        assert_eq!(d.pose(), 0);
    }

    #[test]
    fn a_jump_onto_a_ledge_lands() {
        let mut d = Detector::default();
        let mut zs = vec![10.0; 70];
        zs.extend(jump(10.0, 0.8));
        assert_eq!(run(&mut d, zs), [action::JUMP, action::LAND]);
    }

    #[test]
    fn in_the_air_while_jumping() {
        let mut d = Detector::default();
        run(&mut d, [10.0; 70]);
        let up = jump(10.0, 0.0);
        run(&mut d, up[..10].iter().copied());
        assert_eq!(d.pose(), pose::IN_AIR);
    }

    #[test]
    fn stairs_and_teleports_are_no_jump() {
        let mut d = Detector::default();
        // Up stairs at 1.2 m/s for two seconds.
        let stairs: Vec<f32> = (0..120).map(|i| 10.0 + 1.2 * i as f32 * DT).collect();
        assert!(run(&mut d, stairs).is_empty());
        // Put 50 m higher, then standing.
        assert!(run(&mut d, [60.0; 30]).is_empty());
        assert_eq!(d.pose(), 0);
    }

    #[test]
    fn walking_off_a_roof_is_a_fall() {
        let mut d = Detector::default();
        let mut zs = vec![20.0; 70];
        let mut t = 0.0f32;
        while 20.0 - 4.9 * t * t > 5.0 {
            t += DT;
            zs.push(20.0 - 4.9 * t * t);
        }
        zs.extend([5.0; 30]);
        assert_eq!(run(&mut d, zs), [action::FALL, action::LAND]);
    }

    /// The heights read in game during a real jump (2026-12-13, the bot's
    /// log at 20 rows a second, about 3 rows per value), one per frame of
    /// 127 ms, with the jump button pressed on the first.
    const SEEN_JUMP: [f32; 11] = [
        4.91, 4.92, 4.96, 5.01, 5.05, 5.06, 5.05, 5.02, 4.97, 4.93, 4.91,
    ];

    fn slow_pressed(d: &mut Detector, zs: &[f32], pressed_at: Option<usize>) -> Vec<u8> {
        zs.iter()
            .enumerate()
            .filter_map(|(i, &z)| {
                d.frame(Frame {
                    dt: 0.127,
                    pos: [0.0, 0.0, z],
                    jump_pressed: pressed_at == Some(i),
                    ..Default::default()
                })
            })
            .collect()
    }

    #[test]
    fn a_real_jump_is_the_button_and_a_small_rise() {
        let mut d = Detector::default();
        slow(&mut d, &[4.91; 20]);
        let mut zs = SEEN_JUMP.to_vec();
        zs.extend([4.91; 6]);
        assert_eq!(
            slow_pressed(&mut d, &zs, Some(0)),
            [action::JUMP, action::LAND]
        );
        assert_eq!(d.pose(), 0);
        // In the air at the top.
        slow(&mut d, &[4.91; 4]);
        slow_pressed(&mut d, &SEEN_JUMP[..5], Some(0));
        assert_eq!(d.pose(), pose::IN_AIR);
    }

    #[test]
    fn the_same_rise_without_the_button_or_the_button_alone_is_no_jump() {
        let mut d = Detector::default();
        slow(&mut d, &[4.91; 20]);
        assert!(slow_pressed(&mut d, &SEEN_JUMP, None).is_empty());
        // Pressed in place (a menu, a wall): nothing rises.
        assert!(slow_pressed(&mut d, &[4.91; 10], Some(0)).is_empty());
        // Walking up stairs a second after the press: no jump.
        let stairs: Vec<f32> = (0..10).map(|i| 4.91 + 0.1 * i as f32).collect();
        assert!(slow(&mut d, &stairs).is_empty());
    }

    #[test]
    fn a_request_is_a_vault_or_a_climb_once() {
        let mut d = Detector::default();
        let at = |request, aim| Frame {
            dt: DT,
            pos: [0.0, 0.0, 10.0],
            request,
            aim,
            jump_pressed: false,
        };
        run(&mut d, [10.0; 70]);
        assert_eq!(d.frame(at(0, None)), None);
        assert_eq!(d.frame(at(0x140, Some(0.9))), Some(action::VAULT));
        // Still set the next frame: the same one.
        assert_eq!(d.frame(at(0x140, Some(0.9))), None);
        assert_eq!(d.pose(), pose::CLIMBING);
        assert_eq!(d.frame(at(0, None)), None);
        assert_eq!(d.frame(at(0x160, Some(2.1))), Some(action::CLIMB));
        assert_eq!(d.frame(at(0, None)), None);
        assert_eq!(d.frame(at(0x100, None)), Some(action::CLIMB));
        // Rising while climbing is the climb, not a jump.
        let up: Vec<f32> = (0..30).map(|i| 10.0 + 0.1 * i as f32).collect();
        assert!(run(&mut d, up).is_empty());
    }

    /// Frames 127 ms apart, as the game runs under the layer.
    fn slow(d: &mut Detector, zs: &[f32]) -> Vec<u8> {
        zs.iter()
            .filter_map(|&z| {
                d.frame(Frame {
                    dt: 0.127,
                    pos: [0.0, 0.0, z],
                    request: 0,
                    aim: None,
                    jump_pressed: false,
                })
            })
            .collect()
    }

    #[test]
    fn a_respawn_drop_is_no_jump_nor_fall() {
        // As seen in game: lying at 4.9, put at 6.44 by the respawn, then
        // dropped back onto the ground.
        let mut d = Detector::default();
        slow(&mut d, &[4.9; 20]);
        let got = slow(&mut d, &[6.44, 6.3, 5.9, 5.3, 4.9, 4.9, 4.9, 4.9, 4.9, 4.9]);
        assert!(got.is_empty(), "{got:?}");
        // Told of the respawn, even a gentler placement is no action.
        let mut d = Detector::default();
        slow(&mut d, &[4.9; 20]);
        d.settle();
        let got = slow(&mut d, &[5.3, 5.6, 5.4, 5.0, 4.9, 4.9, 4.9]);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(d.pose(), 0);
    }

    #[test]
    fn a_jump_at_eight_frames_a_second_is_seen() {
        let mut d = Detector::default();
        slow(&mut d, &[10.0; 20]);
        let zs: Vec<f32> = (1..=7)
            .map(|i| {
                let t = i as f32 * 0.127;
                (10.0 + 4.5 * t - 4.9 * t * t).max(10.0)
            })
            .chain([10.0; 8])
            .collect();
        assert_eq!(slow(&mut d, &zs), [action::JUMP, action::LAND]);
    }

    #[test]
    fn nothing_is_read_while_settling() {
        let mut d = Detector::default();
        // The first second after the first frame.
        let mut zs = vec![10.0; 5];
        zs.extend(jump(10.0, 0.0));
        let got = run(&mut d, zs);
        assert!(!got.contains(&action::JUMP), "{got:?}");
    }

    #[test]
    fn aim_is_relative_and_checked() {
        assert_eq!(aim_height([1.0, 2.0, 11.5], [1.0, 2.5, 10.0]), Some(1.5));
        for t in [[0.0; 3], [f32::NAN, 0.0, 0.0], [500.0, 0.0, 0.0]] {
            assert_eq!(aim_height(t, [1.0; 3]), None);
        }
    }
}
