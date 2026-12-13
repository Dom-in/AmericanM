//! Keyboard controls, our own (build b99f876b only).
//!
//! The title reads pads only, through GameInput: once a frame its pad
//! update asks each device's latest reading for a 28-byte gamepad state
//! (`call [vtable+0xb0]` at [`SITE`]) and merges the devices (buttons OR-ed,
//! each axis the larger magnitude). That one call is wrapped: after the
//! real reading, the buttons scripts turned off are cleared and the keys
//! held add what they are bound to.
//!
//! Keys are bound per situation, so one key can mean different things on
//! foot and driving, as on a PC: E sounds the horn only when driving, Ctrl
//! crouches only on foot. The defaults follow GTA V's PC layout (see
//! docs/controls.md); the game's phone is off until a script turns it on; `keybinds.txt` in `AMERICANM_HOME` overrides them
//! (`action = KEY, KEY`; see [`ACTIONS`] for the names). The mouse stays
//! with larp (it turns the camera directly); larp's own keys are switched
//! off by the launcher so that the keys are ours alone. On the pause map,
//! where larp lets the mouse go, the mouse is ours too: its cursor, buttons
//! and wheel become the map's stick, triggers and buttons
//! ([`crate::map_mouse`]).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use crate::hook;

/// `mov rax, [r12]; call [rax+0xb0]` in the pad update: the reading's
/// GetGamepadState, `rcx` the reading and `rdx` the state.
const SITE: usize = 0x007a_4251;
const SITE_BYTES: [u8; 10] = [0x49, 0x8b, 0x04, 0x24, 0xff, 0x90, 0xb0, 0x00, 0x00, 0x00];
const AFTER: usize = SITE + SITE_BYTES.len();

/// GameInput's gamepad state.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PadState {
    pub buttons: u32,
    /// LT, RT, LX, LY (up positive), RX, RY.
    pub axes: [f32; 6],
}

pub const MENU: u32 = 0x0001;
pub const VIEW: u32 = 0x0002;
pub const A: u32 = 0x0004;
pub const B: u32 = 0x0008;
pub const X: u32 = 0x0010;
pub const Y: u32 = 0x0020;
pub const UP: u32 = 0x0040;
pub const DOWN: u32 = 0x0080;
pub const LEFT: u32 = 0x0100;
pub const RIGHT: u32 = 0x0200;
pub const LB: u32 = 0x0400;
pub const RB: u32 = 0x0800;
pub const LS: u32 = 0x1000;
pub const RS: u32 = 0x2000;

const LT: usize = 0;
const RT: usize = 1;
const LX: usize = 2;
const LY: usize = 3;

/// Where the player is, which decides what keys mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Context {
    OnFoot = 0,
    Driving = 1,
    Flying = 2,
    Passenger = 3,
    /// A pause or full-screen menu.
    Menu = 4,
}

impl Context {
    fn bit(self) -> u8 {
        1 << self as u8
    }
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Driving,
            2 => Self::Flying,
            3 => Self::Passenger,
            4 => Self::Menu,
            _ => Self::OnFoot,
        }
    }
}

const FOOT: u8 = 1;
const DRIVE: u8 = 2;
const FLY: u8 = 4;
const PASS: u8 = 8;
const MENUS: u8 = 16;
const PLAYING: u8 = FOOT | DRIVE | FLY | PASS;

/// What an action does to the pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Out {
    Button(u32),
    /// Sets an axis (index into [`PadState::axes`]) to a value.
    Axis(usize, f32),
    /// Nothing on the pad: AmericanM reads the action itself (push-to-talk).
    Held,
}

/// An action: its name (for `keybinds.txt` and scripts), where it applies,
/// what it does and its default keys (virtual-key codes).
pub struct Action {
    pub name: &'static str,
    pub when: u8,
    pub out: Out,
    pub keys: &'static [u8],
}

const fn act(name: &'static str, when: u8, out: Out, keys: &'static [u8]) -> Action {
    Action {
        name,
        when,
        out,
        keys,
    }
}

// Virtual keys.
const K_BACK: u8 = 0x08;
const K_TAB: u8 = 0x09;
const K_ENTER: u8 = 0x0d;
const K_SHIFT: u8 = 0x10;
const K_CTRL: u8 = 0x11;
const K_ESC: u8 = 0x1b;
const K_SPACE: u8 = 0x20;
const K_LEFT: u8 = 0x25;
const K_UP: u8 = 0x26;
const K_RIGHT: u8 = 0x27;
const K_DOWN: u8 = 0x28;
const K_NUM4: u8 = 0x64;
const K_NUM5: u8 = 0x65;
const K_NUM6: u8 = 0x66;
const K_NUM8: u8 = 0x68;
const K_F5: u8 = 0x74;

/// Every action, with the default keys: GTA V's PC layout, on this game's
/// pad buttons (checked in game: A jumps and climbs, X held sprints).
pub const ACTIONS: &[Action] = &[
    // On foot.
    act("move_forward", FOOT, Out::Axis(LY, 1.0), b"W"),
    act("move_back", FOOT, Out::Axis(LY, -1.0), b"S"),
    act("move_left", FOOT, Out::Axis(LX, -1.0), b"A"),
    act("move_right", FOOT, Out::Axis(LX, 1.0), b"D"),
    act("sprint", FOOT, Out::Button(X), &[K_SHIFT]),
    act("jump", FOOT, Out::Button(A), &[K_SPACE]),
    act("reload", FOOT, Out::Button(B), b"R"),
    act("cover", FOOT, Out::Button(RB), b"Q"),
    act("crouch", FOOT, Out::Button(LS), &[K_CTRL]),
    act("interact", FOOT, Out::Button(RIGHT), b"E"),
    act("look_behind", PLAYING, Out::Button(RS), b"C"),
    // Getting in and out.
    act("enter_vehicle", PLAYING, Out::Button(Y), b"F"),
    // Driving.
    act("accelerate", DRIVE, Out::Axis(RT, 1.0), b"W"),
    act("brake", DRIVE, Out::Axis(LT, 1.0), b"S"),
    act("steer_left", DRIVE, Out::Axis(LX, -1.0), b"A"),
    act("steer_right", DRIVE, Out::Axis(LX, 1.0), b"D"),
    act("handbrake", DRIVE, Out::Button(RB), &[K_SPACE]),
    act("horn", DRIVE, Out::Button(LS), b"E"),
    act("lean_forward", DRIVE, Out::Axis(LY, 1.0), &[K_SHIFT]),
    act("lean_back", DRIVE, Out::Axis(LY, -1.0), &[K_CTRL]),
    act("vehicle_aim", DRIVE, Out::Button(LB), &[]),
    // Flying.
    act("throttle_up", FLY, Out::Axis(RT, 1.0), b"W"),
    act("throttle_down", FLY, Out::Axis(LT, 1.0), b"S"),
    act("yaw_left", FLY, Out::Button(LB), b"A"),
    act("yaw_right", FLY, Out::Button(RB), b"D"),
    act("pitch_down", FLY, Out::Axis(LY, 1.0), &[K_NUM8]),
    act("pitch_up", FLY, Out::Axis(LY, -1.0), &[K_NUM5]),
    act("roll_left", FLY, Out::Axis(LX, -1.0), &[K_NUM4]),
    act("roll_right", FLY, Out::Axis(LX, 1.0), &[K_NUM6]),
    // Anywhere in the world.
    act(
        "weapon_wheel",
        FOOT | DRIVE | PASS,
        Out::Button(LB),
        &[K_TAB],
    ),
    // The game's phone: off unless a script turns it on (see `PHONE`).
    act("phone", PLAYING, Out::Button(UP), &[K_UP]),
    act("phone_select", PLAYING, Out::Button(A), &[K_ENTER]),
    act("phone_back", PLAYING, Out::Button(B), &[K_BACK]),
    act("dpad_down", PLAYING, Out::Button(DOWN), &[K_DOWN, b'Z']),
    act("dpad_left", PLAYING, Out::Button(LEFT), &[K_LEFT]),
    act("dpad_right", PLAYING, Out::Button(RIGHT), &[K_RIGHT]),
    act("pause", PLAYING, Out::Button(MENU), &[K_ESC, b'P']),
    act("map", PLAYING, Out::Button(VIEW), b"M"),
    // Voice chat: read by the voice thread, not the game.
    act("push_to_talk", PLAYING | MENUS, Out::Held, b"N"),
    act("voice_range", PLAYING, Out::Held, &[K_F5]),
    // Menus.
    act("menu_accept", MENUS, Out::Button(A), &[K_ENTER]),
    act("menu_back", MENUS, Out::Button(B), &[K_BACK, K_ESC]),
    act("menu_up", MENUS, Out::Button(UP), &[K_UP, b'W']),
    act("menu_down", MENUS, Out::Button(DOWN), &[K_DOWN, b'S']),
    act("menu_left", MENUS, Out::Button(LEFT), &[K_LEFT, b'A']),
    act("menu_right", MENUS, Out::Button(RIGHT), &[K_RIGHT, b'D']),
    act("menu_tab_left", MENUS, Out::Button(LB), b"Q"),
    act("menu_tab_right", MENUS, Out::Button(RB), b"E"),
    act("menu_option", MENUS, Out::Button(X), &[K_SPACE]),
];

