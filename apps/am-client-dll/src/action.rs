//! Movement actions (vaults and climbs) of the local player's character,
//! read so they can be sent to other players (build b99f876b).
//!
//! When the player's character starts a vault or a climb, the game fills
//! a small request in the character's object for a frame or two: flags,
//! conditions, a variant and a stage, plus the point the action aims at
//! (the top of the fence or ledge) and a direction. Between actions they
//! are all zero. A field next to them keeps the kind of the last action.
//! A plain jump does not go through this request (checked in game: the
//! request stays zero and the kind unchanged).
//!
//! [`watch`] reads the local request every frame and numbers each new one;
//! it is sent with the player's state and arrives on the other clients.
//!
//! What does not work yet: other players' characters do not act on the
//! request. Written into a remote character's object it stays there and
//! the game never takes it (that character has no player task reading
//! it), so [`play`] only writes it when AMERICANM_ACTION_PLAY is set, for
//! experiments. Starting the action on a remote character needs the game's
//! own action start, still to be found.
//!
//! AMERICANM_ACTION_LOG=1 logs the request block frame by frame, the local
//! character's small integer fields and graph values that change, the pad
//! buttons, and the state of characters a request was written to.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// In the character object: the request (u32 each).
const FLAGS: usize = 0x1b10;
const CONDITIONS: usize = 0x1b28;
const VARIANT: usize = 0x1b30;
const STAGE: usize = 0x1b38;
/// The kind of the last action (i32, -1 before any).
const LAST_KIND: usize = 0x1b48;
/// A counter the game writes when an action starts.
const STAMP: usize = 0x1b5c;
/// The action's aim: a world point (x, y, z, w) then a direction (x, y, z).
const TARGET: usize = 0x1730;
const DIRECTION: usize = 0x1740;
/// The current locomotion state object (its name hash at +8).
const MOTION: usize = 0x2c60;

/// A movement action as the game requested it. The target is relative to
/// the character's position, so it can be replayed where another
/// character stands.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Request {
    pub flags: u32,
    pub conditions: u32,
    pub variant: u32,
    pub stage: u32,
    pub target: Option<[f32; 3]>,
    pub direction: [f32; 3],
}

/// The request from raw fields: none while the flags are zero. A target
/// that is zero or not finite is none.
pub fn request(
    fields: [u32; 4],
    target: [f32; 3],
    direction: [f32; 3],
    pos: [f32; 3],
) -> Option<Request> {
    let [flags, conditions, variant, stage] = fields;
    if flags == 0 {
        return None;
    }
    let usable = target.iter().all(|v| v.is_finite())
        && target.iter().any(|v| *v != 0.0)
        && (0..3).all(|i| (target[i] - pos[i]).abs() < 50.0);
    Some(Request {
        flags,
        conditions,
        variant,
        stage,
        target: usable.then(|| std::array::from_fn(|i| target[i] - pos[i])),
        direction: if direction.iter().all(|v| v.is_finite()) {
            direction
        } else {
            [0.0; 3]
        },
    })
}

/// Numbers new requests: a request seen after a frame without one is a new
/// action.
#[derive(Debug, Default)]
pub struct Counter {
    id: u8,
    active: bool,
    latest: Option<(u8, Request)>,
}

impl Counter {
    /// This frame's request (None: no action starting). Returns the new
    /// action's number when one started.
    pub fn frame(&mut self, now: Option<Request>) -> Option<u8> {
        let started = match (now, self.active) {
            (Some(r), false) => {
                self.id = self.id.wrapping_add(1);
                self.latest = Some((self.id, r));
                Some(self.id)
            }
            _ => None,
        };
        self.active = now.is_some();
        started
    }

    pub fn latest(&self) -> Option<(u8, Request)> {
        self.latest
    }
}

/// An action as sent.
pub fn to_wire(id: u8, r: &Request) -> am_protocol::Action {
    am_protocol::Action {
        id,
        flags: r.flags,
        conditions: r.conditions,
        variant: r.variant,
        stage: r.stage,
        target: r.target.and_then(am_protocol::Action::encode_target),
        direction: am_protocol::Action::encode_direction(r.direction),
    }
}

