//! Map icons (blips) that scripts add, made by the title's own blip manager
//! on the main thread (build b99f876b only), so the game draws them on the
//! pause map like its own.
//!
//! A blip is made for a fixed place with a style (the style decides the
//! icon). The game's own icons are hidden by renaming their style records
//! ([`crate::icons`]); a script's blip gets the records its style uses back
//! and is then made once more, because the game looks the records up only
//! when it first draws a blip.
//!
//! A blip's name is given the way the game's own natives give it (found
//! statically on b99f876b, from the blip natives next to "add a blip for a
//! place" at 0x44bc1c0): the native for a player's name (helper 0x44ef1c0)
//! and the one for a script's text (helper 0x44f85e0) both build a name
//! value with [`NAME_VALUE`] (the text, kept as a copy, and its hash), hand
//! it to [`SET_NAME`] with the blip, then free it with [`NAME_DROP`]. The
//! blip keeps the name in an object of its own at +0x130 (or the manager
//! does it a little later, through a message, while the blip is busy).

use std::collections::HashMap;
use std::ffi::CString;
use std::sync::Mutex;

use am_memscan::Memory;

/// The title's blip manager (a pointer to it).
const MANAGER: usize = 0x999_abd0;
/// The title's "make a blip" (manager, style hash, &target) -> blip.
const CREATE: usize = 0xc1_c150;
/// The title's "remove a blip" (manager, handle).
const REMOVE: usize = 0x1f_13d0;
/// The title's allocator (size) -> memory.
const ALLOC: usize = 0x4f9_7130;
/// The vtable of a blip target that is a fixed place.
const COORD_TARGET_VT: usize = 0x66e_0090;
/// Where a blip keeps its handle.
const HANDLE_AT: usize = 0x140;
/// A blip's colours: four RGBA words; icons fill with the first two.
const COLOURS_AT: usize = 0xf0;
/// A blip's size on the map (two floats, 1.0 by default).
const SCALE_AT: usize = 0xe8;
/// Where a blip keeps its style record, once the game has set it up.
const RECORD_AT: usize = 0xe0;
/// The style records' vtable (see [`crate::icons`]).
const RECORD_VT: usize = 0x630_e580;
/// The title's "make a name value" (&value, text, keep the text): a
/// 16-byte value, a copy of the text at +0 (when kept) and its hash at +8.
const NAME_VALUE: usize = 0x375_e010;
/// The title's "name a blip" (blip, &value); it copies the value.
const SET_NAME: usize = 0xc1_b770;
/// The title's "free a name value" (&value).
const NAME_DROP: usize = 0xc1_b950;

/// A plain dot: the style a blip has until a script sets another.
pub const DEFAULT_STYLE: u32 = 0xb10e_6543;

/// A change asked for by a script, done at the next frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Add {
        resource: String,
        id: u32,
        pos: [f32; 3],
    },
    Style {
        id: u32,
        style: u32,
    },
    Remove {
        id: u32,
    },
    /// The icon's colour (red, green, blue).
    Colour {
        id: u32,
        rgb: [u8; 3],
    },
    /// The icon's size (1.0 as the game draws it).
    Scale {
        id: u32,
        scale: f32,
    },
    /// The icon's place (`SetBlipCoords`, or the entity it follows moved).
    Move {
        id: u32,
        pos: [f32; 3],
    },
    /// The icon's name, given to the game's blip.
    Name {
        id: u32,
        name: String,
    },
    /// Shown on the minimap only when near. Kept, not drawn yet.
    ShortRange {
        id: u32,
        on: bool,
    },
    /// 0 (unseen) to 255. Kept, not drawn yet.
    Alpha {
        id: u32,
        alpha: u8,
    },
    /// Every blip of a resource (it stopped).
    RemoveAll {
        resource: String,
    },
}