/// The game's phone, as its controls: off by default (a sandbox has the
/// map and the players; a phone comes from scripts), on while a resource
/// has turned it on (`SetGamePhoneEnabled`).
pub const PHONE: &[&str] = &["phone", "phone_select", "phone_back"];

/// Controls that are off until a script turns them on.
pub fn off_by_default(action: &str) -> bool {
    PHONE.contains(&action)
}

/// A key's virtual-key code from its name in `keybinds.txt`.
pub fn key_code(name: &str) -> Option<u8> {
    let n = name.trim().to_ascii_uppercase();
    let named = [
        ("BACKSPACE", K_BACK),
        ("TAB", K_TAB),
        ("ENTER", K_ENTER),
        ("SHIFT", K_SHIFT),
        ("CTRL", K_CTRL),
        ("ALT", 0x12),
        ("ESC", K_ESC),
        ("SPACE", K_SPACE),
        ("LEFT", K_LEFT),
        ("UP", K_UP),
        ("RIGHT", K_RIGHT),
        ("DOWN", K_DOWN),
        ("CAPSLOCK", 0x14),
        ("PAGEUP", 0x21),
        ("PAGEDOWN", 0x22),
        ("END", 0x23),
        ("HOME", 0x24),
        ("INSERT", 0x2d),
        ("DELETE", 0x2e),
        ("MOUSE1", 0x01),
        ("MOUSE2", 0x02),
        ("MOUSE3", 0x04),
        ("MOUSE4", 0x05),
        ("MOUSE5", 0x06),
    ];
    if let Some(&(_, k)) = named.iter().find(|(s, _)| *s == n) {
        return Some(k);
    }
    if let Some(d) = n.strip_prefix("NUM").and_then(|d| d.parse::<u8>().ok())
        && d <= 9
    {
        return Some(0x60 + d);
    }
    if let Some(f) = n.strip_prefix('F').and_then(|d| d.parse::<u8>().ok())
        && (1..=12).contains(&f)
    {
        return Some(0x6f + f);
    }
    match n.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(*c),
        _ => None,
    }
}

/// The keys of every action: the defaults with `keybinds.txt` on top.
/// Returns the bindings and a line per problem in the file.
pub fn bindings(text: &str) -> (HashMap<&'static str, Vec<u8>>, Vec<String>) {
    let mut keys: HashMap<&'static str, Vec<u8>> =
        ACTIONS.iter().map(|a| (a.name, a.keys.to_vec())).collect();
    let mut problems = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, list)) = line.split_once('=') else {
            problems.push(format!("line {}: no '='", n + 1));
            continue;
        };
        let Some(a) = ACTIONS.iter().find(|a| a.name == name.trim()) else {
            problems.push(format!("line {}: no action {:?}", n + 1, name.trim()));
            continue;
        };
        let mut codes = Vec::new();
        for k in list.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            match key_code(k) {
                Some(c) => codes.push(c),
                None => problems.push(format!("line {}: no key {k:?}", n + 1)),
            }
        }
        keys.insert(a.name, codes);
    }
    (keys, problems)
}

/// Whether a `keybinds.txt` binds anything (a line that is not a comment).
pub fn has_bindings(text: &str) -> bool {
    text.lines()
        .any(|l| !l.split('#').next().unwrap_or("").trim().is_empty())
}

/// A key's name for `keybinds.txt` (the reverse of [`key_code`]).
pub fn key_name(vk: u8) -> String {
    let named = [
        (K_BACK, "Backspace"),
        (K_TAB, "Tab"),
        (K_ENTER, "Enter"),
        (K_SHIFT, "Shift"),
        (K_CTRL, "Ctrl"),
        (K_ESC, "Esc"),
        (K_SPACE, "Space"),
        (K_LEFT, "Left"),
        (K_UP, "Up"),
        (K_RIGHT, "Right"),
        (K_DOWN, "Down"),
        (0x12, "Alt"),
        (0x14, "CapsLock"),
        (0x21, "PageUp"),
        (0x22, "PageDown"),
        (0x23, "End"),
        (0x24, "Home"),
        (0x2d, "Insert"),
        (0x2e, "Delete"),
        (0x01, "Mouse1"),
        (0x02, "Mouse2"),
        (0x04, "Mouse3"),
        (0x05, "Mouse4"),
        (0x06, "Mouse5"),
    ];
    match named.iter().find(|(k, _)| *k == vk) {
        Some((_, n)) => (*n).to_owned(),
        None if (0x60..=0x69).contains(&vk) => format!("Num{}", vk - 0x60),
        None if (0x70..=0x7b).contains(&vk) => format!("F{}", vk - 0x6f),
        None => char::from(vk).to_string(),
    }
}

/// A `keybinds.txt` listing every action with its default keys, all
/// commented out.
pub fn reference() -> String {
    let mut s = String::from(
        "# AmericanM key bindings. Uncomment a line and change its keys:\n\
         # action = Key, Key   (letters, digits, F1-F12, Num0-Num9, Space, Enter,\n\
         # Esc, Tab, Shift, Ctrl, Alt, Backspace, CapsLock, Up, Down, Left, Right).\n\
         # An empty list unbinds. The mouse (camera, fire, aim) is separate.\n\n",
    );
    for a in ACTIONS {
        let keys: Vec<String> = a.keys.iter().map(|&k| key_name(k)).collect();
        s.push_str(&format!("# {} = {}\n", a.name, keys.join(", ")));
    }
    s
}