/// An action as received.
pub fn from_wire(a: &am_protocol::Action) -> (u8, Request) {
    (
        a.id,
        Request {
            flags: a.flags,
            conditions: a.conditions,
            variant: a.variant,
            stage: a.stage,
            target: a.target_m(),
            direction: a.direction_unit(),
        },
    )
}

/// How long an action is still sent after it started: states are
/// datagrams and may be lost, so a few carry it.
pub const SEND_FOR: Duration = Duration::from_millis(400);

struct Watch {
    counter: Counter,
    started: Option<Instant>,
    frame: u64,
    obj: usize,
    /// Last logged (kind, motion hash) of the local character.
    seen: Option<(i32, u32)>,
    /// Frames still to log after a request was seen.
    tail: u32,
    /// Characters an action was played on: frames still to log, and the
    /// last line logged for each.
    followed: HashMap<usize, (u32, String)>,
    /// The local height last logged.
    z: f32,
    /// The local graph's small integer parameters, and the object's small
    /// dwords, last tick (logging only).
    ints: HashMap<u64, u32>,
    words: Vec<u32>,
    notes: Vec<String>,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Watch) -> R) -> R {
    let mut g = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Watch {
        counter: Counter::default(),
        started: None,
        frame: 0,
        obj: 0,
        seen: None,
        tail: 0,
        followed: HashMap::new(),
        z: 0.0,
        ints: HashMap::new(),
        words: Vec::new(),
        notes: Vec::new(),
    }))
}

fn logging() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AMERICANM_ACTION_LOG").is_some_and(|v| v == "1"))
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    with(|w| std::mem::take(&mut w.notes))
}

/// The local player's latest action while it is still to be sent.
pub fn to_send() -> Option<(u8, Request)> {
    with(|w| {
        let fresh = w.started.is_some_and(|t| t.elapsed() <= SEND_FOR);
        if fresh { w.counter.latest() } else { None }
    })
}

/// The latest action of the local player and when it started (stand-ins
/// replay it).
pub fn latest() -> Option<(u8, Request)> {
    with(|w| w.counter.latest())
}

/// # Safety
/// `obj` is a live character object, on the main thread.
unsafe fn read_request(obj: usize, pos: [f32; 3]) -> Option<Request> {
    // SAFETY: the caller's promise; fields of this build's object.
    unsafe {
        let u = |o: usize| ((obj + o) as *const u32).read_volatile();
        let f = |o: usize| ((obj + o) as *const f32).read_volatile();
        request(
            [u(FLAGS), u(CONDITIONS), u(VARIANT), u(STAGE)],
            [f(TARGET), f(TARGET + 4), f(TARGET + 8)],
            [f(DIRECTION), f(DIRECTION + 4), f(DIRECTION + 8)],
            pos,
        )
    }
}

/// The kind of the last action and the locomotion state's name hash.
///
/// # Safety
/// As [`read_request`].
unsafe fn status(obj: usize) -> (i32, u32) {
    // SAFETY: the caller's promise.
    unsafe {
        let kind = ((obj + LAST_KIND) as *const i32).read_volatile();
        let state = ((obj + MOTION) as *const usize).read_volatile();
        let hash = if state > 0x10000 {
            ((state + 8) as *const u32).read_volatile()
        } else {
            0
        };
        (kind, hash)
    }
}

/// The non-zero dwords of the request area, as `+off=value`.
///
/// # Safety
/// As [`read_request`].
unsafe fn dump(obj: usize) -> String {
    let mut out = Vec::new();
    for o in (0x1b00..0x1c00)
        .step_by(4)
        .chain((0x1730..0x1750).step_by(4))
    {
        // SAFETY: the caller's promise; inside the object.
        let v = unsafe { ((obj + o) as *const u32).read_volatile() };
        if v != 0 {
            out.push(format!("+{o:x}={v:x}"));
        }
    }
    out.join(" ")
}