/// A script's blip as the game has it.
struct Made {
    resource: String,
    pos: [f32; 3],
    style: u32,
    /// The game's blip and handle, if made.
    blip: Option<(usize, u32)>,
    /// Frames until its style records are given back and it is made again.
    settle: Option<u8>,
    colour: Option<[u8; 3]>,
    scale: Option<f32>,
    /// Name, range and alpha as scripts set them. The name is given to the
    /// game (again each time the blip is made); range and alpha are only
    /// kept for now.
    look: Look,
}

/// A blip's name, range and transparency, as scripts set them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub name: Option<String>,
    pub short_range: bool,
    pub alpha: Option<u8>,
}

static QUEUE: Mutex<Vec<Request>> = Mutex::new(Vec::new());
static MADE: Mutex<Option<HashMap<u32, Made>>> = Mutex::new(None);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(text: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(text);
    }
}

/// What happened since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// Asks for a change at the next frame.
pub fn request(r: Request) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(r);
    }
}

/// Does what scripts asked for.
///
/// # Safety
/// The title's main thread, image `image` of build b99f876b.
pub unsafe fn tick(image: usize) {
    let todo = QUEUE
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    let Ok(mut made) = MADE.lock() else { return };
    let made = made.get_or_insert_with(HashMap::new);
    if todo.is_empty()
        && made
            .values()
            .all(|m| m.settle.is_none() && m.colour.is_none() && m.scale.is_none())
    {
        return;
    }
    for r in todo {
        match r {
            Request::Add { resource, id, pos } => {
                if let Some(old) = made.remove(&id) {
                    // SAFETY: the caller's promise.
                    unsafe { drop_blip(image, &old) };
                }
                let mut m = Made {
                    resource,
                    pos,
                    style: DEFAULT_STYLE,
                    blip: None,
                    settle: None,
                    colour: None,
                    scale: None,
                    look: Look::default(),
                };
                // SAFETY: as above.
                unsafe { make(image, &mut m) };
                made.insert(id, m);
            }
            Request::Style { id, style } => {
                if let Some(m) = made.get_mut(&id)
                    && m.style != style
                {
                    // SAFETY: as above.
                    unsafe {
                        drop_blip(image, m);
                        m.style = style;
                        make(image, m);
                    }
                }
            }
            Request::Colour { id, rgb } => {
                if let Some(m) = made.get_mut(&id) {
                    m.colour = Some(rgb);
                }
            }
            Request::Scale { id, scale } => {
                if let Some(m) = made.get_mut(&id) {
                    m.scale = Some(scale);
                }
            }
            Request::Move { id, pos } => {
                if let Some(m) = made.get_mut(&id)
                    && m.pos != pos
                {
                    m.pos = pos;
                    // SAFETY: as above.
                    let moved = m
                        .blip
                        .is_some_and(|(blip, _)| unsafe { place(image, blip, pos) });
                    if !moved && m.blip.is_some() {
                        // SAFETY: as above.
                        unsafe {
                            drop_blip(image, m);
                            make(image, m);
                        }
                    }
                }
            }
            Request::Name { id, name } => {
                if let Some(m) = made.get_mut(&id) {
                    note(format!("blip {id} named {name:?}"));
                    m.look.name = Some(name);
                    if let Some((blip, _)) = m.blip {
                        // SAFETY: as above; a live blip of the game's.
                        unsafe { name_blip(image, blip, m.look.name.as_deref()) };
                    }
                }
            }
            Request::ShortRange { id, on } => {
                if let Some(m) = made.get_mut(&id) {
                    m.look.short_range = on;
                }
            }
            Request::Alpha { id, alpha } => {
                if let Some(m) = made.get_mut(&id) {
                    m.look.alpha = Some(alpha);
                }
            }
            Request::Remove { id } => {
                if let Some(m) = made.remove(&id) {
                    // SAFETY: as above.
                    unsafe { drop_blip(image, &m) };
                }
            }
            Request::RemoveAll { resource } => {
                made.retain(|_, m| {
                    if m.resource != resource {
                        return true;
                    }
                    // SAFETY: as above.
                    unsafe { drop_blip(image, m) };
                    false
                });
            }
        }
    }
    for m in made.values_mut() {
        match m.settle {
            // The game's icons are hidden once, a few seconds after load: a
            // blip made before that waits, so the records it needs are
            // given back after they were hidden.
            Some(0) if !crate::icons::settled() => {}
            Some(0) => {
                // SAFETY: as above; a blip made frames ago.
                unsafe {
                    let shown = give_back_records(image, m);
                    drop_blip(image, m);
                    make(image, m);
                    if shown > 0 {
                        note(format!("style {:08x}: {shown} icon records back", m.style));
                    }
                }
                m.settle = None;
            }
            Some(n) => m.settle = Some(n - 1),
            None => {
                // The game sets these from the style when it takes a blip
                // in, and again now and then: kept every frame.
                if let Some((blip, _)) = m.blip {
                    // SAFETY: as above; a settled blip of the game's.
                    unsafe { dress(blip, m.colour, m.scale) };
                }
            }
        }
    }
}