/// What the keys held add to the pad, and the pad buttons to clear first.
#[derive(Debug, Default, PartialEq)]
pub struct Frame {
    pub add: PadState,
    pub clear: u32,
    /// Actions active, by name (for `IsControlPressed`).
    pub pressed: Vec<&'static str>,
}

/// One frame's keyboard contribution in `ctx`, `held(vk)` saying whether a
/// key is down.
pub fn frame(
    ctx: Context,
    keys: &HashMap<&'static str, Vec<u8>>,
    disabled: &HashSet<String>,
    held: &dyn Fn(u8) -> bool,
) -> Frame {
    let mut f = Frame::default();
    let here = || ACTIONS.iter().filter(|a| a.when & ctx.bit() != 0);
    // Buttons that something still on here presses.
    let in_use = here()
        .filter(|a| !disabled.contains(a.name))
        .fold(0, |all, a| match a.out {
            Out::Button(b) => all | b,
            Out::Axis(..) | Out::Held => all,
        });
    for a in here() {
        if disabled.contains(a.name) {
            // Off for the pad too: a script turning the horn off means no
            // horn from any device. A button another control here still
            // uses stays (the phone's select is the jump on foot).
            if let Out::Button(b) = a.out {
                f.clear |= b & !in_use;
            }
            continue;
        }
        let down = keys
            .get(a.name)
            .is_some_and(|ks| ks.iter().any(|&k| held(k)));
        if !down {
            continue;
        }
        f.pressed.push(a.name);
        match a.out {
            Out::Button(b) => f.add.buttons |= b,
            Out::Held => {}
            Out::Axis(i, v) => {
                // Two opposite keys cancel out, as on a stick.
                f.add.axes[i] = (f.add.axes[i] + v).clamp(-1.0, 1.0);
            }
        }
    }
    f
}

/// Keeps the game's idle camera (the cinematic shots of the player after a
/// while without input) from starting: after [`IDLE_NUDGE_AFTER`] without
/// input, the right stick is moved for one reading one way and for the
/// next the other way, which the game counts as input; the camera ends
/// where it was.
#[derive(Debug, Default)]
pub struct IdleNudge {
    /// When input was last seen (ms on the caller's clock).
    last_input: u64,
    /// The nudge's second half is due.
    back: bool,
}

/// Idle time before a nudge, in ms (the game's idle camera starts later).
pub const IDLE_NUDGE_AFTER: u64 = 10_000;
/// How far the right stick moves for a nudge.
const NUDGE: f32 = 0.3;

impl IdleNudge {
    /// The right stick's X to put on this reading, if any.
    pub fn step(&mut self, state: &PadState, now_ms: u64) -> Option<f32> {
        if self.back {
            self.back = false;
            return Some(-NUDGE);
        }
        let active = state.buttons != 0 || state.axes.iter().any(|a| a.abs() > 0.2);
        if active {
            self.last_input = now_ms;
            return None;
        }
        if now_ms.saturating_sub(self.last_input) >= IDLE_NUDGE_AFTER {
            self.last_input = now_ms;
            self.back = true;
            return Some(NUDGE);
        }
        None
    }
}

/// Puts a frame onto a device's state, the way the title merges devices.
pub fn merge(state: &mut PadState, f: &Frame) {
    state.buttons = (state.buttons & !f.clear) | f.add.buttons;
    for (s, a) in state.axes.iter_mut().zip(f.add.axes) {
        if a.abs() > s.abs() {
            *s = a;
        }
    }
}

// --- Live state -----------------------------------------------------------

static INSTALLED: AtomicBool = AtomicBool::new(false);
static CONTEXT: AtomicU8 = AtomicU8::new(Context::OnFoot as u8);
/// Keys go to the game: its window is in front and no page has them.
static GAME_HAS_KEYS: AtomicBool = AtomicBool::new(true);
static KEYS: RwLock<Option<HashMap<&'static str, Vec<u8>>>> = RwLock::new(None);
/// Actions turned off, by resource.
static DISABLED: Mutex<Option<Said>> = Mutex::new(None);
static DISABLED_ALL: RwLock<Option<HashSet<String>>> = RwLock::new(None);
/// The controls off before any script said anything.
static DEFAULT_OFF: std::sync::LazyLock<HashSet<String>> =
    std::sync::LazyLock::new(|| controls_off(&HashMap::new()));
static PRESSED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static CALLS: AtomicUsize = AtomicUsize::new(0);
/// The buttons of the last reading, after the keys (for the input trace).
static LAST_BUTTONS: AtomicU32 = AtomicU32::new(0);
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static IDLE: Mutex<IdleNudge> = Mutex::new(IdleNudge {
    last_input: 0,
    back: false,
});

/// Whether the hook is in (for the log).
pub fn installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// Pad readings seen (for the log: the hook is live).
pub fn readings() -> usize {
    CALLS.load(Ordering::Relaxed)
}

/// The situation the keys are read for now.
pub fn context() -> Context {
    Context::from_u8(CONTEXT.load(Ordering::Relaxed))
}

/// The pad buttons of the last reading, keys included.
pub fn last_buttons() -> u32 {
    LAST_BUTTONS.load(Ordering::Relaxed)
}

pub fn set_context(c: Context) {
    CONTEXT.store(c as u8, Ordering::Relaxed);
}

static PAGE_HAS_KEYS: AtomicBool = AtomicBool::new(false);

/// A page (console, menu) has the keyboard: the game gets no keys.
pub fn set_page_has_keys(on: bool) {
    PAGE_HAS_KEYS.store(on, Ordering::Relaxed);
}

