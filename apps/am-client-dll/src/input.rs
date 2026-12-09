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
//! foot and driving, as on a PC: H sounds the horn only when driving, Ctrl
//! crouches only on foot. The defaults follow the usual PC layout of
//! open-world games; `keybinds.txt` in `AMERICANM_HOME` overrides them
//! (`action = KEY, KEY`; see [`ACTIONS`] for the names). The mouse stays
//! with larp (it turns the camera directly); larp's own keys are switched
//! off by the launcher so that the keys are ours alone.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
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
    /// Taps A while held: this title sprints by tapping.
    Tap(u32),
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

/// Every action, with the default keys.
pub const ACTIONS: &[Action] = &[
    // On foot.
    act("move_forward", FOOT, Out::Axis(LY, 1.0), b"W"),
    act("move_back", FOOT, Out::Axis(LY, -1.0), b"S"),
    act("move_left", FOOT, Out::Axis(LX, -1.0), b"A"),
    act("move_right", FOOT, Out::Axis(LX, 1.0), b"D"),
    act("sprint", FOOT, Out::Tap(A), &[K_SHIFT]),
    act("jump", FOOT, Out::Button(X), &[K_SPACE]),
    act("reload", FOOT, Out::Button(B), b"R"),
    act("cover", FOOT, Out::Button(RB), b"Q"),
    act("crouch", FOOT, Out::Button(LS), &[K_CTRL]),
    act(
        "look_behind",
        FOOT | DRIVE | FLY | PASS,
        Out::Button(RS),
        b"C",
    ),
    // Getting in and out.
    act("enter_vehicle", PLAYING, Out::Button(Y), b"F"),
    // Driving.
    act("accelerate", DRIVE, Out::Axis(RT, 1.0), b"W"),
    act("brake", DRIVE, Out::Axis(LT, 1.0), b"S"),
    act("steer_left", DRIVE, Out::Axis(LX, -1.0), b"A"),
    act("steer_right", DRIVE, Out::Axis(LX, 1.0), b"D"),
    act("handbrake", DRIVE, Out::Button(RB), &[K_SPACE]),
    act("horn", DRIVE, Out::Button(LS), b"H"),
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
    act("interact", FOOT | DRIVE, Out::Button(RIGHT), b"E"),
    act("phone", PLAYING, Out::Button(UP), &[K_UP]),
    act("dpad_down", PLAYING, Out::Button(DOWN), &[K_DOWN]),
    act("dpad_left", PLAYING, Out::Button(LEFT), &[K_LEFT]),
    act("dpad_right", PLAYING, Out::Button(RIGHT), &[K_RIGHT]),
    act("pause", PLAYING, Out::Button(MENU), &[K_ESC, b'P']),
    act("map", PLAYING, Out::Button(VIEW), b"M"),
    // Voice chat: read by the voice thread, not the game.
    act("push_to_talk", PLAYING | MENUS, Out::Held, b"N"),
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
/// key is down; `tap_on` alternates while a tap action is held.
pub fn frame(
    ctx: Context,
    keys: &HashMap<&'static str, Vec<u8>>,
    disabled: &HashSet<String>,
    held: &dyn Fn(u8) -> bool,
    tap_on: bool,
) -> Frame {
    let mut f = Frame::default();
    for a in ACTIONS.iter().filter(|a| a.when & ctx.bit() != 0) {
        if disabled.contains(a.name) {
            // Off for the pad too: a script turning the horn off means no
            // horn from any device.
            if let Out::Button(b) | Out::Tap(b) = a.out {
                f.clear |= b;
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
            Out::Tap(b) if tap_on => f.add.buttons |= b,
            Out::Tap(_) | Out::Held => {}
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
static DISABLED: Mutex<Option<HashMap<String, HashSet<String>>>> = Mutex::new(None);
static DISABLED_ALL: RwLock<Option<HashSet<String>>> = RwLock::new(None);
static PRESSED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static CALLS: AtomicUsize = AtomicUsize::new(0);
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
        GAME_HAS_KEYS.store(
            crate::frontend::in_front() && !PAGE_HAS_KEYS.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Loads `keybinds.txt` (missing: the defaults). Returns the problems.
pub fn load_bindings(text: &str) -> Vec<String> {
    let (k, problems) = bindings(text);
    if let Ok(mut g) = KEYS.write() {
        *g = Some(k);
    }
    problems
}

/// Turns an action off (or back on) for `resource`. False for no such
/// action.
pub fn set_enabled(resource: &str, action: &str, enabled: bool) -> bool {
    if !ACTIONS.iter().any(|a| a.name == action) {
        return false;
    }
    let mut g = DISABLED.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    let set = map.entry(resource.to_owned()).or_default();
    if enabled {
        set.remove(action);
    } else {
        set.insert(action.to_owned());
    }
    publish(map);
    true
}

/// A stopped resource's actions come back on.
pub fn resource_stopped(resource: &str) {
    let mut g = DISABLED.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if map.remove(resource).is_some() {
        publish(map);
    }
}

fn publish(map: &HashMap<String, HashSet<String>>) {
    let all = map.values().flatten().cloned().collect();
    if let Ok(mut g) = DISABLED_ALL.write() {
        *g = Some(all);
    }
}

/// Actions held at the last pad reading.
pub fn pressed() -> Vec<&'static str> {
    PRESSED.lock().map(|p| p.clone()).unwrap_or_default()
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
    let tap_on = (STARTED.get_or_init(Instant::now).elapsed().as_millis() / 90).is_multiple_of(2);
    let none = HashSet::new();
    let disabled = DISABLED_ALL.read().ok();
    let disabled = disabled.as_ref().and_then(|d| d.as_ref()).unwrap_or(&none);
    let keys = KEYS.read().ok();
    let Some(keys) = keys.as_ref().and_then(|k| k.as_ref()) else {
        return ok;
    };
    let no_keys = |_: u8| false;
    let held: &dyn Fn(u8) -> bool = if keys_on { &key_down } else { &no_keys };
    let f = frame(ctx, keys, disabled, held, tap_on);
    // SAFETY: the title's 28-byte state, just filled in.
    let state = unsafe { &mut *state };
    merge(state, &f);
    let now = STARTED.get_or_init(Instant::now).elapsed().as_millis() as u64;
    if let Ok(mut idle) = IDLE.lock()
        && let Some(rx) = idle.step(state, now)
    {
        state.axes[4] = rx;
    }
    if let Ok(mut p) = PRESSED.lock() {
        *p = f.pressed;
    }
    ok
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

#[cfg(test)]
mod tests {
    use super::*;

    fn held_of(keys: &'static [u8]) -> impl Fn(u8) -> bool {
        move |k| keys.contains(&k)
    }

    #[test]
    fn h_is_the_horn_only_when_driving_and_ctrl_crouches_only_on_foot() {
        let (k, _) = bindings("");
        let none = HashSet::new();
        let h = held_of(b"H");
        assert_eq!(frame(Context::Driving, &k, &none, &h, true).add.buttons, LS);
        assert_eq!(frame(Context::OnFoot, &k, &none, &h, true).add.buttons, 0);
        let ctrl = held_of(&[K_CTRL]);
        assert_eq!(
            frame(Context::OnFoot, &k, &none, &ctrl, true).add.buttons,
            LS
        );
        assert_eq!(
            frame(Context::Driving, &k, &none, &ctrl, true).add.buttons,
            0
        );
    }

    #[test]
    fn w_walks_on_foot_and_accelerates_driving() {
        let (k, _) = bindings("");
        let none = HashSet::new();
        let w = held_of(b"W");
        let foot = frame(Context::OnFoot, &k, &none, &w, true);
        assert_eq!(foot.add.axes[LY], 1.0);
        assert_eq!(foot.pressed, vec!["move_forward"]);
        let car = frame(Context::Driving, &k, &none, &w, true);
        assert_eq!((car.add.axes[RT], car.add.axes[LY]), (1.0, 0.0));
        let ad = held_of(b"AD");
        assert_eq!(
            frame(Context::OnFoot, &k, &none, &ad, true).add.axes[LX],
            0.0
        );
    }

    #[test]
    fn a_disabled_action_ignores_its_keys_and_clears_the_pad_button() {
        let (k, _) = bindings("");
        let off: HashSet<String> = ["horn".to_owned()].into();
        let f = frame(Context::Driving, &k, &off, &held_of(b"H"), true);
        assert_eq!((f.add.buttons, f.clear), (0, LS));
        let mut pad = PadState {
            buttons: LS | A,
            axes: [0.0, 0.5, 0.0, -0.2, 0.0, 0.0],
        };
        merge(&mut pad, &f);
        assert_eq!(pad.buttons, A);
        // Not driving, the same button is the crouch and stays.
        let f = frame(Context::OnFoot, &k, &off, &held_of(b""), true);
        assert_eq!(f.clear, 0);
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
    fn sprint_taps() {
        let (k, _) = bindings("");
        let none = HashSet::new();
        let s = held_of(&[K_SHIFT]);
        assert_eq!(frame(Context::OnFoot, &k, &none, &s, true).add.buttons, A);
        assert_eq!(frame(Context::OnFoot, &k, &none, &s, false).add.buttons, 0);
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
            "Home", "End", "PageUp", "PageDown", "Insert", "Delete", "Alt", "CapsLock",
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
            let f = frame(ctx, &k, &none, &n, true);
            assert_eq!(f.pressed, vec!["push_to_talk"], "{ctx:?}");
            assert_eq!(f.add, PadState::default());
        }
        let (k, _) = bindings("push_to_talk = CapsLock\n");
        let f = frame(Context::OnFoot, &k, &none, &held_of(&[0x14]), true);
        assert_eq!(f.pressed, vec!["push_to_talk"]);
        // A script can turn it off like any control.
        let off: HashSet<String> = ["push_to_talk".to_owned()].into();
        let (k, _) = bindings("");
        assert!(
            frame(Context::OnFoot, &k, &off, &n, true)
                .pressed
                .is_empty()
        );
    }

    #[test]
    fn action_names_are_unique() {
        let mut seen = HashSet::new();
        assert!(ACTIONS.iter().all(|a| seen.insert(a.name)));
    }
}