/// How far into a blip its target pointer is looked for.
const TARGET_SEARCH: usize = 0xe0;

/// Moves a blip made for a place: the place lives in the target the game
/// took from [`create`] (+0x10), which the blip points to. False when no
/// such target is found in it.
///
/// # Safety
/// As [`tick`]; `blip` is a live blip of the game's.
unsafe fn place(image: usize, blip: usize, pos: [f32; 3]) -> bool {
    for at in (0..TARGET_SEARCH).step_by(8) {
        // SAFETY: the caller's promise; inside the blip.
        let p = unsafe { ((blip + at) as *const usize).read_unaligned() };
        if p < 0x10000 || p % 8 != 0 {
            continue;
        }
        let mut vt = [0u8; 8];
        if !am_memscan::SelfProcess.read(p, &mut vt)
            || usize::from_le_bytes(vt) != image + COORD_TARGET_VT
        {
            continue;
        }
        // SAFETY: a target of ours (its vtable checked), 0x20 bytes.
        unsafe { ((p + 0x10) as *mut [f32; 3]).write_unaligned(pos) };
        return true;
    }
    false
}

/// Writes a script's colour and size into a blip.
///
/// # Safety
/// `blip` is a live blip of the game's.
unsafe fn dress(blip: usize, colour: Option<[u8; 3]>, scale: Option<f32>) {
    // SAFETY: the caller's promise; fields inside the blip.
    unsafe {
        if let Some([r, g, b]) = colour {
            let word = u32::from_le_bytes([r, g, b, 0xff]);
            for i in 0..2 {
                ((blip + COLOURS_AT + 4 * i) as *mut u32).write_unaligned(word);
            }
        }
        if let Some(s) = scale {
            ((blip + SCALE_AT) as *mut [f32; 2]).write_unaligned([s, s]);
        }
    }
}

/// Makes `m`'s blip and plans its settling.
///
/// # Safety
/// As [`tick`].
unsafe fn make(image: usize, m: &mut Made) {
    // SAFETY: the caller's promise.
    m.blip = unsafe { create(image, m.pos, m.style) };
    m.settle = m.blip.map(|_| 2);
    match m.blip {
        // A blip made again (new style, settling) gets its name again.
        // SAFETY: the caller's promise; the blip was just made.
        Some((blip, _)) if m.look.name.is_some() => unsafe {
            name_blip(image, blip, m.look.name.as_deref())
        },
        Some(_) => {}
        None => note(format!("the game made no blip (style {:08x})", m.style)),
    }
}

/// The text the game is given for a name: NUL and other control
/// characters left out (the game copies up to the first NUL). None for no
/// name at all.
fn game_text(name: &str) -> Option<CString> {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    if clean.is_empty() {
        return None;
    }
    CString::new(clean).ok()
}