/// Keeps the situation and who has the keys up to date (20 times a
/// second), for the rest of the game's life.
pub fn track(base: usize) {
    use crate::game_state::{self, Seat};
    let mem = am_memscan::SelfProcess;
    loop {
        let ctx = if game_state::paused(&mem, base) {
            Context::Menu
        } else {
            match game_state::seat(&mem, base) {
                Some(Seat::Driver) => Context::Driving,
                Some(Seat::Pilot) => Context::Flying,
                Some(Seat::Passenger) => Context::Passenger,
                None => Context::OnFoot,
            }
        };
        set_context(ctx);
        MAP_OPEN.store(game_state::map_open(&mem, base), Ordering::Relaxed);
        if !WHEEL_HOOKED.load(Ordering::Relaxed) {
            hook_wheel();
        }
        crate::pausemouse::set_open(
            ctx == Context::Menu && game_state::pause_menu_open(&mem, base),
        );
        GAME_HAS_KEYS.store(
            crate::frontend::in_front() && !PAGE_HAS_KEYS.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The keys bound to `action` now.
pub fn keys_of(action: &str) -> Vec<u8> {
    KEYS.read()
        .ok()
        .and_then(|g| g.as_ref().and_then(|k| k.get(action).cloned()))
        .unwrap_or_default()
}

/// Loads `keybinds.txt` (missing: the defaults). Returns the problems.
pub fn load_bindings(text: &str) -> Vec<String> {
    let (k, problems) = bindings(text);
    if let Ok(mut g) = KEYS.write() {
        *g = Some(k);
    }
    problems
}

/// What each resource said about controls: on (`true`) or off.
type Said = HashMap<String, HashMap<String, bool>>;

/// The controls that are off: any resource turned it off, or it is off by
/// default and no resource turned it on.
pub fn controls_off(said: &Said) -> HashSet<String> {
    ACTIONS
        .iter()
        .map(|a| a.name)
        .filter(|&name| {
            let votes = || said.values().filter_map(|m| m.get(name));
            let any_off = votes().any(|&on| !on);
            let any_on = votes().any(|&on| on);
            any_off || (off_by_default(name) && !any_on)
        })
        .map(str::to_owned)
        .collect()
}

/// Turns an action off (or back on) for `resource`. False for no such
/// action.
pub fn set_enabled(resource: &str, action: &str, enabled: bool) -> bool {
    if !ACTIONS.iter().any(|a| a.name == action) {
        return false;
    }
    let mut g = DISABLED.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    let said = map.entry(resource.to_owned()).or_default();
    if enabled && !off_by_default(action) {
        // Back to normal: nothing to remember.
        said.remove(action);
    } else {
        said.insert(action.to_owned(), enabled);
    }
    publish(map);
    true
}

/// The game's phone on or off for `resource` (`SetGamePhoneEnabled`).
pub fn set_phone_enabled(resource: &str, enabled: bool) {
    for name in PHONE {
        set_enabled(resource, name, enabled);
    }
}

/// A stopped resource's controls go back to the defaults (the phone off).
pub fn resource_stopped(resource: &str) {
    let mut g = DISABLED.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if map.remove(resource).is_some() {
        publish(map);
    }
}

fn publish(map: &Said) {
    if let Ok(mut g) = DISABLED_ALL.write() {
        *g = Some(controls_off(map));
    }
}

/// Actions held at the last pad reading.
pub fn pressed() -> Vec<&'static str> {
    PRESSED.lock().map(|p| p.clone()).unwrap_or_default()
}

// --- Scripted input (AMERICANM_KEY_SCRIPT) ----------------------------------

/// One step of a key script: at `at` seconds, hold a key or a pad button
/// for `ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptStep {
    pub at: f32,
    pub what: Scripted,
    pub ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scripted {
    /// A key (virtual-key code), as if the player held it: it goes through
    /// the bindings like a real key.
    Key(u8),
    /// A pad button, added to the reading as it is.
    Pad(u32),
}

/// The pad buttons by name.
const PAD_NAMES: [(&str, u32); 14] = [
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("MENU", MENU),
    ("VIEW", VIEW),
    ("UP", UP),
    ("DOWN", DOWN),
    ("LEFT", LEFT),
    ("RIGHT", RIGHT),
    ("LB", LB),
    ("RB", RB),
    ("LS", LS),
    ("RS", RS),
];

/// Reads a key script: a step a line, `<seconds> key <KEY> [ms]` or
/// `<seconds> pad <BUTTON> [ms]` (150 ms when left out), seconds counted
/// from when the player is in the world; `#` starts a comment.
pub fn parse_key_script(text: &str) -> Result<Vec<ScriptStep>, String> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| format!("line {}: {why}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        let (at, kind, name, ms) = match words.as_slice() {
            [at, kind, name] => (*at, *kind, *name, "150"),
            [at, kind, name, ms] => (*at, *kind, *name, *ms),
            _ => return Err(bad("not `<seconds> key|pad <name> [ms]`")),
        };
        let at: f32 = at
            .trim_end_matches('s')
            .parse()
            .map_err(|_| bad("no time"))?;
        let ms: u64 = ms.parse().map_err(|_| bad("no duration"))?;
        let what = match kind {
            "key" => Scripted::Key(key_code(name).ok_or_else(|| bad("no such key"))?),
            "pad" => {
                let up = name.to_ascii_uppercase();
                let bit = PAD_NAMES
                    .iter()
                    .find(|(n, _)| *n == up)
                    .ok_or_else(|| bad("no such pad button"))?
                    .1;
                Scripted::Pad(bit)
            }
            _ => return Err(bad("neither key nor pad")),
        };
        steps.push(ScriptStep { at, what, ms });
    }
    Ok(steps)
}

/// Scripted keys and buttons held now, each until its time.
static SCRIPTED: Mutex<Vec<(Scripted, Instant)>> = Mutex::new(Vec::new());

/// Holds a scripted key or button for `ms` from now.
pub fn hold_scripted(what: Scripted, ms: u64) {
    let until = Instant::now() + std::time::Duration::from_millis(ms);
    if let Ok(mut s) = SCRIPTED.lock() {
        s.push((what, until));
    }
}

/// The scripted keys held now and the scripted pad buttons.
fn scripted_now() -> (Vec<u8>, u32) {
    let Ok(mut s) = SCRIPTED.lock() else {
        return (Vec::new(), 0);
    };
    let now = Instant::now();
    s.retain(|(_, until)| *until > now);
    let mut keys = Vec::new();
    let mut pad = 0;
    for (what, _) in s.iter() {
        match what {
            Scripted::Key(k) => keys.push(*k),
            Scripted::Pad(b) => pad |= b,
        }
    }
    (keys, pad)
}

fn key_down(vk: u8) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: reads key state only.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

type GetState = extern "system" fn(usize, *mut PadState) -> bool;

extern "system" fn on_pad(reading: usize, state: *mut PadState, real: usize) -> bool {
    // SAFETY: the call the title was about to make, with its arguments.
    let ok = unsafe { std::mem::transmute::<usize, GetState>(real)(reading, state) };
    CALLS.fetch_add(1, Ordering::Relaxed);
    if !ok || state.is_null() {
        return ok;
    }
    let ctx = Context::from_u8(CONTEXT.load(Ordering::Relaxed));
    let keys_on = GAME_HAS_KEYS.load(Ordering::Relaxed);
    let defaults = std::sync::LazyLock::force(&DEFAULT_OFF);
    let disabled = DISABLED_ALL.read().ok();
    let disabled = disabled
        .as_ref()
        .and_then(|d| d.as_ref())
        .unwrap_or(defaults);
    let keys = KEYS.read().ok();
    let Some(keys) = keys.as_ref().and_then(|k| k.as_ref()) else {
        return ok;
    };
    let (sim_keys, sim_pad) = scripted_now();
    let real_or_sim = |vk: u8| sim_keys.contains(&vk) || key_down(vk);
    let sim_only = |vk: u8| sim_keys.contains(&vk);
    let keys_on = keys_on && !capture_step(&real_or_sim);
    let held: &dyn Fn(u8) -> bool = if keys_on { &real_or_sim } else { &sim_only };
    let f = frame(ctx, keys, disabled, held);
    // SAFETY: the title's 28-byte state, just filled in.
    let state = unsafe { &mut *state };
    merge(state, &f);
    state.buttons |= sim_pad;
    LAST_BUTTONS.store(state.buttons, Ordering::Relaxed);
    let now = STARTED.get_or_init(Instant::now).elapsed().as_millis() as u64;
    // Not in menus: on the pause map the right stick turns the map.
    if ctx != Context::Menu
        && let Ok(mut idle) = IDLE.lock()
        && let Some(rx) = idle.step(state, now)
    {
        state.axes[4] = rx;
    }
    if let Ok(mut p) = PRESSED.lock() {
        *p = f.pressed;
    }
    // These open the map's category lists and its other tabs, which are
    // not there (but the personal category, when it is the only one).
    // Before the injected taps: the map's own Up goes through.
    if MAP_OPEN.load(Ordering::Relaxed) && crate::pmhook::map_only() {
        state.buttons &= !crate::mapbar::pad_mask();
    }
    if let Ok(mut q) = TAPS.lock() {
        state.buttons |= q.step(now);
    }
    let a = state.buttons & A != 0;
    if a && !ACCEPT_DOWN.swap(a, Ordering::Relaxed) {
        ACCEPTS.fetch_add(1, Ordering::Relaxed);
    } else if !a {
        ACCEPT_DOWN.store(false, Ordering::Relaxed);
    }
    map_mouse_step(state, keys_on);
    ok
}

