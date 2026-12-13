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

use crate::debug::StandIns;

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
/// Where a model info keeps its key (low 32 bits: `am_protocol::model_key`).
const MODEL_NAME: usize = 0x60;
/// The player model whose characters are drawn when made by us (the other
/// player model in this build, 0x01403c17 flags at +0x58 instead of
/// 0x01403c8f, makes characters that never are).
const REMOTE_MODEL_NAME: u32 = 0x3f95_9856; // model_key("player_story000_00")

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub pos: [f32; 3],
    /// Metres per second, as the player's own client measured it.
    pub vel: [f32; 3],
    pub heading: f32,
}

/// A player whose states stopped coming this long ago is gone from here
/// (out of range, or left): the server sends nothing to say so.
const GONE: std::time::Duration = std::time::Duration::from_secs(2);
/// How long getting in or out of a car holds before it can change back.
const SEAT_SETTLE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Per second, the share of the way a shown walk speed moves to the
/// latest one: states come 20 times a second with noisy speeds (a 1.4 m/s
/// walk read 1.9), so the gait follows their average, not each one.
const SPEED_FOLLOW: f32 = 4.0;

/// The walk speed to show this frame, from the one shown (none yet: NaN)
/// and the latest.
fn smooth_speed(shown: f32, latest: f32, dt: f32) -> f32 {
    if !shown.is_finite() {
        return latest;
    }
    shown + (latest - shown) * (dt * SPEED_FOLLOW).clamp(0.0, 1.0)
}

struct State {
    /// Latest state of every remote player near enough to be sent.
    wanted: HashMap<u32, Target>,
    /// When each one's last state came.
    heard: HashMap<u32, std::time::Instant>,
    /// Characters we made, per remote player.
    peds: HashMap<u32, usize>,
    /// Where each character was last put. Characters are not moved until
    /// they are seen drawn (moving one every frame from the start keeps it
    /// from ever being drawn).
    placed: HashMap<u32, [f32; 3]>,
    /// When each character was last ordered to walk on (see `walk_on`),
    /// where to and how fast (a move ratio; 0: told to stand).
    ordered: HashMap<u32, (std::time::Instant, [f32; 3], f32)>,
    /// The car each character sits in.
    seated: HashMap<u32, crate::vehicles::Car>,
    /// When each character last got in or out (see `SEAT_SETTLE`).
    seat_changed: HashMap<u32, std::time::Instant>,
    /// The walk speed each character was last shown at.
    speeds: HashMap<u32, f32>,
    /// Each player's recent states, played back (`interp`), and the
    /// clock origin their times count from.
    tracks: HashMap<u32, crate::interp::Track>,
    clock: std::time::Instant,
    /// Characters whose state is yet to be checked (whether they are drawn),
    /// with their player and when they were made.
    fresh: Vec<(u32, usize, std::time::Instant)>,
    /// Characters made per remote player (one that isn't drawn is made again).
    tries: HashMap<u32, u32>,
    /// When the last frame was.
    last_frame: Option<std::time::Instant>,
    /// When the characters' state was last logged.
    last_status: Option<std::time::Instant>,
    /// The local player's model index, once found (`NO_MODEL`: not found).
    model: Option<u32>,
    /// The debug menu's stand-in choice they were made for.
    stand_in_key: Option<(StandIns, Option<usize>, u32)>,
    /// The walking stand-in's circle: centre and start.
    circle: Option<([f32; 3], std::time::Instant)>,
    /// The leading stand-in's last sample of the player.
    lead: Option<Sample>,
    /// Players whose game says they are dead.
    dead: std::collections::HashSet<u32>,
    /// Each player's movement: the last action number seen, the pose now,
    /// and an action still to start on their character.
    moves: HashMap<u32, Moves>,
    notes: Vec<String>,
}

/// A player's jumps, climbs and falls as their states bring them.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Moves {
    seq: Option<u8>,
    pose: u8,
    pending: Option<u8>,
}