/// Gives a blip its name (or takes it away, for `None` or an empty one), as
/// the game's own natives do.
///
/// # Safety
/// As [`tick`]; `blip` is a live blip of the game's.
unsafe fn name_blip(image: usize, blip: usize, name: Option<&str>) {
    let text = name.and_then(game_text);
    let ptr = text.as_ref().map_or(std::ptr::null(), |t| t.as_ptr());
    // The value as the game lays it out: the text's copy, then its hash.
    let mut value = [0u64; 2];
    // SAFETY: the caller's promise: this build's functions, with the
    // arguments its natives give them. The game copies the text into the
    // value and the value into the blip, so neither has to outlive this.
    unsafe {
        let make: extern "C" fn(*mut [u64; 2], *const std::ffi::c_char, bool) -> *mut [u64; 2] =
            std::mem::transmute(image + NAME_VALUE);
        let set: extern "C" fn(usize, *const [u64; 2]) = std::mem::transmute(image + SET_NAME);
        let drop: extern "C" fn(*mut [u64; 2]) = std::mem::transmute(image + NAME_DROP);
        make(&mut value, ptr, true);
        set(blip, &value);
        drop(&mut value);
    }
}

/// # Safety
/// As [`tick`].
unsafe fn drop_blip(image: usize, m: &Made) {
    if let Some((_, handle)) = m.blip {
        // SAFETY: the caller's promise; a handle made here.
        unsafe { remove(image, handle) };
    }
}

/// Gives back every icon record the blip's style record names, so the game
/// can draw it; returns how many records came back.
///
/// # Safety
/// As [`tick`]; `m.blip` made at least a frame ago.
unsafe fn give_back_records(image: usize, m: &Made) -> usize {
    let Some((blip, _)) = m.blip else { return 0 };
    // SAFETY: the caller's promise: a live blip of the game's.
    let record = unsafe { ((blip + RECORD_AT) as *const usize).read_unaligned() };
    if record == 0 {
        return 0;
    }
    // SAFETY: a pointer the game set; checked to be a style record before
    // reading more than its first qword.
    let vt = unsafe { (record as *const usize).read_unaligned() };
    if vt != image + RECORD_VT {
        return 0;
    }
    let mut n = crate::icons::unhide(crate::icons::own_key(record));
    for at in (8..0x70).step_by(4) {
        // SAFETY: inside the 0x70-byte record.
        let word = unsafe { ((record + at) as *const u32).read_unaligned() };
        n += crate::icons::unhide(word);
    }
    n
}

/// # Safety
/// As [`tick`].
unsafe fn create(image: usize, pos: [f32; 3], style: u32) -> Option<(usize, u32)> {
    // SAFETY: the caller's promise: this build's globals and functions.
    unsafe {
        let manager = ((image + MANAGER) as *const usize).read_volatile();
        if manager == 0 {
            return None;
        }
        let alloc: extern "C" fn(usize) -> *mut u8 = std::mem::transmute(image + ALLOC);
        let target = alloc(0x20);
        if target.is_null() {
            return None;
        }
        // The target as the game builds one for a place: vtable, 0, the
        // place at +0x10.
        std::ptr::write_bytes(target, 0, 0x20);
        (target as *mut usize).write_unaligned(image + COORD_TARGET_VT);
        (target.add(0x10) as *mut [f32; 4]).write_unaligned([pos[0], pos[1], pos[2], 0.0]);
        let mut slot = target;
        let make: extern "C" fn(usize, u32, *mut *mut u8) -> *mut u8 =
            std::mem::transmute(image + CREATE);
        let blip = make(manager, style, &mut slot);
        if !slot.is_null() {
            // Not taken: its own destructor (vtable slot 4) frees it.
            let vt = (slot as *const usize).read_unaligned();
            let free: extern "C" fn(*mut u8, u32) =
                std::mem::transmute((vt as *const usize).add(4).read_unaligned());
            free(slot, 1);
        }
        if blip.is_null() {
            return None;
        }
        let handle = (blip.add(HANDLE_AT) as *const u32).read_unaligned();
        (handle != 0).then_some((blip as usize, handle))
    }
}

