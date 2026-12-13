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
//! The four hidden entries are the places for resources' entries
//! ([`crate::pause_entries`]): one in use stays shown, its text object
//! (under the entry's row) is made to name a text of ours, and the request
//! for the game's screen that picking it makes is dropped and told to the
//! resource instead.
//!
//! Both are reached through the calls the game makes on them: each slot of
//! the two classes' vtables goes through a small thunk that looks at the
//! object and goes on into the game's function with every argument as it
//! was.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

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
const MAP_DROP: [u64; 2] = [0x2a1b_76ec_8646_b488, 0xfea1_fa60_8646_b488];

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
    if let Some(i) = SELECTED_ICON.iter().position(|&s| s == id) {
        ICONS[i].store(this, Ordering::Relaxed);
    } else if id as u32 == PAUSE_SCREEN {
        note_icon(id);
    }
}

/// The pause menu's other icons seen (to learn those of the entries
/// resources use), each noted once.
static OTHER_ICONS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

fn note_icon(id: u64) {
    for s in &OTHER_ICONS {
        match s.compare_exchange(0, id, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
                if let Ok(mut n) = NOTES.try_lock() {
                    n.push(format!("pause menu icon {id:016x}"));
                }
                return;
            }
            Err(v) if v == id => return,
            Err(_) => {}
        }
    }
}

/// The trimmed pause menu's selected row (Map is 0, Settings the last),
/// as the icons of Map and Settings show it (the selection wraps around,
/// so it cannot be found by pressing up). With one resource's entry
/// between them, neither icon shown means that one. None when the icons
/// are not known (yet), or for which of two or more resources' entries.
pub fn menu_selected() -> Option<usize> {
    let rows = 2 + crate::pause_entries::count();
    let shown: Vec<Option<bool>> = (0..2)
        .map(|i| {
            let p = ICONS[i].load(Ordering::Relaxed);
            // SAFETY: an icon the game called; checked to still be it.
            (heap(p) && unsafe { ((p + PANEL_ID) as *const u64).read() } == SELECTED_ICON[i])
                .then(|| unsafe { ((p + PANEL_SHOWN) as *const u16).read() } != 0)
        })
        .collect();
    selected_row(&shown, rows)
}

/// The selected row of `rows` from what the Map and Settings icons show
/// (None: that icon is not known).
fn selected_row(shown: &[Option<bool>], rows: usize) -> Option<usize> {
    match shown {
        [Some(true), Some(false) | None] => Some(0),
        [Some(false) | None, Some(true)] => Some(rows - 1),
        [Some(false), Some(false)] if rows == 3 => Some(1),
        _ => None,
    }
}

/// The text class (rva of its vtable): what its constructor stores, the
/// one with a 0x260-byte object (build b99f876b, found from the
/// constructor's code). Its text is a string of its own (the game frees it
/// with the object) at [`TEXT_STRING`].
const TEXT_VT: usize = 0x619_d8f0;
const TEXT_STRING: usize = 0x160;
/// A panel's children: their count (u32) and the array of pointers, as the
/// game's own walk over a panel's children reads them.
const CHILD_COUNT: usize = 0x16c;
const CHILDREN: usize = 0x170;

/// Per place of [`crate::pause_entries`]: the text name of its label
/// (see [`set_label`]); empty until a resource sets one.
static LABEL_NAMES: Mutex<[String; 4]> = Mutex::new([const { String::new() }; 4]);
/// Per place: the text object last relabelled (the menu makes new ones
/// each time it opens).
static RELABELLED: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// Per place: the entry panel whose text that was.
static LAST_PANEL: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// The image base, once installed.
static IMAGE: AtomicUsize = AtomicUsize::new(0);

