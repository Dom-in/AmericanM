//! The game's pause menu, trimmed: only the map and the settings entries
//! stay, and the photo studio button at the bottom goes. And the map
//! screen without its place categories and its story tabs (build b99f876b
//! only).
//!
//! The menu's screen is built anew from its data each time it opens. An
//! entry is a panel with an id of its own in that data, the same in every
//! run, and the game's own "shown" bytes; with those cleared before the
//! list is laid out, the game leaves the entry out: no gap, not
//! selectable. The map's category bar and its tabs are such panels too, and
//! so is the death screen's word (off unless a script turns it on). The photo studio button is a record of the menu's input
//! prompts (action, label, input); emptied before the menu takes it over,
//! neither the prompt nor its button is there.
//!
//! Both are reached through the calls the game makes on them: each slot of
//! the two classes' vtables goes through a small thunk that looks at the
//! object and goes on into the game's function with every argument as it
//! was.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS, VirtualAlloc,
    VirtualProtect,
};

/// The two panel classes looked at (the pause menu's entries and the map's
/// category bar; the map's tabs): vtable (rva) and its slots.
const PANEL_VT: (usize, usize) = (0x631_0470, 107);
const ROW_VT: (usize, usize) = (0x631_00a0, 107);
/// Where a panel's data id is, and its "shown" bytes (what it asks for and
/// what it is).
const PANEL_ID: usize = 0x80;
const PANEL_SHOWN: usize = 0x154;
/// The entries taken out: game, store, help, photo studio.
const DROP: [u64; 4] = [
    0x2455_b2a6_770f_1a11,
    0x5575_29ee_770f_1a11,
    0x8f20_3e8d_770f_1a11,
    0xd59d_f070_770f_1a11,
];

/// Taken off the map screen: the bar of place categories with their lists,
/// and the tabs (the journal and the progress are the story's).
/// The bar is shown again with the personal category only, see
/// [`crate::mapbar`].
pub const BAR: u64 = 0x2a1b_76ec_8646_b488;
const TABS: u64 = 0xfea1_fa60_8646_b488;
const MAP_DROP: [u64; 2] = [BAR, TABS];
/// The map screen's hash (the low half of its panels' ids).
const MAP: u32 = 0x8646_b488;

/// A key hint the HUD shows for a few seconds after the player is put in
/// the world (a key cap, `1` with the keyboard prompts, an arrow before):
/// a story hint with nothing behind it here (#132).
const HUD_DROP: [u64; 1] = [0x9c91_f55c_99de_b9c4];

/// The game's death screen (its big word over the picture): the screen's
/// frame and the band the word sits in. Off unless a script wants it.
const DEATH_DROP: [u64; 2] = [0xee6e_a1a4_f54e_1c4a, 0x6875_344a_f54e_1c4a];

/// The resources that turned the death screen on.
static DEATH_WANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static DEATH_SHOWN: AtomicBool = AtomicBool::new(false);
/// The death screen's panels hidden, with what their "shown" bytes were.
static DEATH_HIDDEN: Mutex<Vec<(usize, u16)>> = Mutex::new(Vec::new());

/// `resource` wants the game's death screen (`on`) or no longer (also when
/// it stops). It shows while any resource wants it.
pub fn want_death_screen(resource: &str, on: bool) {
    let mut w = DEATH_WANTED.lock().unwrap_or_else(|e| e.into_inner());
    w.retain(|r| r != resource);
    if on {
        w.push(resource.to_owned());
    }
    DEATH_SHOWN.store(!w.is_empty(), Ordering::Relaxed);
}

/// Whether a resource wants the game's death look now.
pub fn death_screen_wanted() -> bool {
    DEATH_SHOWN.load(Ordering::Relaxed)
}

/// The icon class: each pause menu entry has two icons, one shown while
/// the entry is selected.
const ICON_VT: (usize, usize) = (0x619_dba0, 107);
/// The selected icons of the kept entries (map, settings), in menu order.
const SELECTED_ICON: [u64; 2] = [0xe60b_1b93_770f_1a11, 0xc9f2_196a_770f_1a11];
/// Where those icons last were.
static ICONS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Before each call on an icon: keeps where the selected icons are.
extern "system" fn on_icon(slot: u32, this: usize) {
    if slot == 0 || !heap(this) {
        return;
    }
    // SAFETY: a live panel the game is calling.
    let id = unsafe { ((this + PANEL_ID) as *const u64).read() };
    if crate::mapbar::tracing() {
        // SAFETY: icons are panels too (0x1c8 bytes or more).
        unsafe { crate::mapbar::trace(id, this, false, heap) };
    }
    if let Some(i) = SELECTED_ICON.iter().position(|&s| s == id) {
        ICONS[i].store(this, Ordering::Relaxed);
    }
}