// --- The mouse on the pause map (see `crate::map_mouse`) ------------------

static MAP_OPEN: AtomicBool = AtomicBool::new(false);
static WHEEL_HOOKED: AtomicBool = AtomicBool::new(false);
/// Wheel movement (WHEEL_DELTA units, away from the player positive) not yet
/// read.
static WHEEL: AtomicI32 = AtomicI32::new(0);

struct MapMouseState {
    logic: crate::map_mouse::MapMouse,
    last: Option<Instant>,
    /// The scripted mouse (`AMERICANM_MAP_MOUSE_TEST`) and when the map
    /// opened.
    test: Option<(crate::map_mouse::Script, Option<Instant>)>,
    events: Vec<crate::map_mouse::Event>,
    was_open: bool,
}

static MAP_MOUSE: Mutex<Option<MapMouseState>> = Mutex::new(None);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the map mouse did since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

fn note(s: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(s);
    }
}

/// Reads `AMERICANM_MAP_MOUSE_TEST` (a file of scripted mouse steps).
fn map_mouse_init() -> MapMouseState {
    let test = std::env::var_os("AMERICANM_MAP_MOUSE_TEST").and_then(|p| {
        let text = std::fs::read_to_string(&p).ok()?;
        match crate::map_mouse::Script::parse(&text) {
            Ok(s) => {
                note("scripted mouse on (AMERICANM_MAP_MOUSE_TEST)".into());
                Some((s, None))
            }
            Err(e) => {
                note(format!("AMERICANM_MAP_MOUSE_TEST: {e}"));
                None
            }
        }
    });
    MapMouseState {
        logic: crate::map_mouse::MapMouse::default(),
        last: None,
        test,
        events: Vec::new(),
        was_open: false,
    }
}

/// The mouse now: cursor in client heights, buttons, wheel notches.
fn real_mouse() -> Option<(crate::map_mouse::Sample, f32)> {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos};
    let hwnd = HWND(crate::game_window()? as *mut _);
    let mut p = POINT::default();
    let mut r = RECT::default();
    // SAFETY: queries on the game's window.
    unsafe {
        GetCursorPos(&mut p).ok()?;
        if !ScreenToClient(hwnd, &mut p).as_bool() {
            return None;
        }
        GetClientRect(hwnd, &mut r).ok()?;
    }
    let h = (r.bottom - r.top).max(1) as f32;
    let w = (r.right - r.left).max(1) as f32;
    // Whole notches; a fine-scrolling wheel's rest stays for later.
    let raw = WHEEL.load(Ordering::Relaxed);
    let notches = raw / 120;
    WHEEL.fetch_sub(notches * 120, Ordering::Relaxed);
    Some((
        crate::map_mouse::Sample {
            x: p.x as f32 / h,
            y: p.y as f32 / h,
            left: key_down(0x01),
            right: key_down(0x02),
            middle: key_down(0x04),
            wheel: notches,
        },
        w / h,
    ))
}

fn map_mouse_step(state: &mut PadState, keys_on: bool) {
    use crate::map_mouse::Event;
    let Ok(mut g) = MAP_MOUSE.lock() else { return };
    let m = g.get_or_insert_with(map_mouse_init);
    let now = Instant::now();
    let dt = m.last.map_or(0.0, |l| now.duration_since(l).as_secs_f32());
    m.last = Some(now);
    let open = MAP_OPEN.load(Ordering::Relaxed);
    let (sample, aspect) = if let Some((script, since)) = m.test.as_mut() {
        if !open {
            if since.take().is_some() {
                script.rewind();
            }
            (Default::default(), 16.0 / 9.0)
        } else {
            let t0 = *since.get_or_insert(now);
            let ms = now.duration_since(t0).as_millis() as u64;
            (script.sample(ms), 16.0 / 9.0)
        }
    } else if open && keys_on {
        match real_mouse() {
            Some(s) => s,
            None => return,
        }
    } else {
        // Wheel turns while the map is shut are not for it.
        WHEEL.store(0, Ordering::Relaxed);
        (Default::default(), 16.0 / 9.0)
    };
    let open = open && (keys_on || m.test.is_some());
    if open != m.was_open {
        m.was_open = open;
        note(format!("map {}", if open { "open" } else { "shut" }));
    }
    let mut events = std::mem::take(&mut m.events);
    let out = m
        .logic
        .step(open, sample, dt, (aspect / 2.0, 0.5), &mut events);
    for e in events.drain(..) {
        note(match e {
            Event::DragStart => format!("drag from {:.3} {:.3}", sample.x, sample.y),
            Event::DragEnd => format!("drag ended at {:.3} {:.3}", sample.x, sample.y),
            Event::Click(x, y) => format!("click at {x:.3} {y:.3}: moving it under the reticle"),
            Event::Waypoint => "waypoint: X pressed".into(),
            Event::Zoom(n) => format!("wheel {n:+}"),
            Event::Centre => "middle button: centre on the player".into(),
        });
    }
    m.events = events;
    let further = |s: &mut f32, v: f32| {
        if v.abs() > s.abs() {
            *s = v;
        }
    };
    further(&mut state.axes[LX], out.lx);
    further(&mut state.axes[LY], out.ly);
    further(&mut state.axes[LT], out.lt);
    further(&mut state.axes[RT], out.rt);
    if out.x {
        state.buttons |= X;
    }
    if out.ls {
        state.buttons |= LS;
    }
}