impl Moves {
    /// A state came: a new action in it is to be shown, once.
    fn hear(&mut self, s: &am_protocol::PlayerState) {
        if let Some(a) = s.new_action(self.seq) {
            self.pending = Some(a);
        }
        self.seq = Some(s.action_seq);
        self.pose = s.pose;
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static IMAGE: AtomicUsize = AtomicUsize::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(|| State {
        wanted: HashMap::new(),
        heard: HashMap::new(),
        peds: HashMap::new(),
        placed: HashMap::new(),
        seated: HashMap::new(),
        seat_changed: HashMap::new(),
        ordered: HashMap::new(),
        speeds: HashMap::new(),
        tracks: HashMap::new(),
        clock: std::time::Instant::now(),
        fresh: Vec::new(),
        tries: HashMap::new(),
        last_frame: None,
        last_status: None,
        model: None,
        stand_in_key: None,
        circle: None,
        lead: None,
        dead: std::collections::HashSet::new(),
        moves: HashMap::new(),
        notes: Vec::new(),
    });
    f(s)
}

/// The poses and actions in states that just came (after [`states`]).
pub fn moves<'a>(players: impl IntoIterator<Item = (u32, &'a am_protocol::PlayerState)>) {
    with(|s| {
        for (id, st) in players {
            s.moves.entry(id).or_default().hear(st);
        }
    });
}

/// States that just came: each player with the moment it was true on their
/// own clock (ms). One message holds only some of the players near; the
/// others keep theirs.
pub fn states(players: impl IntoIterator<Item = (u32, u32, Target)>) {
    let now = std::time::Instant::now();
    with(|s| {
        for (id, time_ms, t) in players {
            s.hear(id, time_ms, t, now);
        }
    });
}

/// A player died or came back, as their game said.
pub fn vitals(id: u32, dead: bool) {
    with(|s| {
        if dead {
            s.dead.insert(id);
        } else {
            s.dead.remove(&id);
        }
    });
}

/// A player left the server.
pub fn left(id: u32) {
    with(|s| {
        s.forget(id);
        s.dead.remove(&id);
    });
}

/// The session ended: nobody is left.
pub fn clear() {
    with(|s| {
        s.wanted.clear();
        s.heard.clear();
        s.tracks.clear();
    });
}

impl State {
    fn hear(&mut self, id: u32, time_ms: u32, t: Target, now: std::time::Instant) {
        let at = now.saturating_duration_since(self.clock).as_secs_f64();
        self.tracks
            .entry(id)
            .or_default()
            .push(time_ms, at, t.pos, t.heading);
        self.wanted.insert(id, t);
        self.heard.insert(id, now);
    }

    /// A stand-in, whose state is made here every frame.
    fn hear_own(&mut self, id: u32, t: Target, now: std::time::Instant) {
        let ms = now.saturating_duration_since(self.clock).as_millis() as u32;
        self.hear(id, ms, t, now);
    }

    fn forget(&mut self, id: u32) {
        self.wanted.remove(&id);
        self.heard.remove(&id);
        self.tracks.remove(&id);
        // Back in scope, only a fresh action plays.
        self.moves.remove(&id);
    }

    /// Forgets players not heard of for [`GONE`]. Stand-ins stay until the
    /// debug menu takes them away.
    fn forget_gone(&mut self, now: std::time::Instant) {
        let gone: Vec<u32> = self
            .heard
            .iter()
            .filter(|(id, t)| !stand_in(**id) && now.saturating_duration_since(**t) > GONE)
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            self.forget(id);
        }
    }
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

/// Model type in a model info's byte at +0x99 (low 3 bits): 5 is a vehicle.
const MODEL_TYPE_AT: usize = 0x99;
pub const MODEL_TYPE_VEHICLE: u8 = 5;

/// Every model in the pool as (name hash, type, index).
pub fn model_census(image: usize) -> Vec<(u32, u8, u32)> {
    let mut notes = Vec::new();
    models(image, &mut notes)
        .into_iter()
        .filter_map(|(i, info)| {
            Some((
                read::<u32>(info + MODEL_NAME)?,
                read::<u8>(info + MODEL_TYPE_AT)? & 7,
                i,
            ))
        })
        .collect()
}

/// The model info in slot `index` of the pool, if it is in use.
pub fn model_info(image: usize, index: u32) -> Option<usize> {
    let pool = read::<usize>(image + MODEL_POOL).filter(|p| *p != 0)?;
    let bits = read::<usize>(image + MODEL_SLOT_BITS).filter(|p| *p != 0)?;
    let size = read::<u32>(image + MODEL_SLOT_SIZE)?;
    let used = read::<u8>(bits + (index / 8) as usize)? >> (index % 8) & 1 == 1;
    used.then(|| read::<usize>(pool + index as usize * size as usize))
        .flatten()
        .filter(|i| *i != 0)
}