/// The trimmed pause menu's selected entry, as its icons show it (the
/// selection wraps around, so it cannot be found by pressing up). None
/// when the icons are not known (yet).
pub fn menu_selected() -> Option<usize> {
    let shown: Vec<bool> = (0..2)
        .map(|i| {
            let p = ICONS[i].load(Ordering::Relaxed);
            // SAFETY: an icon the game called; checked to still be it.
            heap(p)
                && unsafe { ((p + PANEL_ID) as *const u64).read() } == SELECTED_ICON[i]
                && unsafe { ((p + PANEL_SHOWN) as *const u16).read() } != 0
        })
        .collect();
    match shown[..] {
        [true, false] => Some(0),
        [false, true] => Some(1),
        _ => None,
    }
}

/// The input prompt class: vtable (rva) and its slots.
const PROMPT_VT: (usize, usize) = (0x61b_ea00, 28);
/// A prompt's action, label, "has a label" and input.
const PROMPT_ACTION: usize = 0x78;
const PROMPT_LABEL: usize = 0x88;
const PROMPT_LABELLED: usize = 0x8c;
const PROMPT_INPUT: usize = 0x98;
/// The photo studio's action and label.
const PHOTO_STUDIO: (u32, u32) = (0x7b52_6a93, 0x343a_a933);

static INSTALLED: AtomicBool = AtomicBool::new(false);
static TRIMMED: AtomicBool = AtomicBool::new(false);
static MAP_ONLY: AtomicBool = AtomicBool::new(false);

/// The menu shows the kept entries only.
pub fn trimmed() -> bool {
    TRIMMED.load(Ordering::Relaxed)
}

/// The map screen is just the map: no categories, no tabs. What opened them
/// is for nothing then (see [`crate::input`]).
pub fn map_only() -> bool {
    MAP_ONLY.load(Ordering::Relaxed)
}

/// Could be an object of the game's heap (which sits above 4 GiB).
fn heap(p: usize) -> bool {
    (0x1_0000_0000..0x7fff_0000_0000).contains(&p) && p.is_multiple_of(8)
}

/// Whether a panel of the trimmed map screen is hidden: the tabs always;
/// the category bar and its rows as [`crate::mapbar`] says, or the whole
/// bar when that is off.
fn map_hidden(id: u64, this: usize) -> bool {
    if !crate::mapbar::on() {
        return MAP_DROP.contains(&id);
    }
    if id as u32 != MAP {
        // Most of the bar's rows: their ids are new in every run.
        // SAFETY: a live panel the game is calling; all are 0x1c8 bytes or more.
        return unsafe { crate::mapbar::other_row(id, this, crate::screens::now_ms()) };
    }
    if id == TABS {
        return MAP_DROP.contains(&id);
    }
    // SAFETY: a live panel the game is calling; all are 0x1c8 bytes or more.
    unsafe { crate::mapbar::hide(id, this, crate::screens::now_ms(), heap) }
}

/// Before each call on a panel (slot 0 is the destructor).
extern "system" fn on_panel(slot: u32, this: usize) {
    if slot == 0 || !heap(this) {
        return;
    }
    // SAFETY: a live panel the game is calling; all are 0x1c8 bytes or more.
    unsafe {
        let id = ((this + PANEL_ID) as *const u64).read();
        crate::screens::seen(id);
        crate::mapcat::panel(id, this);
        #[cfg(windows)]
        crate::settings::on_panel(id, this);
        let shown = (this + PANEL_SHOWN) as *mut u16;
        let map_hide = map_only() && map_hidden(id, this);
        if crate::mapbar::tracing() {
            crate::mapbar::trace(id, this, map_hide, heap);
        }
        if (DROP.contains(&id) && trimmed()) || map_hide || HUD_DROP.contains(&id) {
            shown.write(0);
        } else if DEATH_DROP.contains(&id) {
            // The death screen is built while the game loads, before any
            // script runs: what was hidden is put back when one wants it.
            let mut hidden = DEATH_HIDDEN.lock().unwrap_or_else(|e| e.into_inner());
            if DEATH_SHOWN.load(Ordering::Relaxed) {
                if let Some(i) = hidden.iter().position(|&(p, _)| p == this) {
                    shown.write(hidden.swap_remove(i).1);
                }
            } else if shown.read() != 0 {
                hidden.retain(|&(p, _)| p != this);
                hidden.push((this, shown.read()));
                shown.write(0);
            }
        }
    }
}