/// # Safety
/// As [`tick`]; `handle` from [`create`].
unsafe fn remove(image: usize, handle: u32) {
    // SAFETY: the caller's promise.
    unsafe {
        let manager = ((image + MANAGER) as *const usize).read_volatile();
        if manager != 0 {
            let f: extern "C" fn(usize, i32) = std::mem::transmute(image + REMOVE);
            f(manager, handle as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    #[test]
    fn names_lose_control_characters() {
        assert_eq!(game_text("Gas station").unwrap().as_bytes(), b"Gas station");
        assert_eq!(game_text("a\0b\nc\x07").unwrap().as_bytes(), b"abc");
        assert_eq!(game_text("Café ★").unwrap().as_bytes(), "Café ★".as_bytes());
        assert!(game_text("").is_none());
        assert!(game_text("\0\r\n").is_none());
    }

    /// What the stand-ins below were called with.
    static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn log(s: String) {
        CALLS.lock().unwrap().push(s);
    }

    extern "C" fn fake_value(
        v: *mut [u64; 2],
        text: *const std::ffi::c_char,
        keep: bool,
    ) -> *mut [u64; 2] {
        // SAFETY: the value and text name_blip hands over.
        let t = (!text.is_null()).then(|| {
            unsafe { std::ffi::CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        });
        log(format!("value {t:?} keep={keep}"));
        // SAFETY: as above.
        unsafe { *v = [0x1111, 0x2222] };
        v
    }

    extern "C" fn fake_set(blip: usize, v: *const [u64; 2]) {
        // SAFETY: as above.
        log(format!("set {blip:#x} {:x?}", unsafe { *v }));
    }

    extern "C" fn fake_drop(v: *mut [u64; 2]) {
        // SAFETY: as above.
        log(format!("drop {:x?}", unsafe { *v }));
    }

    /// The game's three name functions at their offsets in a stand-in
    /// image: a reserved range with a page committed at each, holding a
    /// jump to a stand-in.
    #[test]
    fn a_name_goes_through_the_games_functions_in_order() {
        let size = NAME_VALUE + 0x1000;
        // SAFETY: our own reservation, committed only where written,
        // freed at the end.
        unsafe {
            let image = VirtualAlloc(None, size, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(image, 0);
            for (at, f) in [
                (NAME_VALUE, fake_value as *const () as usize),
                (SET_NAME, fake_set as *const () as usize),
                (NAME_DROP, fake_drop as *const () as usize),
            ] {
                let p = VirtualAlloc(
                    Some((image + at) as *const _),
                    16,
                    MEM_COMMIT,
                    PAGE_EXECUTE_READWRITE,
                ) as usize;
                assert_ne!(p, 0);
                // mov rax, f; jmp rax
                let mut code = vec![0x48, 0xb8];
                code.extend_from_slice(&(f as u64).to_le_bytes());
                code.extend_from_slice(&[0xff, 0xe0]);
                std::ptr::copy_nonoverlapping(code.as_ptr(), (image + at) as *mut u8, code.len());
            }
            name_blip(image, 0xb11b, Some("Gas\nstation"));
            name_blip(image, 0xb11b, None);
            let _ = VirtualFree(image as *mut _, 0, MEM_RELEASE);
        }
        let calls = std::mem::take(&mut *CALLS.lock().unwrap());
        assert_eq!(
            calls,
            [
                "value Some(\"Gasstation\") keep=true",
                "set 0xb11b [1111, 2222]",
                "drop [1111, 2222]",
                // No name: the game is given no text, so the blip's goes.
                "value None keep=true",
                "set 0xb11b [1111, 2222]",
                "drop [1111, 2222]",
            ]
        );
    }
}