/// Every frame on the main thread: reads the local character's request.
///
/// # Safety
/// `ped` is the local player's live character record (or 0), on the main
/// thread.
pub unsafe fn watch(ped: usize, pos: [f32; 3]) {
    with(|w| {
        w.frame += 1;
        if ped == 0 {
            return;
        }
        // SAFETY: the caller's promise.
        let obj = unsafe { crate::anim::object(ped) };
        if obj == 0 {
            return;
        }
        w.obj = obj;
        // SAFETY: as above.
        let now = unsafe { read_request(obj, pos) };
        if let Some(id) = w.counter.frame(now) {
            w.started = Some(Instant::now());
            if let Some(r) = now {
                w.notes.push(format!(
                    "local action {id}: flags {:x} conditions {:x} variant {:x} stage {} target {:?}",
                    r.flags, r.conditions, r.variant, r.stage, r.target
                ));
            }
        }
        if !logging() {
            return;
        }
        let frame = w.frame;
        if now.is_some() {
            w.tail = 3;
        }
        // SAFETY: as above.
        unsafe { log_changes(w, ped, obj, frame) };
        let buttons = crate::input::take_buttons();
        if buttons != 0 || (pos[2] - w.z).abs() > 0.05 {
            w.z = pos[2];
            w.notes.push(format!(
                "frame {frame} local z {:.2} pad {buttons:04x}",
                pos[2]
            ));
        }
        if w.tail > 0 {
            w.tail -= 1;
            // SAFETY: as above.
            let d = unsafe { dump(obj) };
            w.notes
                .push(format!("frame {frame} local z {:.2}: {d}", pos[2]));
        }
        // SAFETY: as above.
        let st = unsafe { status(obj) };
        if w.seen != Some(st) {
            w.seen = Some(st);
            w.notes.push(format!(
                "frame {frame} local z {:.2}: kind {} motion {:08x}",
                pos[2], st.0, st.1
            ));
        }
        let followed: Vec<usize> = w.followed.keys().copied().collect();
        for o in followed {
            let Some((left, last)) = w.followed.get_mut(&o) else {
                continue;
            };
            // SAFETY: an object of a character we made, on the main thread.
            let (st, flags, stamp) = unsafe {
                (
                    status(o),
                    ((o + FLAGS) as *const u32).read_volatile(),
                    ((o + STAMP) as *const u32).read_volatile(),
                )
            };
            let line = format!(
                "kind {} motion {:08x} flags {flags:x} stamp {stamp:x}",
                st.0, st.1
            );
            if *last != line {
                w.notes.push(format!("frame {frame} remote {o:x}: {line}"));
                *last = line;
            }
            *left -= 1;
            if *left == 0 {
                w.followed.remove(&o);
            }
        }
    });
}

/// Small integers (graph states, kinds, flags) that changed since the last
/// tick on the local character: graph parameters and object dwords.
///
/// # Safety
/// `ped` and `obj` are the local character's, on the main thread.
unsafe fn log_changes(w: &mut Watch, ped: usize, obj: usize, frame: u64) {
    let small = |v: u32| v < 0x100;
    // SAFETY: the caller's promise.
    let graph = unsafe { crate::anim::graph(ped) };
    if graph != 0 {
        let mut changed = Vec::new();
        // SAFETY: as above.
        for (k, slot) in unsafe { crate::anim::params(graph) } {
            // SAFETY: a slot of the table just read.
            let v = unsafe { ((slot + 8) as *const u32).read_volatile() };
            let old = w.ints.insert(k, v);
            if let Some(o) = old
                && o != v
                && small(o)
                && small(v)
            {
                changed.push(format!("{k:x}:{o}>{v}"));
            }
        }
        if !changed.is_empty() && changed.len() < 40 {
            w.notes
                .push(format!("frame {frame} graph {}", changed.join(" ")));
        }
    }
    const SIZE: usize = 0x6ef0;
    let mut now = vec![0u32; SIZE / 4];
    // SAFETY: the object is 0x6ef0 bytes in this build.
    unsafe { std::ptr::copy_nonoverlapping(obj as *const u32, now.as_mut_ptr(), SIZE / 4) };
    if w.words.len() == now.len() {
        let changed: Vec<String> = (0..now.len())
            .filter(|&i| w.words[i] != now[i] && small(w.words[i]) && small(now[i]))
            .map(|i| format!("+{:x}:{}>{}", i * 4, w.words[i], now[i]))
            .collect();
        if !changed.is_empty() && changed.len() < 40 {
            w.notes
                .push(format!("frame {frame} obj {}", changed.join(" ")));
        }
    }
    w.words = now;
}