/// Before each call on an input prompt.
extern "system" fn on_prompt(slot: u32, this: usize) {
    if slot == 0 || !heap(this) || !trimmed() {
        return;
    }
    // SAFETY: a live prompt the game is calling; all are 0xa0 bytes or more.
    unsafe {
        let at = |o: usize| (this + o) as *mut u32;
        if (at(PROMPT_ACTION).read(), at(PROMPT_LABEL).read()) == PHOTO_STUDIO {
            for o in [PROMPT_ACTION, PROMPT_LABEL, PROMPT_LABELLED, PROMPT_INPUT] {
                at(o).write(0);
            }
        }
    }
}

/// From now on trims the game's pause menu (`menu`) and the map screen
/// (`map`). Returns the calls watched.
pub fn install(image: usize, menu: bool, map: bool) -> Result<usize, String> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err("already installed".into());
    }
    TRIMMED.store(menu, Ordering::Relaxed);
    MAP_ONLY.store(map, Ordering::Relaxed);
    // SAFETY: this build's panel and prompt vtables.
    unsafe {
        Ok(
            hook_vtable(image, PANEL_VT, on_panel as *const () as usize)?
                + hook_vtable(image, ROW_VT, on_panel as *const () as usize)?
                + hook_vtable(image, PROMPT_VT, on_prompt as *const () as usize)?
                + if menu {
                    hook_vtable(image, ICON_VT, on_icon as *const () as usize)?
                } else {
                    0
                },
        )
    }
}

const THUNK: usize = 112;

/// A thunk that keeps every argument register (and rax, r10, r11, xmm0-3),
/// calls `callback(slot, rcx)` and jumps on to `orig`.
fn thunk(slot: u32, callback: usize, at: usize, orig: usize) -> Vec<u8> {
    let mut c: Vec<u8> = vec![
        0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x50, 0x41, 0x52, 0x41, 0x53, // pushes
        0x48, 0x83, 0xec, 0x60, // sub rsp, 0x60
        0xf3, 0x0f, 0x7f, 0x44, 0x24, 0x20, // movdqu [rsp+0x20], xmm0
        0xf3, 0x0f, 0x7f, 0x4c, 0x24, 0x30, // xmm1
        0xf3, 0x0f, 0x7f, 0x54, 0x24, 0x40, // xmm2
        0xf3, 0x0f, 0x7f, 0x5c, 0x24, 0x50, // xmm3
        0x48, 0x89, 0xca, // mov rdx, rcx
        0xb9, // mov ecx, slot
    ];
    c.extend_from_slice(&slot.to_le_bytes());
    c.extend_from_slice(&[0x48, 0xb8]); // mov rax, callback
    c.extend_from_slice(&(callback as u64).to_le_bytes());
    c.extend_from_slice(&[0xff, 0xd0]); // call rax
    c.extend_from_slice(&[
        0xf3, 0x0f, 0x6f, 0x44, 0x24, 0x20, // movdqu xmm0, [rsp+0x20]
        0xf3, 0x0f, 0x6f, 0x4c, 0x24, 0x30, 0xf3, 0x0f, 0x6f, 0x54, 0x24, 0x40, 0xf3, 0x0f, 0x6f,
        0x5c, 0x24, 0x50, 0x48, 0x83, 0xc4, 0x60, // add rsp, 0x60
        0x41, 0x5b, 0x41, 0x5a, 0x58, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, // pops
        0xff, 0x25, // jmp [rip+d]
    ]);
    let d = (at + THUNK - 8) as i64 - (at + c.len() + 4) as i64;
    c.extend_from_slice(&(d as i32).to_le_bytes());
    c.resize(THUNK - 8, 0xcc);
    c.extend_from_slice(&(orig as u64).to_le_bytes());
    c
}