/// The name hash of the model in slot `index` of the pool, if it is in use.
pub fn model_at(image: usize, index: u32) -> Option<u32> {
    read::<u32>(model_info(image, index)? + MODEL_NAME)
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

/// Where the creation block keeps the character's look (12 bytes): with
/// none (first 4 bytes zero), 0x3b6a750 picks one itself.
const PED_LOOK: usize = 0x54;

/// Makes a character of `model` at `t`, in `look` if given (a look the
/// game resolved for a model request, see [`crate::peds`]), else in one
/// the game picks.
///
/// # Safety
/// On the game's main thread, with the world running.
pub unsafe fn create(image: usize, model: u32, look: Option<&[u8; 12]>, t: &Target) -> usize {
    let mut p = Params([0; 0x200]);
    let at = p.0.as_mut_ptr() as usize;
    let m = matrix(t);
    // SAFETY: this build's functions, called as its own spawn calls them.
    unsafe {
        let init: extern "C" fn(usize, *const u32, *const Matrix) -> usize =
            std::mem::transmute(image + PED_PARAMS_INIT);
        init(at, &model, &m);
        if let Some(look) = look {
            std::ptr::copy_nonoverlapping(look.as_ptr(), (at + PED_LOOK) as *mut u8, 12);
        }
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

/// Turns the character at `ped` to `heading` (radians): the rotation rows
/// of its matrix at +0x40 (right, then forward).
///
/// # Safety
/// `ped` is a live character record, on the main thread.
pub(crate) unsafe fn face(ped: usize, heading: f32) {
    let (s, c) = heading.sin_cos();
    let m = (ped + 0x40) as *mut f32;
    // SAFETY: the caller's promise; the matrix is 16 floats at +0x40.
    unsafe {
        for (i, v) in [c, s, 0.0, -s, c, 0.0].into_iter().enumerate() {
            m.add(if i < 3 { i } else { i + 1 }).write_volatile(v);
        }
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
        // Stand-ins (the debug menu's, AMERICANM_TEST_PED at the start):
        // characters shown as other players' would be, with one game.
        stand_ins(s, image);
        s.forget_gone(std::time::Instant::now());
        if s.wanted.is_empty() && s.peds.is_empty() {
            return;
        }
        if !find_model(s, image) {
            return;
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
        let now = std::time::Instant::now();
        let dt = s
            .last_frame
            .map_or(0.0, |f| now.duration_since(f).as_secs_f32().min(0.1));
        s.last_frame = Some(now);
        let due_status = s
            .last_status
            .is_none_or(|l| now.duration_since(l) >= std::time::Duration::from_secs(30));
        if due_status {
            s.last_status = Some(now);
        }
        let settings = crate::debug::settings();
        let wanted: Vec<(u32, Target)> = s.wanted.iter().map(|(k, v)| (*k, *v)).collect();
        for (id, t) in wanted {
            match s.peds.get(&id) {
                // Fixed stand-ins stay where they were made.
                Some(&ped) if stand_in(id) && settings.stand_ins == StandIns::Around => {
                    if !s.fresh.iter().any(|(_, p, _)| *p == ped) {
                        // SAFETY: a character we made, on the main thread.
                        let speed = gait(&settings, id, 0.0);
                        let ok = unsafe { crate::anim::walk(ped, speed) };
                        if due_status {
                            s.notes.push(format!(
                                "stand-in {id} in place, gait {speed:.1} m/s{}",
                                if ok { "" } else { " (not applied)" }
                            ));
                        }
                    }
                }
                // Not moved until seen drawn.
                Some(&ped) if s.fresh.iter().any(|(_, p, _)| *p == ped) => {}
                // Dead: the character goes (setting a character's health to
                // 0 doesn't make the game kill it, #16) and a new one is made
                // where the player comes back.
                Some(&ped) if s.dead.contains(&id) => {
                    if s.seated.remove(&id).is_some() {
                        // SAFETY: a character we made, on the main thread.
                        unsafe { crate::vehicles::unseat(ped) };
                    }
                    teleport(ped, [0.0, 0.0, -500.0]);
                    s.peds.remove(&id);
                    s.placed.remove(&id);
                    s.ordered.remove(&id);
                    s.speeds.remove(&id);
                    s.tries.remove(&id);
                    s.notes.push(format!(
                        "player {id} died: character hidden until they are back"
                    ));
                }
                Some(&ped) => {
                    // Played back a little in the past, between real states.
                    let at = now.duration_since(s.clock).as_secs_f64();
                    let Some(track) = s.tracks.get_mut(&id) else {
                        continue;
                    };
                    let Some(pose) = track.at(at) else {
                        continue;
                    };
                    let lag = track.lag();
                    let shown = s.placed.get(&id).copied().unwrap_or(t.pos);
                    // A player driving a car we show sits in it: the game
                    // moves the character with the car.
                    // Wider once in, so a lagging car does not throw them out.
                    let reach = if s.seated.contains_key(&id) { 8.0 } else { 3.0 };
                    let car = crate::vehicles::driven_by(id, pose.pos, reach);
                    let seated = s.seated.get(&id).copied();
                    // A car shoved by a crash can be far from the driver for a
                    // moment: in or out holds for a while, unless the car is gone.
                    let settling = s
                        .seat_changed
                        .get(&id)
                        .is_some_and(|t| now.duration_since(*t) < SEAT_SETTLE);
                    let gone = seated.is_some_and(|(v, h)| !crate::vehicles::alive(v, h));
                    if car != seated && (!settling || gone) {
                        s.seat_changed.insert(id, now);
                        // SAFETY: a character we made and a live car we show,
                        // on the main thread.
                        match car {
                            Some((c, _)) => unsafe { crate::vehicles::seat(ped, c) },
                            None => unsafe { crate::vehicles::unseat(ped) },
                        }
                        s.notes.push(match car {
                            Some((c, _)) => format!("player {id} sits in car {c:#x}"),
                            None => format!(
                                "player {id} is out of the car ({})",
                                seated.and_then(crate::vehicles::shown_pos).map_or(
                                    "gone".into(),
                                    |c| format!(
                                        "{:.1} m away",
                                        (c[0] - pose.pos[0]).hypot(c[1] - pose.pos[1])
                                    )
                                )
                            ),
                        });
                        match car {
                            Some(c) => s.seated.insert(id, c),
                            None => s.seated.remove(&id),
                        };
                        s.placed.remove(&id);
                        s.ordered.remove(&id);
                    }
                    // In a car (or held in one): the game moves the character.
                    if s.seated.contains_key(&id) {
                        continue;
                    }
                    let to = pose.pos;
                    if walk_on() {
                        let speed = pose.speed();
                        let real = crate::player::read_at(
                            &am_memscan::SelfProcess,
                            ped,
                            &crate::player::B99F876B,
                        );
                        let gap =
                            real.map_or(f32::MAX, |r| (r.pos[0] - to[0]).hypot(r.pos[1] - to[1]));
                        // A jump, climb or fall the player started. Not
                        // found yet how the game starts a jump or climb
                        // on a character (#16): until then the action is
                        // logged and the character keeps the state's height
                        // (a rise and fall without the jump's pose).
                        if let Some(a) = s.moves.get_mut(&id).and_then(|m| m.pending.take()) {
                            s.notes.push(format!(
                                "player {id} {} (pose {:#04x}): not shown on the character yet",
                                crate::action::name(a),
                                s.moves.get(&id).map_or(0, |m| m.pose)
                            ));
                        }
                        if gap > LOST {
                            teleport(ped, to);
                            // SAFETY: a character we made, on the main thread.
                            unsafe { face(ped, pose.heading) };
                        }
                        // The steps are the game's; where they go is the
                        // state's: its own walk strays by metres.
                        else if let Some(r) = real
                            && let Some(at) = corrected(r.pos, to, speed)
                        {
                            teleport(ped, at);
                        }
                        // Walking, the game turns it the way it goes.
                        if speed <= WALKING
                            && real.is_some_and(|r| turn(r.heading, pose.heading).abs() > 0.02)
                        {
                            // SAFETY: as above.
                            unsafe { face(ped, pose.heading) };
                        }
                        // A little ahead, so it keeps going between orders.
                        let standing = speed <= WALKING;
                        let aim = [
                            to[0] + pose.vel[0] * AHEAD,
                            to[1] + pose.vel[1] * AHEAD,
                            to[2],
                        ];
                        let ratio = if standing { 0.0 } else { move_ratio(speed) };
                        // A new order restarts the walk: only when the point
                        // or the gait changed enough, or the old one ran out.
                        let due = match s.ordered.get(&id) {
                            None => !standing,
                            // Stopping and setting off at once; standing, once.
                            Some((_, _, r)) if standing || *r == 0.0 => *r != ratio,
                            Some((at, last, r)) => {
                                let moved = (aim[0] - last[0]).hypot(aim[1] - last[1]);
                                now.duration_since(*at) >= ORDER_EVERY
                                    && (moved > 1.0 || *r != ratio)
                                    || now.duration_since(*at) >= ORDER_STALE
                            }
                        };
                        if due {
                            s.ordered.insert(id, (now, aim, ratio));
                            // Told to go where it is, it ends its walk: the
                            // old order would have it walk on the spot.
                            let (aim, ratio) = if standing { (to, 1.0) } else { (aim, ratio) };
                            // SAFETY: a character we made, on the main thread.
                            unsafe { crate::npc::go_to(image, ped, aim, ratio) };
                        }
                        if due_status {
                            s.notes.push(format!(
                                "player {id} walked by the game, {gap:.2} m from its state, at {speed:.1} m/s, {:.0} ms behind",
                                lag * 1000.0
                            ));
                        }
                        continue;
                    }
                    if (0..3).any(|i| (to[i] - shown[i]).abs() > 0.002) {
                        teleport(ped, to);
                        s.placed.insert(id, to);
                    }
                    if due_status {
                        // The heading the game has now (atan2(-fwd.x, fwd.y)).
                        let fx = read::<f32>(ped + 0x50).unwrap_or(0.0);
                        let fy = read::<f32>(ped + 0x54).unwrap_or(0.0);
                        s.notes.push(format!(
                            "player {id} shown at ({:.1}, {:.1}, {:.1}) facing {:.2} (wanted {:.2}), walking at {:.1} m/s",
                            to[0],
                            to[1],
                            to[2],
                            (-fx).atan2(fy),
                            t.heading,
                            pose.speed()
                        ));
                    }
                    // SAFETY: a character we made, on the main thread.
                    unsafe { face(ped, pose.heading) };
                    // The game's own walk at the speed it is moved at
                    // (standing once its states stop coming).
                    let shown = s.speeds.get(&id).copied().unwrap_or(f32::NAN);
                    let moving = pose.speed();
                    let speed = smooth_speed(shown, moving, dt);
                    s.speeds.insert(id, speed);
                    // SAFETY: as above.
                    unsafe { crate::anim::walk(ped, gait(&settings, id, speed)) };
                }
                // Not before the world around the player has streamed in,
                // not out of it, and not past the tries.
                None if !settled
                    || s.dead.contains(&id)
                    || !near(t.pos)
                    || s.tries.get(&id).copied().unwrap_or(0) >= MAX_TRIES => {}
                None => {
                    // SAFETY: main thread, world running (the caller's promise).
                    let model = match settings.model.and_then(|m| settings.models.get(m)) {
                        Some(&m) if stand_in(id) => m,
                        _ => model,
                    };
                    let ped = unsafe { create(image, model, None, &t) };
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
                s.ordered.remove(&id);
                s.speeds.remove(&id);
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
            s.ordered.remove(&id);
            s.speeds.remove(&id);
            s.tracks.remove(&id);
            s.tries.remove(&id);
            let seated = s.seated.remove(&id).is_some();
            if let Some(ped) = s.peds.remove(&id) {
                if seated {
                    // SAFETY: a character we made, on the main thread.
                    unsafe { crate::vehicles::unseat(ped) };
                }
                teleport(ped, [0.0, 0.0, -500.0]);
                s.notes.push(format!("player {id} left: character hidden"));
            }
        }
    });
}

/// Finds the model other players' characters are made with, once; false
/// while the local player isn't there to go by.
fn find_model(s: &mut State, image: usize) -> bool {
    if s.model.is_none() {
        let local = read::<usize>(image + crate::boot::LOCAL_PLAYER).unwrap_or(0);
        if local == 0 {
            return false;
        }
        let found = remote_model(image, local, &mut s.notes);
        // AMERICANM_PED_MODEL=<hex>: the model for other players (testing).
        let over = std::env::var("AMERICANM_PED_MODEL")
            .ok()
            .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok());
        s.model = Some(over.unwrap_or(found));
    }
    true
}

/// Other players' characters are walked by the game toward their states
/// (its own steps, turns and slopes) and put right each frame, rather than
/// only placed, which slides them along standing
/// (`AMERICANM_PED_FOLLOW=place`: only placed).
fn walk_on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("AMERICANM_PED_FOLLOW").map_or(true, |v| v != "place")
    });
    *ON
}

/// How often a walked character gets a new point, how far ahead of its
/// state (s of its velocity), and how far behind it may fall before it is
/// put there.
const ORDER_EVERY: std::time::Duration = std::time::Duration::from_millis(400);
const ORDER_STALE: std::time::Duration = std::time::Duration::from_millis(1500);
const AHEAD: f32 = 1.0;
const LOST: f32 = 3.0;
/// Slower than this (m/s) a character stands.
const WALKING: f32 = 0.3;
/// A character this near (m) its state is left alone: standing (else it
/// would never settle) and moving.
const NEAR_STANDING: f32 = 0.05;
const NEAR_MOVING: f32 = 0.005;
/// The game keeps a walked character's feet on the ground, so its height
/// is its own unless this far (m) off: in the air, or on another floor.
const HEIGHT_OFF: f32 = 0.4;

/// Where to put a character that is at `here` and should be at `to`,
/// moving at `speed`; `None` when it is well where it is.
fn corrected(here: [f32; 3], to: [f32; 3], speed: f32) -> Option<[f32; 3]> {
    let near = if speed > WALKING {
        NEAR_MOVING
    } else {
        NEAR_STANDING
    };
    let high = (to[2] - here[2]).abs() > HEIGHT_OFF;
    let off = (to[0] - here[0]).hypot(to[1] - here[1]) > near;
    (off || high).then_some([to[0], to[1], if high { to[2] } else { here[2] }])
}

/// The way round from heading `a` to `b` (radians, the short way).
fn turn(a: f32, b: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (b - a + PI).rem_euclid(TAU) - PI
}

/// The game's move ratio for a speed (m/s): 1 walks, 2 runs, 3 sprints.
fn move_ratio(speed: f32) -> f32 {
    if speed < 2.2 {
        1.0
    } else if speed < 5.0 {
        2.0
    } else {
        3.0
    }
}

/// The first stand-in player's id (counting down; no server gives these out).
const TEST_ID: u32 = u32::MAX;

/// A position, when it was read, and the velocity worked out then.
type Sample = ([f32; 3], std::time::Instant, [f32; 3]);

/// Stand-in ids: the four highest (no server gives these out).
fn stand_in(id: u32) -> bool {
    id > TEST_ID - 4
}

/// The speed a character's walk plays at: its own, or for a stand-in the
/// one the debug menu fixed.
fn gait(settings: &crate::debug::Settings, id: u32, own: f32) -> f32 {
    match settings.gait {
        crate::debug::Gait::Fixed(v) if stand_in(id) => v,
        _ => own,
    }
}

/// Puts the stand-ins the debug menu asks for in the wanted list. When
/// that choice (kind, model, or a remake) changes, the old ones are taken
/// out first, so they are hidden and made again.
fn stand_ins(s: &mut State, image: usize) {
    let settings = crate::debug::settings();
    let key = (settings.stand_ins, settings.model, settings.remake);
    if s.stand_in_key != Some(key) {
        s.stand_in_key = Some(key);
        s.circle = None;
        s.wanted.retain(|id, _| !stand_in(*id));
        s.tries.retain(|id, _| !stand_in(*id));
        // Hidden below the map by `tick` as players who left.
        return;
    }
    let Some(r) = crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B)
    else {
        return;
    };
    let now = std::time::Instant::now();
    match settings.stand_ins {
        StandIns::Off => {}
        StandIns::Npc => {
            find_model(s, image);
            let Some(model) = s.model.filter(|m| *m != NO_MODEL) else {
                return;
            };
            // SAFETY: on the main thread with the world running (the
            // caller's promise).
            if let Some(t) = unsafe { crate::npc::step(image, model, &r) } {
                s.hear_own(TEST_ID, t, now);
            }
            if let (Some(&copy), Some(npc)) = (s.peds.get(&TEST_ID), crate::npc::ped()) {
                crate::npc::compare(copy, npc);
            }
            s.notes.extend(crate::npc::take_notes());
        }
        StandIns::Around => {
            // 3 m north, east, south and west, where the player was when they
            // were made (they stay there).
            for (i, (dx, dy)) in [(0.0, 3.0), (3.0, 0.0), (0.0, -3.0), (-3.0, 0.0)]
                .into_iter()
                .enumerate()
            {
                let id = TEST_ID - i as u32;
                let t = s.wanted.get(&id).copied().unwrap_or(Target {
                    pos: [r.pos[0] + dx, r.pos[1] + dy, r.pos[2]],
                    vel: [0.0; 3],
                    heading: r.heading,
                });
                s.hear_own(id, t, now);
            }
        }
        StandIns::Circle => {
            // A 4 m circle 7 m in front of where the player was, at 1.5 m/s.
            let (c, t0) = *s.circle.get_or_insert_with(|| {
                // In front of the player (heading = atan2(-fwd.x, fwd.y)).
                let (sh, ch) = r.heading.sin_cos();
                ([r.pos[0] - sh * 7.0, r.pos[1] + ch * 7.0, r.pos[2]], now)
            });
            let (radius, speed) = (4.0f32, 1.5f32);
            let a = now.duration_since(t0).as_secs_f32() * speed / radius;
            let (sa, ca) = a.sin_cos();
            s.hear_own(
                TEST_ID,
                Target {
                    pos: [c[0] + radius * ca, c[1] + radius * sa, c[2]],
                    vel: [-speed * sa, speed * ca, 0.0],
                    heading: a,
                },
                now,
            );
        }
        StandIns::Lead => {
            // 3 m ahead of the player, at its velocity (from its positions
            // 0.1 s or more apart).
            let vel = match s.lead {
                Some((p, t, v)) => {
                    let dt = now.duration_since(t).as_secs_f32();
                    if dt >= 0.1 {
                        std::array::from_fn(|i| if i < 2 { (r.pos[i] - p[i]) / dt } else { 0.0 })
                    } else {
                        v
                    }
                }
                None => [0.0; 3],
            };
            if s.lead
                .is_none_or(|(_, t, _)| now.duration_since(t).as_secs_f32() >= 0.1)
            {
                s.lead = Some((r.pos, now, vel));
            }
            let (sh, ch) = r.heading.sin_cos();
            s.hear_own(
                TEST_ID,
                Target {
                    pos: [r.pos[0] - sh * 3.0, r.pos[1] + ch * 3.0, r.pos[2]],
                    vel,
                    heading: r.heading,
                },
                now,
            );
        }
    }
}