/// Watches the game window's thread for wheel messages (larp has its raw
/// mouse input; this only looks at the messages going by).
fn hook_wheel() {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetWindowThreadProcessId, HC_ACTION, MOUSEHOOKSTRUCTEX, SetWindowsHookExW,
        WH_MOUSE, WM_MOUSEWHEEL,
    };
    unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && w.0 as u32 == WM_MOUSEWHEEL && l.0 != 0 {
            // SAFETY: for WM_MOUSEWHEEL the hook gets a MOUSEHOOKSTRUCTEX.
            let data = unsafe { (*(l.0 as *const MOUSEHOOKSTRUCTEX)).mouseData };
            let delta = (data >> 16) as u16 as i16;
            if MAP_OPEN.load(Ordering::Relaxed) {
                WHEEL.fetch_add(i32::from(delta), Ordering::Relaxed);
            }
        }
        // SAFETY: passes the message on unchanged.
        unsafe { CallNextHookEx(None, code, w, l) }
    }
    let Some(hwnd) = crate::game_window() else {
        return;
    };
    // SAFETY: a query, then a hook on a thread of this process with a
    // procedure in this module (no module handle needed for that).
    unsafe {
        let tid = GetWindowThreadProcessId(HWND(hwnd as *mut _), None);
        if tid == 0 {
            return;
        }
        match SetWindowsHookExW(WH_MOUSE, Some(on_mouse), None, tid) {
            Ok(_) => {
                WHEEL_HOOKED.store(true, Ordering::Relaxed);
                note(format!("wheel watched on the game window's thread {tid}"));
            }
            Err(e) => {
                WHEEL_HOOKED.store(true, Ordering::Relaxed);
                note(format!("wheel not watched: {e}"));
            }
        }
    }
}

// --- Injected taps ----------------------------------------------------------

/// How long an injected button is held, and the pause after it (ms): long
/// enough for the title to see a press and a release between two taps.
const TAP_HOLD: u64 = 70;
const TAP_GAP: u64 = 90;
/// The longest hold a test may ask for (ms).
const TAP_HOLD_MAX: u64 = 5000;

/// Buttons tapped for us (mouse clicks in the pause menu, tests), one at a
/// time: pressed for [`TAP_HOLD`] (or as long as asked), then released for
/// [`TAP_GAP`].
#[derive(Debug, Default)]
pub struct TapQueue {
    /// Buttons and how long to hold them (ms).
    queue: std::collections::VecDeque<(u32, u64)>,
    /// The tap in progress: buttons, hold, and when it started.
    current: Option<(u32, u64, u64)>,
}

impl TapQueue {
    pub fn push(&mut self, buttons: u32) {
        self.push_held(buttons, TAP_HOLD);
    }

    /// Queues `buttons`, held for `hold_ms` (at most [`TAP_HOLD_MAX`]).
    pub fn push_held(&mut self, buttons: u32, hold_ms: u64) {
        if self.queue.len() < 64 {
            self.queue.push_back((buttons, hold_ms.min(TAP_HOLD_MAX)));
        }
    }

    pub fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.current.is_none()
    }

    /// The buttons to add to the reading taken at `now_ms`.
    pub fn step(&mut self, now_ms: u64) -> u32 {
        if let Some((b, hold, t)) = self.current {
            let age = now_ms.saturating_sub(t);
            if age < hold {
                return b;
            }
            if age < hold + TAP_GAP {
                return 0;
            }
            self.current = None;
        }
        match self.queue.pop_front() {
            Some((b, hold)) => {
                self.current = Some((b, hold, now_ms));
                b
            }
            None => 0,
        }
    }
}

static TAPS: Mutex<TapQueue> = Mutex::new(TapQueue {
    queue: std::collections::VecDeque::new(),
    current: None,
});

/// Taps `buttons` on the pad after the taps already queued.
pub fn tap(buttons: u32) {
    if let Ok(mut q) = TAPS.lock() {
        q.push(buttons);
    }
}

/// No injected tap is queued or in progress.
pub fn taps_done() -> bool {
    TAPS.lock().map(|q| q.is_idle()).unwrap_or(true)
}

/// A pad button by name (`A`, `MENU`, `DOWN`, ...).
pub fn button(name: &str) -> Option<u32> {
    Some(match name.trim().to_ascii_uppercase().as_str() {
        "MENU" => MENU,
        "VIEW" => VIEW,
        "A" => A,
        "B" => B,
        "X" => X,
        "Y" => Y,
        "UP" => UP,
        "DOWN" => DOWN,
        "LEFT" => LEFT,
        "RIGHT" => RIGHT,
        "LB" => LB,
        "RB" => RB,
        _ => return None,
    })
}

/// A `pad-taps.txt` token: a button name, held for the default time, or
/// `NAME*MS` to hold it for MS milliseconds (`A*400`: a slow game, about
/// 8 frames a second while loading or under the layer, misses a 70 ms tap).
fn tap_token(token: &str) -> Option<(u32, u64)> {
    match token.split_once('*') {
        Some((name, ms)) => Some((button(name)?, ms.trim().parse().ok()?)),
        None => Some((button(token)?, TAP_HOLD)),
    }
}

/// Test aid (`AMERICANM_PAD_TAPS=1`): taps the buttons named in
/// `pad-taps.txt` in `AMERICANM_HOME` (whitespace-separated; `A*400`
/// holds A for 400 ms), then deletes the file. A `{..}` line goes to the
/// pause menu's mouse as if its page had sent it. Lets a test drive the
/// game's menus while it runs.
pub fn tap_file_loop(home: std::path::PathBuf) {
    let file = home.join("pad-taps.txt");
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let _ = std::fs::remove_file(&file);
        for l in text.lines() {
            if l.trim_start().starts_with('{') {
                crate::pausemouse::from_page(l);
                continue;
            }
            for (b, hold) in l.split_whitespace().filter_map(tap_token) {
                if let Ok(mut q) = TAPS.lock() {
                    q.push_held(b, hold);
                }
            }
        }
    }
}

/// Wraps the pad update's state read with [`on_pad`].
pub fn install(image: usize) -> Result<(), String> {
    let site = image + SITE;
    // SAFETY: this build's code, read before it is changed.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, SITE_BYTES.len()) };
    if found != SITE_BYTES {
        return Err(format!("pad read site at {SITE:#x} is not as expected"));
    }
    if KEYS.read().map(|k| k.is_none()).unwrap_or(true) {
        load_bindings("");
    }
    // mov rax, [r12]; mov r8, [rax+0xb0]; mov rax, on_pad; call rax; then
    // back. rcx and rdx are as the title set them; the stack is as it left
    // it for its own call (aligned, with its shadow space).
    let mut thunk = Vec::with_capacity(32);
    thunk.extend_from_slice(&SITE_BYTES[..4]);
    thunk.extend_from_slice(&[0x4c, 0x8b, 0x80, 0xb0, 0x00, 0x00, 0x00]);
    thunk.extend_from_slice(&[0x48, 0xb8]);
    thunk.extend_from_slice(&(on_pad as *const () as u64).to_le_bytes());
    thunk.extend_from_slice(&[0xff, 0xd0]);
    // SAFETY: the site was checked above; the pad update has not run yet
    // (this is called when the title is mapped).
    unsafe { hook::patch_with_thunk(site, SITE_BYTES.len(), &thunk, image + AFTER) }
        .map_err(|e| format!("pad read site: {e:?}"))?;
    INSTALLED.store(true, Ordering::Relaxed);
    Ok(())
}

// --- Binding a key from the settings screen ------------------------------

/// What a key capture ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Captured {
    /// This key.
    Key(u8),
    /// No key (Delete).
    Clear,
    /// Keep the keys (Esc).
    Cancel,
}