/// Notes for the log (from the UI thread; read by [`take_notes`]).
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// What was noted already (to note each thing once).
static NOTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note_once(key: String, text: String) {
    let Ok(mut seen) = NOTED.try_lock() else {
        return;
    };
    if seen.len() >= 200 || seen.contains(&key) {
        return;
    }
    seen.push(key);
    if let Ok(mut n) = NOTES.try_lock() {
        n.push(text);
    }
}

/// What the pause menu hooks noticed since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// The entry in `place` is labelled `label` from now on: a text of ours,
/// keyed as the game keys its texts, so the entry's text can name it.
pub fn set_label(place: usize, label: &str) {
    let image = IMAGE.load(Ordering::Relaxed);
    if place >= 4 || image == 0 {
        return;
    }
    let name = crate::text::set_game_style(image, &format!("ampm{place}"), label);
    LABEL_NAMES.lock().unwrap_or_else(|e| e.into_inner())[place] = name;
}

/// The first text object under `panel`, walking the menu's panel and row
/// classes (an entry holds a row, the row its text): the object and what
/// was walked (vtable rvas), for the log when there is none.
///
/// # Safety
/// `panel` is a live panel the game is calling, on its UI thread.
unsafe fn text_under(image: usize, panel: usize) -> (Option<usize>, Vec<usize>) {
    let containers = [image + PANEL_VT.0, image + ROW_VT.0];
    let mut seen = Vec::new();
    let mut todo = vec![(panel, 0)];
    while let Some((p, depth)) = todo.pop() {
        if seen.len() >= 64 {
            break;
        }
        // SAFETY: `p` is the panel or a child the game lists; checked to be
        // a heap address.
        let vt = unsafe { (p as *const usize).read() };
        seen.push(vt.wrapping_sub(image));
        if vt == image + TEXT_VT {
            return (Some(p), seen);
        }
        if !containers.contains(&vt) || depth >= 4 {
            continue;
        }
        // SAFETY: a panel or row: both hold their children here.
        let (n, kids) = unsafe {
            (
                ((p + CHILD_COUNT) as *const u32).read().min(32) as usize,
                ((p + CHILDREN) as *const usize).read(),
            )
        };
        if !heap(kids) {
            continue;
        }
        for i in (0..n).rev() {
            // SAFETY: the array holds `n` pointers.
            let c = unsafe { ((kids + i * 8) as *const usize).read() };
            if heap(c) {
                todo.push((c, depth + 1));
            }
        }
    }
    (None, seen)
}

/// Shows the resource's label on the entry `panel` in `place`: its text
/// object names a text by its name (its key is the joaat hash of the
/// name); that name is written over with the name of ours, in place.
fn relabel(place: usize, panel: usize) {
    let image = IMAGE.load(Ordering::Relaxed);
    if image == 0 {
        return;
    }
    if LAST_PANEL[place].load(Ordering::Relaxed) == panel
        && RELABELLED[place].load(Ordering::Relaxed) != 0
    {
        return;
    }
    // SAFETY: on the UI thread, inside the game's call on the panel.
    let (text, walked) = unsafe { text_under(image, panel) };
    let Some(text) = text else {
        note_once(
            format!("notext{place}"),
            format!("pause entry {place}: no text found under it (walked {walked:x?})"),
        );
        return;
    };
    if RELABELLED[place].load(Ordering::Relaxed) == text {
        return;
    }
    let Some(ours) = LABEL_NAMES
        .try_lock()
        .ok()
        .map(|n| n[place].clone())
        .filter(|n| !n.is_empty())
    else {
        return;
    };
    // SAFETY: the text object's own string, read up to its end.
    let s = unsafe { ((text + TEXT_STRING) as *const usize).read() };
    if !heap(s) {
        return;
    }
    // SAFETY: a NUL-terminated string the game made; at most 128 read.
    let was: Vec<u8> = (0..128)
        .map(|i| unsafe { ((s + i) as *const u8).read() })
        .take_while(|&b| b != 0)
        .collect();
    let was_text = String::from_utf8_lossy(&was).into_owned();
    RELABELLED[place].store(text, Ordering::Relaxed);
    LAST_PANEL[place].store(panel, Ordering::Relaxed);
    if was == ours.as_bytes() {
        return;
    }
    if !crate::text::has_key(am_protocol::joaat(&was_text)) {
        note_once(
            format!("nokey{place}:{was_text}"),
            format!("pause entry {place}: its text {was_text:?} names no text; label not set"),
        );
        return;
    }
    if ours.len() > was.len() {
        note_once(
            format!("short{place}:{was_text}"),
            format!("pause entry {place}: its text name {was_text:?} is shorter than {ours:?}"),
        );
        return;
    }
    // SAFETY: the game's string, `was.len()` bytes and its NUL; ours fits.
    unsafe {
        std::ptr::copy_nonoverlapping(ours.as_ptr(), s as *mut u8, ours.len());
        ((s + ours.len()) as *mut u8).write(0);
    }
    note_once(
        format!("label{place}:{was_text}"),
        format!("pause entry {place}: text {was_text:?} now {ours:?}"),
    );
}