/// Character models in memory that stand-ins can use: the pool's models
/// of the same kind as other players' (same model class), by index.
pub fn character_models() -> Vec<u32> {
    let image = IMAGE.load(Ordering::Acquire);
    if image == 0 {
        return Vec::new();
    }
    with(|s| {
        let base = match s.model {
            Some(m) if m != NO_MODEL => m,
            _ => {
                let local = read::<usize>(image + crate::boot::LOCAL_PLAYER).unwrap_or(0);
                if local == 0 {
                    return Vec::new();
                }
                remote_model(image, local, &mut s.notes)
            }
        };
        let all = models(image, &mut s.notes);
        let Some(class) = all
            .iter()
            .find(|(i, _)| *i == base)
            .and_then(|(_, info)| read::<usize>(*info))
        else {
            return Vec::new();
        };
        all.into_iter()
            .filter(|(_, info)| read::<usize>(*info) == Some(class))
            .map(|(i, _)| i)
            .collect()
    })
}

/// A line for the debug menu: characters shown, and how many are stand-ins.
/// The game handle of each remote player's character: (server id, handle).
pub fn handles() -> Vec<(u32, u32)> {
    with(|s| {
        s.peds
            .iter()
            .filter_map(|(id, ped)| Some((*id, read::<u32>(*ped + 0x9c)?)))
            .collect()
    })
}