#[derive(Default)]
struct Capture {
    /// Waiting for a key.
    waiting: bool,
    /// Keys down when the capture started (or the key just taken): not
    /// news until let go, and the game gets no keys while any is down.
    held: Vec<u8>,
    got: Option<Captured>,
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);
/// Times the pad's A (the menus' accept, Enter on the keyboard) went down.
static ACCEPTS: AtomicU32 = AtomicU32::new(0);
static ACCEPT_DOWN: AtomicBool = AtomicBool::new(false);

/// The keys a capture can take: those `keybinds.txt` can name, but the
/// mouse's two main buttons (they work the menus).
fn capturable() -> impl Iterator<Item = u8> {
    (0x03..=0xfe).filter(|&k| k != 0x01 && k != 0x02 && key_code(&key_name(k)) == Some(k))
}

/// One step of a capture with `down` saying which keys are down: forgets
/// the held keys let go, then takes the first new key. Esc cancels and
/// Delete clears.
fn capture_scan(held: &mut Vec<u8>, down: &dyn Fn(u8) -> bool) -> Option<Captured> {
    held.retain(|&k| down(k));
    let k = capturable().find(|&k| down(k) && !held.contains(&k))?;
    held.push(k);
    Some(match k {
        K_ESC => Captured::Cancel,
        0x2e => Captured::Clear,
        k => Captured::Key(k),
    })
}

/// Starts waiting for a key: from now the game gets no keys until one is
/// pressed (and let go).
pub fn capture_start() {
    let held = capturable().filter(|&k| key_down(k)).collect();
    *CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Capture {
        waiting: true,
        held,
        got: None,
    });
}

/// Stops waiting (nothing taken).
pub fn capture_stop() {
    if let Some(c) = CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.waiting = false;
    }
}

/// What the capture ended with, once.
pub fn capture_take() -> Option<Captured> {
    CAPTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|c| c.got.take())
}

/// Whether a capture is waiting for a key.
pub fn capturing() -> bool {
    CAPTURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|c| c.waiting)
}

/// A pad reading's step of the capture: whether the game must not get the
/// keyboard now.
fn capture_step(down: &dyn Fn(u8) -> bool) -> bool {
    let Ok(mut g) = CAPTURE.try_lock() else {
        return true;
    };
    let Some(c) = g.as_mut() else {
        return false;
    };
    if c.waiting {
        if let Some(got) = capture_scan(&mut c.held, down) {
            c.waiting = false;
            c.got = Some(got);
        }
        return true;
    }
    c.held.retain(|&k| down(k));
    !c.held.is_empty()
}

/// How many times the menus' accept has been pressed (pad A or its keys).
pub fn accepts() -> u32 {
    ACCEPTS.load(Ordering::Relaxed)
}