/// Has `callback(slot, object)` called before every slot of a vtable (its
/// rva and slots; it ends early at an entry that is not the image's code).
///
/// # Safety
/// `vt` must be a vtable of one of this build's panel classes.
unsafe fn hook_vtable(
    image: usize,
    (rva, slots): (usize, usize),
    callback: usize,
) -> Result<usize, String> {
    let vt = image + rva;
    // SAFETY: a fresh block of our own.
    let page = unsafe {
        VirtualAlloc(
            None,
            slots * THUNK,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_EXECUTE_READWRITE,
        )
    } as usize;
    if page == 0 {
        return Err("no memory".into());
    }
    let code = image + 0x1000..image + 0x600_0000;
    // SAFETY: reading the title's vtable.
    let n = (0..slots)
        .take_while(|&i| code.contains(&unsafe { ((vt + i * 8) as *const usize).read() }))
        .count();
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: the title's vtable, unprotected around our writes; the
    // thunks are ours.
    unsafe {
        VirtualProtect(vt as *const _, n * 8, PAGE_EXECUTE_READWRITE, &mut old)
            .map_err(|e| format!("protect: {e}"))?;
        for i in 0..n {
            let at = page + i * THUNK;
            let entry = (vt + i * 8) as *mut usize;
            let b = thunk(i as u32, callback, at, entry.read());
            std::ptr::copy_nonoverlapping(b.as_ptr(), at as *mut u8, b.len());
            entry.write(at);
        }
        let mut tmp = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect(vt as *const _, n * 8, old, &mut tmp);
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn only_the_story_entries_are_hidden() {
        TRIMMED.store(true, Ordering::Relaxed);
        let mut panel = vec![0u64; 0x1d0 / 8];
        let at = panel.as_mut_ptr() as usize;
        let shown = |p: &[u64]| p[PANEL_SHOWN / 8] >> 32 & 0xffff_ffff;
        for (id, want) in [(DROP[1], 0x6400_0000), (0x7ea7_5d29_770f_1a11, 0x6400_0101)] {
            panel[PANEL_ID / 8] = id;
            panel[PANEL_SHOWN / 8] = 0x6400_0101_0100_0000;
            on_panel(3, at);
            assert_eq!(shown(&panel), want);
        }
    }

    #[test]
    fn the_death_screen_shows_while_a_resource_wants_it() {
        let mut panel = vec![0u64; 0x1d0 / 8];
        let at = panel.as_mut_ptr() as usize;
        let shown = |panel: &mut Vec<u64>| {
            panel[PANEL_ID / 8] = DEATH_DROP[0];
            panel[PANEL_SHOWN / 8] = 0x6400_0101_0100_0000;
            on_panel(3, at);
            panel[PANEL_SHOWN / 8] >> 32 & 0xffff != 0
        };
        assert!(!shown(&mut panel));
        // Built hidden, then a script wants it: the same panel comes back.
        want_death_screen("a", true);
        on_panel(3, at);
        assert_eq!(panel[PANEL_SHOWN / 8] >> 32 & 0xffff, 0x0101);
        want_death_screen("a", false);
        assert!(!shown(&mut panel));
        want_death_screen("a", true);
        want_death_screen("b", true);
        want_death_screen("a", false);
        assert!(shown(&mut panel));
        want_death_screen("b", false);
        assert!(!shown(&mut panel));
    }

    #[test]
    fn only_the_photo_studio_prompt_is_emptied() {
        TRIMMED.store(true, Ordering::Relaxed);
        let mut prompt = vec![0u32; 0xb0 / 4];
        let at = prompt.as_mut_ptr() as usize;
        for (label, want) in [(PHOTO_STUDIO.1, 0), (0xd7ed_7f0c, 0xd7ed_7f0c)] {
            prompt[PROMPT_ACTION / 4] = PHOTO_STUDIO.0;
            prompt[PROMPT_LABEL / 4] = label;
            on_prompt(3, at);
            assert_eq!(prompt[PROMPT_LABEL / 4], want);
        }
    }

    static SEEN: AtomicUsize = AtomicUsize::new(0);
    extern "system" fn spy(slot: u32, this: usize) {
        SEEN.store(this + slot as usize, Ordering::Relaxed);
    }

    #[test]
    fn the_thunk_keeps_the_arguments() {
        extern "C" fn f(a: usize, b: usize, c: usize, x: f64) -> f64 {
            (a + 2 * b + 3 * c) as f64 + x
        }
        // SAFETY: our own page, then calling the code we put there.
        unsafe {
            let p =
                VirtualAlloc(None, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
            let b = thunk(3, spy as *const () as usize, p, f as *const () as usize);
            std::ptr::copy_nonoverlapping(b.as_ptr(), p as *mut u8, b.len());
            let g: extern "C" fn(usize, usize, usize, f64) -> f64 = std::mem::transmute(p);
            assert_eq!(g(1000, 2, 3, 0.5), 1000.0 + 4.0 + 9.0 + 0.5);
            assert_eq!(SEEN.load(Ordering::Relaxed), 1003);
        }
    }
}