/// The pause menu's screen (low half of its panels' ids).
const PAUSE_SCREEN: u32 = 0x770f_1a11;

/// The game's "go to a UI app" (build b99f876b): `(apps, &request, ..)`,
/// the app's hash (joaat of its name) at [`REQUEST_APP`] of the request.
/// Picking a pause menu entry goes through it. A request whose hash is
/// zeroed finds no app and does nothing. Its first bytes (`push rsi; push
/// rdi; push rbp; push rbx; sub rsp, 0x28`) move to our thunk.
const DISPATCH: usize = 0x01b1_5010;
const DISPATCH_BYTES: [u8; 8] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28];
const REQUEST_APP: usize = 8;
/// The apps Map and Settings go to, and the menu's own: never a pick of a
/// resource's entry (the map's and the menu's are their names' joaat
/// hashes; the settings' is not seen on this build yet: the selected row
/// keeps Settings out as well).
const KEPT_APPS: [u32; 3] = [0x8646_b488, 0x7241_7e17, 0x01c4_6ad2];
/// A pick follows the accept press by at most this much (ms).
const PICK_WITHIN_MS: u64 = 500;

/// Which place of [`crate::pause_entries`] a request for `app` picks: the
/// pause menu is up, accept was just pressed, the app is not Map's or
/// Settings', and the row selected (`row`, of `rows`) is a resource's.
fn pick_place(app: u32, menu_up: bool, just_accepted: bool, row: Option<usize>) -> Option<usize> {
    if !menu_up || !just_accepted || app == 0 || KEPT_APPS.contains(&app) {
        return None;
    }
    crate::pause_entries::place_at_row(row?)
}

/// Before each request for a UI app (`req` the request).
extern "win64" fn on_dispatch(req: usize) {
    if !(0x1_0000..0x7fff_0000_0000).contains(&req) || !req.is_multiple_of(4) {
        return;
    }
    if crate::pause_entries::count() == 0 {
        return;
    }
    let menu_up = crate::screens::open().contains(&PAUSE_SCREEN);
    if !menu_up {
        return;
    }
    // SAFETY: the request the game passes, its app hash read as it reads it.
    let app = unsafe { ((req + REQUEST_APP) as *const u32).read() };
    let now = crate::screens::now_ms();
    let just = now.saturating_sub(crate::input::last_accept_ms()) <= PICK_WITHIN_MS;
    let row = menu_selected().or_else(|| Some(crate::pausemouse::hovered()));
    let place = pick_place(app, menu_up, just, row);
    note_once(
        format!("app{app:08x}:{place:?}"),
        format!("pause menu: app {app:08x} asked for (row {row:?}): resource entry {place:?}"),
    );
    if let Some(p) = place {
        // SAFETY: as read above; the game finds no app for 0.
        unsafe { ((req + REQUEST_APP) as *mut u32).write(0) };
        crate::pause_entries::picked(p);
    }
}