/// A movement action another player started, for the character with
/// record `ped` standing at `pos`: logged; with AMERICANM_ACTION_PLAY set
/// (`stamp`: also bump the action counter) the request is written into
/// its object (the game does not act on it yet, see the module notes).
///
/// # Safety
/// `ped` is a live character record we made, on the main thread.
pub unsafe fn play(ped: usize, r: &Request, pos: [f32; 3]) {
    // SAFETY: the caller's promise.
    let obj = unsafe { crate::anim::object(ped) };
    if obj == 0 {
        return;
    }
    let Ok(mode) = std::env::var("AMERICANM_ACTION_PLAY") else {
        with(|w| {
            w.notes.push(format!(
                "remote {obj:x} started an action: flags {:x} target {:?} (not shown yet)",
                r.flags, r.target
            ))
        });
        return;
    };
    // SAFETY: as above; fields of this build's object.
    unsafe {
        let u = |o: usize, v: u32| ((obj + o) as *mut u32).write_volatile(v);
        let f = |o: usize, v: f32| ((obj + o) as *mut f32).write_volatile(v);
        u(FLAGS, r.flags);
        u(CONDITIONS, r.conditions);
        u(VARIANT, r.variant);
        u(STAGE, r.stage);
        if let Some(t) = r.target {
            for i in 0..3 {
                f(TARGET + 4 * i, pos[i] + t[i]);
                f(DIRECTION + 4 * i, r.direction[i]);
            }
        }
        if mode.contains("stamp") {
            let s = ((obj + STAMP) as *const u32).read_volatile();
            u(STAMP, s.wrapping_add(1));
        }
    }
    with(|w| {
        let frame = w.frame;
        w.notes.push(format!(
            "frame {frame} played on {obj:x}: flags {:x} target {:?}",
            r.flags, r.target
        ));
        if logging() {
            w.followed.insert(obj, (120, String::new()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_flags_no_request() {
        assert_eq!(request([0, 1, 2, 3], [1.0; 3], [0.0; 3], [0.0; 3]), None);
    }

    #[test]
    fn target_is_relative_and_checked() {
        let r = request(
            [0x160, 0x0400_0800, 1, 3],
            [11.0, 22.0, 32.0],
            [0.0, 1.0, 0.0],
            [10.0, 20.0, 30.0],
        )
        .unwrap();
        assert_eq!(r.target, Some([1.0, 2.0, 2.0]));
        assert_eq!(r.direction, [0.0, 1.0, 0.0]);
        // Zero, NaN or far away: no target.
        for t in [[0.0; 3], [f32::NAN, 0.0, 0.0], [500.0, 0.0, 0.0]] {
            let r = request([0x100, 0, 0, 0], t, [f32::NAN; 3], [1.0; 3]).unwrap();
            assert_eq!(r.target, None);
            assert_eq!(r.direction, [0.0; 3]);
        }
    }

    #[test]
    fn wire_round_trip() {
        let r = Request {
            flags: 0x140,
            conditions: 0x0400_0800,
            variant: 0x1021,
            stage: 2,
            target: Some([0.4, 1.2, 1.9]),
            direction: [0.0, 1.0, 0.0],
        };
        let (id, back) = from_wire(&to_wire(7, &r));
        assert_eq!(id, 7);
        assert_eq!(
            (back.flags, back.conditions, back.variant, back.stage),
            (0x140, 0x0400_0800, 0x1021, 2)
        );
        let t = back.target.unwrap();
        assert!((0..3).all(|i| (t[i] - r.target.unwrap()[i]).abs() < 0.006));
        assert_eq!(back.direction, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn each_request_counts_once() {
        let mut c = Counter::default();
        let r = Request {
            flags: 0x100,
            ..Default::default()
        };
        assert_eq!(c.frame(None), None);
        assert_eq!(c.frame(Some(r)), Some(1));
        // Still there the next frame: the same action.
        assert_eq!(c.frame(Some(r)), None);
        assert_eq!(c.frame(None), None);
        assert_eq!(c.frame(Some(r)), Some(2));
        assert_eq!(c.latest(), Some((2, r)));
    }
}