/// `text` (a `keybinds.txt`) with `action` bound to `keys`: its line
/// (commented out or not) replaced, or added at the end.
pub fn with_binding(text: &str, action: &str, keys: &[u8]) -> String {
    let names: Vec<String> = keys.iter().map(|&k| key_name(k)).collect();
    let line = format!("{action} = {}", names.join(", "));
    let is_it = |l: &str| {
        let l = l.trim_start().trim_start_matches('#').trim_start();
        l.split_once('=').is_some_and(|(n, _)| n.trim() == action)
    };
    let mut out = Vec::new();
    let mut done = false;
    for l in text.lines() {
        if is_it(l) {
            if !done {
                out.push(line.clone());
                done = true;
            }
        } else {
            out.push(l.to_owned());
        }
    }
    if !done {
        out.push(line);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Binds `action` to `keys` now and in `keybinds.txt` in `home`.
pub fn set_binding(home: &std::path::Path, action: &str, keys: &[u8]) -> std::io::Result<()> {
    let file = home.join("keybinds.txt");
    let text = std::fs::read_to_string(&file).unwrap_or_else(|_| reference());
    let text = with_binding(&text, action, keys);
    std::fs::write(&file, &text)?;
    load_bindings(&text);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held_of(keys: &'static [u8]) -> impl Fn(u8) -> bool {
        move |k| keys.contains(&k)
    }

    #[test]
    fn e_is_the_horn_only_when_driving_and_ctrl_crouches_only_on_foot() {
        let (k, _) = bindings("");
        let none = HashSet::new();
        let e = held_of(b"E");
        assert_eq!(frame(Context::Driving, &k, &none, &e).add.buttons, LS);
        // On foot E is the context action (d-pad right).
        assert_eq!(frame(Context::OnFoot, &k, &none, &e).add.buttons, RIGHT);
        let ctrl = held_of(&[K_CTRL]);
        assert_eq!(frame(Context::OnFoot, &k, &none, &ctrl).add.buttons, LS);
        let car = frame(Context::Driving, &k, &none, &ctrl);
        assert_eq!((car.add.buttons, car.add.axes[LY]), (0, -1.0), "lean back");
    }

    #[test]
    fn space_jumps_and_shift_sprints_on_this_games_buttons() {
        // Checked in game: A jumps (and climbs fences), X held sprints.
        let (k, _) = bindings("");
        let none = HashSet::new();
        let foot = |keys: &'static [u8]| frame(Context::OnFoot, &k, &none, &held_of(keys));
        assert_eq!(foot(&[K_SPACE]).add.buttons, A);
        assert_eq!(foot(&[K_SHIFT]).add.buttons, X);
        // Driving, Space is the handbrake.
        let car = frame(Context::Driving, &k, &none, &held_of(&[K_SPACE]));
        assert_eq!(car.add.buttons, RB);
    }

    #[test]
    fn w_walks_on_foot_and_accelerates_driving() {
        let (k, _) = bindings("");
        let none = HashSet::new();
        let w = held_of(b"W");
        let foot = frame(Context::OnFoot, &k, &none, &w);
        assert_eq!(foot.add.axes[LY], 1.0);
        assert_eq!(foot.pressed, vec!["move_forward"]);
        let car = frame(Context::Driving, &k, &none, &w);
        assert_eq!((car.add.axes[RT], car.add.axes[LY]), (1.0, 0.0));
        let ad = held_of(b"AD");
        assert_eq!(frame(Context::OnFoot, &k, &none, &ad).add.axes[LX], 0.0);
    }

    #[test]
    fn a_disabled_action_ignores_its_keys_and_clears_the_pad_button() {
        let (k, _) = bindings("");
        let off: HashSet<String> = ["horn".to_owned()].into();
        let f = frame(Context::Driving, &k, &off, &held_of(b"E"));
        assert_eq!((f.add.buttons, f.clear), (0, LS));
        let mut pad = PadState {
            buttons: LS | A,
            axes: [0.0, 0.5, 0.0, -0.2, 0.0, 0.0],
        };
        merge(&mut pad, &f);
        assert_eq!(pad.buttons, A);
        // Not driving, the same button is the crouch and stays.
        let f = frame(Context::OnFoot, &k, &off, &held_of(b""));
        assert_eq!(f.clear, 0);
    }

    #[test]
    fn the_phone_is_off_by_default_for_keys_and_pads_but_not_in_menus() {
        let (k, _) = bindings("");
        let off = controls_off(&HashMap::new());
        assert_eq!(off, PHONE.iter().map(|s| s.to_string()).collect());
        let f = frame(Context::OnFoot, &k, &off, &held_of(&[K_UP, K_ENTER]));
        // Up opens nothing and the pad's d-pad up is held back; Enter (the
        // phone's select) presses nothing, but A stays: it is the jump.
        assert_eq!((f.add.buttons, f.clear), (0, UP));
        let menu = frame(Context::Menu, &k, &off, &held_of(&[K_UP]));
        assert_eq!((menu.add.buttons, menu.clear), (UP, 0));
    }

    #[test]
    fn a_resource_turns_the_phone_on_until_it_stops_and_off_wins() {
        let mut said = Said::new();
        said.entry("phone".into())
            .or_default()
            .extend(PHONE.iter().map(|n| (n.to_string(), true)));
        assert!(controls_off(&said).is_empty());
        let (k, _) = bindings("");
        let f = frame(Context::OnFoot, &k, &controls_off(&said), &held_of(&[K_UP]));
        assert_eq!((f.add.buttons, f.clear), (UP, 0));
        // Another resource turning it off wins.
        said.entry("strict".into())
            .or_default()
            .insert("phone".into(), false);
        assert!(controls_off(&said).contains("phone"));
        // The enabling resource gone: back off.
        said.remove("strict");
        said.remove("phone");
        assert!(controls_off(&said).contains("phone"));
    }

    #[test]
    fn idle_nudges_go_out_and_back_and_input_resets_the_wait() {
        let mut n = IdleNudge::default();
        let still = PadState::default();
        let moving = PadState {
            axes: [0.0, 0.0, 0.8, 0.0, 0.0, 0.0],
            ..Default::default()
        };
        assert_eq!(n.step(&still, 5_000), None);
        assert_eq!(n.step(&moving, 9_000), None);
        assert_eq!(n.step(&still, 18_000), None, "10 s from the last input");
        assert_eq!(n.step(&still, 19_000), Some(NUDGE));
        assert_eq!(n.step(&still, 19_050), Some(-NUDGE));
        assert_eq!(n.step(&still, 20_000), None);
        assert_eq!(n.step(&still, 29_000), Some(NUDGE));
    }

    #[test]
    fn merge_keeps_the_larger_axis_and_ors_buttons() {
        let mut pad = PadState {
            buttons: X,
            axes: [0.0, 0.3, -0.8, 0.0, 0.1, 0.0],
        };
        let f = Frame {
            add: PadState {
                buttons: Y,
                axes: [0.0, 1.0, 0.5, 1.0, 0.0, 0.0],
            },
            ..Frame::default()
        };
        merge(&mut pad, &f);
        assert_eq!(pad.buttons, X | Y);
        assert_eq!(pad.axes, [0.0, 1.0, -0.8, 1.0, 0.1, 0.0]);
    }

    #[test]
    fn keybinds_file_overrides_and_reports_problems() {
        let (k, p) = bindings("horn = E, Num0 # like V\nnope = X\njump = Space, Hyper\n");
        assert_eq!(k["horn"], vec![b'E', 0x60]);
        assert_eq!(k["jump"], vec![K_SPACE]);
        assert_eq!(p.len(), 2);
        assert_eq!(key_code("f5"), Some(0x74));
        assert_eq!(key_code("ctrl"), Some(K_CTRL));
        for k in [
            "Home", "End", "PageUp", "PageDown", "Insert", "Delete", "Alt", "CapsLock", "Mouse1",
            "Mouse4", "Mouse5",
        ] {
            assert_eq!(key_name(key_code(k).unwrap()), k);
        }
    }

    #[test]
    fn the_reference_file_reads_back_as_the_defaults() {
        let text = reference();
        let uncommented: String = text
            .lines()
            .filter(|l| {
                l.strip_prefix("# ")
                    .and_then(|r| r.split_once(" = "))
                    .is_some_and(|(n, _)| ACTIONS.iter().any(|a| a.name == n))
            })
            .map(|l| format!("{}\n", &l[2..]))
            .collect();
        let (k, p) = bindings(&uncommented);
        assert!(p.is_empty(), "{p:?}");
        for a in ACTIONS {
            assert_eq!(k[a.name], a.keys, "{}", a.name);
        }
    }

    #[test]
    fn n_is_push_to_talk_everywhere_and_touches_no_pad_button() {
        let (k, _) = bindings("");
        let none = HashSet::new();
        let n = held_of(b"N");
        for ctx in [Context::OnFoot, Context::Driving, Context::Menu] {
            let f = frame(ctx, &k, &none, &n);
            assert_eq!(f.pressed, vec!["push_to_talk"], "{ctx:?}");
            assert_eq!(f.add, PadState::default());
        }
        let (k, _) = bindings("push_to_talk = CapsLock\n");
        let f = frame(Context::OnFoot, &k, &none, &held_of(&[0x14]));
        assert_eq!(f.pressed, vec!["push_to_talk"]);
        // A script can turn it off like any control.
        let off: HashSet<String> = ["push_to_talk".to_owned()].into();
        let (k, _) = bindings("");
        assert!(frame(Context::OnFoot, &k, &off, &n).pressed.is_empty());
    }

    #[test]
    fn key_scripts_read_keys_and_pad_buttons() {
        let s = parse_key_script("# test\n3 key Space\n4.5s pad ls 600 # horn\n").unwrap();
        assert_eq!(
            s,
            vec![
                ScriptStep {
                    at: 3.0,
                    what: Scripted::Key(K_SPACE),
                    ms: 150
                },
                ScriptStep {
                    at: 4.5,
                    what: Scripted::Pad(LS),
                    ms: 600
                },
            ]
        );
        assert!(parse_key_script("3 key Hyper").is_err());
        assert!(parse_key_script("3 pad Z").is_err());
        assert!(parse_key_script("soon key W").is_err());
    }

    #[test]
    fn a_keybinds_file_of_comments_binds_nothing() {
        assert!(!has_bindings(&reference()));
        assert!(!has_bindings(""));
        assert!(has_bindings("# mine\nhorn = H\n"));
    }

    #[test]
    fn action_names_are_unique() {
        let mut seen = HashSet::new();
        assert!(ACTIONS.iter().all(|a| seen.insert(a.name)));
    }

    #[test]
    fn taps_hold_as_long_as_asked() {
        assert_eq!(tap_token("a"), Some((A, TAP_HOLD)));
        assert_eq!(tap_token("X*400"), Some((X, 400)));
        assert_eq!(tap_token("X*"), None);
        assert_eq!(tap_token("Q*400"), None);
        let mut q = TapQueue::default();
        q.push_held(A, 400);
        q.push(X);
        assert_eq!(q.step(1000), A);
        // Still held at 8 frames a second.
        assert_eq!(q.step(1127), A);
        assert_eq!(q.step(1381), A);
        // Released, then the next one for the default time.
        assert_eq!(q.step(1400), 0);
        assert_eq!(q.step(1490), X);
        assert_eq!(q.step(1559), X);
        assert_eq!(q.step(1560), 0);
        assert_eq!(q.step(1650), 0);
        assert!(q.is_idle());
        // Long holds are capped.
        q.push_held(B, 60_000);
        assert_eq!(q.step(0), B);
        assert_eq!(q.step(TAP_HOLD_MAX), 0);
    }
}