/// Has [`on_dispatch`] see every request for a UI app.
///
/// # Safety
/// `image` is this build's title; no UI app request is running.
unsafe fn hook_dispatch(image: usize) -> Result<(), String> {
    let site = image + DISPATCH;
    // SAFETY: the caller's promise.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, DISPATCH_BYTES.len()) };
    if found != DISPATCH_BYTES {
        return Err(format!("app request: unexpected code {found:02x?}"));
    }
    // At entry rsp is 8 off 16; seven pushes make it even, so the call is
    // aligned.
    let mut t: Vec<u8> = vec![
        0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x50, 0x41, 0x52, 0x41, 0x53, // push rcx..r11
        0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
        0x48, 0x89, 0xd1, // mov rcx, rdx
        0x48, 0xb8, // mov rax, on_dispatch
    ];
    t.extend_from_slice(&(on_dispatch as *const () as u64).to_le_bytes());
    t.extend_from_slice(&[
        0xff, 0xd0, // call rax
        0x48, 0x83, 0xc4, 0x20, // add rsp, 0x20
        0x41, 0x5b, 0x41, 0x5a, 0x58, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, // pops
    ]);
    t.extend_from_slice(&DISPATCH_BYTES);
    // SAFETY: checked above; the moved bytes do not depend on where they run.
    unsafe {
        crate::hook::patch_with_thunk(site, DISPATCH_BYTES.len(), &t, site + DISPATCH_BYTES.len())
    }
    .map_err(|e| format!("app request: {e:?}"))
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

/// Before each call on a panel (slot 0 is the destructor).
extern "system" fn on_panel(slot: u32, this: usize) {
    if slot == 0 || !heap(this) {
        return;
    }
    // SAFETY: a live panel the game is calling; all are 0x1c8 bytes or more.
    unsafe {
        let id = ((this + PANEL_ID) as *const u64).read();
        crate::screens::seen(id);
        #[cfg(windows)]
        crate::settings::on_panel(id, this);
        let shown = (this + PANEL_SHOWN) as *mut u16;
        let place = DROP.iter().position(|&d| d == id);
        if let Some(p) = place
            && trimmed()
            && crate::pause_entries::used(p)
        {
            // A resource's entry: shown, with its label.
            relabel(p, this);
        } else if (place.is_some() && trimmed())
            || (MAP_DROP.contains(&id) && map_only())
            || HUD_DROP.contains(&id)
        {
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
    IMAGE.store(image, Ordering::Relaxed);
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

/// From now on resources' entries can be picked: the requests for UI
/// apps are watched. Only with the menu trimmed (see [`install`]).
pub fn install_entries(image: usize) -> Result<(), String> {
    if !trimmed() {
        return Err("the pause menu is the game's".into());
    }
    // SAFETY: this build's code, checked before it is changed; called
    // while the title is mapped, before any menu is up.
    unsafe { hook_dispatch(image) }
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
        let _g = crate::pause_entries::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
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
    fn a_resources_entry_stays_and_the_free_places_go() {
        use am_client_script::pause::EntryOp;
        let _g = crate::pause_entries::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        TRIMMED.store(true, Ordering::Relaxed);
        crate::pause_entries::resource_stopped("pm");
        crate::pause_entries::apply(
            "pm",
            &EntryOp::Set {
                id: "a".into(),
                label: "A".into(),
            },
        );
        let mut panel = vec![0u64; 0x1d0 / 8];
        let at = panel.as_mut_ptr() as usize;
        let shown = |p: &[u64]| p[PANEL_SHOWN / 8] >> 32 & 0xffff;
        // Place 0 holds the entry: the game's own "shown" stays.
        for (id, want) in [(DROP[0], 0x0101), (DROP[1], 0)] {
            panel[PANEL_ID / 8] = id;
            panel[PANEL_SHOWN / 8] = 0x6400_0101_0100_0000;
            on_panel(3, at);
            assert_eq!(shown(&panel), want);
        }
        crate::pause_entries::resource_stopped("pm");
        panel[PANEL_ID / 8] = DROP[0];
        panel[PANEL_SHOWN / 8] = 0x6400_0101_0100_0000;
        on_panel(3, at);
        assert_eq!(shown(&panel), 0);
    }

    #[test]
    fn the_label_text_is_found_under_the_entry() {
        let image = 0x1_4000_0000usize;
        // An entry panel holding a row and an icon; the row holds the text.
        let mut text = vec![0u64; 0x260 / 8];
        let mut row = vec![0u64; 0x1d0 / 8];
        let mut icon = vec![0u64; 0x1d0 / 8];
        let mut panel = vec![0u64; 0x1d0 / 8];
        text[0] = (image + TEXT_VT) as u64;
        icon[0] = (image + ICON_VT.0) as u64;
        row[0] = (image + ROW_VT.0) as u64;
        panel[0] = (image + PANEL_VT.0) as u64;
        let row_kids = vec![text.as_ptr() as u64];
        let kids = vec![icon.as_ptr() as u64, row.as_ptr() as u64];
        let link = |p: &mut Vec<u64>, k: &Vec<u64>| {
            p[CHILD_COUNT / 8] = (k.len() as u64) << 32;
            p[CHILDREN / 8] = k.as_ptr() as u64;
        };
        link(&mut row, &row_kids);
        link(&mut panel, &kids);
        // SAFETY: our own objects, laid out as the game's.
        let (found, walked) = unsafe { text_under(image, panel.as_ptr() as usize) };
        assert_eq!(found, Some(text.as_ptr() as usize));
        assert_eq!(walked, [PANEL_VT.0, ICON_VT.0, ROW_VT.0, TEXT_VT]);
        // No text: none, and what was walked.
        link(&mut row, &Vec::new());
        // SAFETY: as above.
        let (found, walked) = unsafe { text_under(image, panel.as_ptr() as usize) };
        assert_eq!((found, walked.len()), (None, 3));
    }

    #[test]
    fn the_selected_row_comes_from_the_map_and_settings_icons() {
        let (y, n) = (Some(true), Some(false));
        assert_eq!(selected_row(&[y, n], 2), Some(0));
        assert_eq!(selected_row(&[n, y], 2), Some(1));
        assert_eq!(selected_row(&[n, y], 4), Some(3));
        assert_eq!(selected_row(&[n, n], 3), Some(1));
        assert_eq!(selected_row(&[n, n], 4), None);
        assert_eq!(selected_row(&[None, None], 3), None);
        assert_eq!(selected_row(&[y, None], 3), Some(0));
    }

    #[test]
    fn only_a_resources_row_picked_by_accept_is_a_pick() {
        use am_client_script::pause::EntryOp;
        let _g = crate::pause_entries::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::pause_entries::resource_stopped("pk");
        for id in ["a", "b"] {
            crate::pause_entries::apply(
                "pk",
                &EntryOp::Set {
                    id: id.into(),
                    label: id.into(),
                },
            );
        }
        let shop = 0x4ce0_2008;
        assert_eq!(pick_place(shop, true, true, Some(1)), Some(0));
        assert_eq!(pick_place(shop, true, true, Some(2)), Some(1));
        // Map, Settings, their apps, no accept, no menu.
        assert_eq!(pick_place(shop, true, true, Some(0)), None);
        assert_eq!(pick_place(shop, true, true, Some(3)), None);
        assert_eq!(pick_place(KEPT_APPS[0], true, true, Some(1)), None);
        assert_eq!(pick_place(shop, true, false, Some(1)), None);
        assert_eq!(pick_place(shop, false, true, Some(1)), None);
        assert_eq!(pick_place(shop, true, true, None), None);
        crate::pause_entries::resource_stopped("pk");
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