pub fn summary() -> String {
    with(|s| {
        let stand = s.peds.keys().filter(|id| stand_in(**id)).count();
        format!("{} characters shown ({stand} stand-ins)", s.peds.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_model_is_keyed_by_name() {
        assert_eq!(
            am_protocol::model_key("player_story000_00"),
            REMOTE_MODEL_NAME
        );
    }

    #[test]
    fn matrix_faces_the_heading() {
        let m = matrix(&Target {
            pos: [1.0, 2.0, 3.0],
            vel: [0.0; 3],
            heading: std::f32::consts::FRAC_PI_2,
        });
        // Heading is read back as atan2(-forward.x, forward.y).
        let h = (-m.0[4]).atan2(m.0[5]);
        assert!((h - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert_eq!(&m.0[12..15], &[1.0, 2.0, 3.0]);
    }

    fn at(x: f32) -> Target {
        Target {
            pos: [x, 0.0, 0.0],
            vel: [0.0; 3],
            heading: 0.0,
        }
    }

    #[test]
    fn a_crowd_in_several_messages_stays_and_the_silent_go() {
        // One test for the shared state: others here do not touch it.
        clear();
        states((1..=24).map(|i| (i, 0, at(i as f32))));
        states((25..=40).map(|i| (i, 0, at(i as f32))));
        with(|s| assert_eq!(s.wanted.len(), 40));
        left(40);
        let now = std::time::Instant::now();
        with(|s| {
            assert!(!s.wanted.contains_key(&40));
            s.hear_own(TEST_ID, at(0.0), now);
            // Only player 1 is still heard of; the stand-in stays.
            let later = now + GONE + std::time::Duration::from_millis(500);
            s.hear(1, 50, at(1.0), later);
            s.forget_gone(later);
            let mut left: Vec<u32> = s.wanted.keys().copied().collect();
            left.sort();
            assert_eq!(left, [1, TEST_ID]);
            assert_eq!(s.tracks.len(), 2);
        });
        clear();
    }

    #[test]
    fn characters_are_put_right_but_keep_their_feet_on_the_ground() {
        let here = [10.0, 10.0, 4.9];
        // Moving: onto the state, at the height the game gave it.
        assert_eq!(
            corrected(here, [10.2, 10.0, 4.7], 1.5),
            Some([10.2, 10.0, 4.9])
        );
        // Standing a few centimetres off is well enough.
        assert_eq!(corrected(here, [10.03, 10.0, 4.9], 0.0), None);
        assert_eq!(
            corrected(here, [10.1, 10.0, 4.9], 0.0),
            Some([10.1, 10.0, 4.9])
        );
        // In the air, or a floor up.
        assert_eq!(
            corrected(here, [10.0, 10.0, 5.8], 0.0),
            Some([10.0, 10.0, 5.8])
        );
        assert!((turn(3.1, -3.1) - 0.083).abs() < 0.01);
        assert!((turn(0.5, 0.2) + 0.3).abs() < 1e-5);
    }

    #[test]
    fn each_action_is_shown_once() {
        use am_protocol::{PlayerState, action, pose};
        let jump = PlayerState {
            time_ms: 5_100,
            pose: pose::IN_AIR,
            action: action::JUMP,
            action_seq: 3,
            action_ms: 5_000,
            ..Default::default()
        };
        let mut m = Moves::default();
        m.hear(&jump);
        assert_eq!(m.pending.take(), Some(action::JUMP));
        assert_eq!(m.pose, pose::IN_AIR);
        // The same action repeated in the next states.
        m.hear(&PlayerState {
            time_ms: 5_150,
            ..jump
        });
        assert_eq!(m.pending, None);
        // The landing.
        m.hear(&PlayerState {
            time_ms: 5_900,
            pose: 0,
            action: action::LAND,
            action_seq: 4,
            action_ms: 5_880,
            ..jump
        });
        assert_eq!(m.pending, Some(action::LAND));
        assert_eq!(m.pose, 0);
        // Come into scope long after its last action: nothing to show.
        let mut late = Moves::default();
        late.hear(&PlayerState {
            time_ms: 60_000,
            ..jump
        });
        assert_eq!(late.pending, None);
    }

    #[test]
    fn walk_speed_follows_the_average() {
        assert_eq!(smooth_speed(f32::NAN, 1.4, 0.016), 1.4);
        // Speeds jumping between 1.0 and 1.9 show near their mean.
        let mut v = 1.4;
        for i in 0..200 {
            v = smooth_speed(v, if i % 2 == 0 { 1.0 } else { 1.9 }, 1.0 / 60.0);
            assert!((1.2..1.7).contains(&v), "{v}");
        }
        // A stop is reached within a second.
        for _ in 0..60 {
            v = smooth_speed(v, 0.0, 1.0 / 60.0);
        }
        assert!(v < crate::anim::MOVING, "{v}");
    }
}
