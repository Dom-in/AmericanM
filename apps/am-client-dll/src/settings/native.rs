//! The settings screen's own objects, made by us (build b99f876b only).
//!
//! What a settings page shows is a *page model*: the settings screen holds
//! it at [`MODEL`], and each time a tab is shown the title fills it again
//! (clears it, walks the tab's settings definitions, adds a row per
//! setting). The model is a list of sections (title key, rows); a row is a
//! 0x90-byte object the screen draws by its style: a slider, a list of
//! named options, an on/off switch or a button. AmericanM adds rows of its
//! own, built here the way the title builds its own:
//!
//! | offset | row field |
//! |---|---|
//! | 0x00, 0x08, 0x10 | vtables (the row's, then two interfaces) |
//! | 0x1c, 0x20 | label and description text keys |
//! | 0x34 | style ([`Style`]) |
//! | 0x38 | flags (0x100: shown, enabled) |
//! | 0x40 | the setting's definition (its type and limits) |
//! | 0x50 | where the value is (a `u32`) |
//! | 0x58 | the option list's id (lists and switches) |
//! | 0x60 | the value interface's vtable, then value, min, max, step |
//!
//! A row reads its limits from its definition: a type record whose first
//! field answers "min", "max", "step" by attribute id. Ours is a copy of
//! one of the title's integer settings' records with that answer ours.
//! The row's value lives in AmericanM's memory; the screen writes the
//! player's choice there itself.
//!
//! When a page is filled again the old rows are let go through each row's
//! first vtable entry (delete). Our rows get copies of the title's vtables
//! whose first entry does nothing: they are ours and stay ours.
//!
//! A list's options are named through a registry the screen asks with the
//! row's list id: a sorted array (id, options) at [`LISTS`]; an options
//! object maps an option's index to its text key in a small hash map (16
//! tag bytes, the tag `fmix32(index) & 0x7f`, `0x80` free; then 16 slots of
//! index and key). The array is full when the title is loaded, so ours is a
//! copy with room, with ids above all of the title's (so it stays sorted).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

/// The settings screen (the title's single instance).
pub const SCREEN: usize = 0x078a_ef40;
/// The page model, inside the screen.
pub const MODEL: usize = 0x1008;
/// Model: the tab shown (its id), the sections' count and array.
const MODEL_TAB: usize = 0x22c;
const MODEL_SECTIONS: usize = 0x21c;
const MODEL_SECTION_ARRAY: usize = 0x220;

/// `section(model, &key) -> *mut Section`: the model's section with that
/// title key, added if new.
const SECTION: usize = 0x0239_e120;
/// `count(model, &more) -> items`: the fill's item count.
const COUNT: usize = 0x0239_e0a0;
/// `grow(array, capacity)`: the title's array growth.
const GROW: usize = 0x022b_e480;
/// A row's vtables (row, two interfaces, value interface).
const ROW_VT: usize = 0x061c_ad60;
const ROW_VT_08: usize = 0x061c_5df0;
const ROW_VT_10: usize = 0x061c_5e20;
const VALUE_VT: usize = 0x061c_adb0;
/// The row's "read your definition and value" entry (vtable slot 7).
const ROW_INIT: usize = 0x023a_4410;
/// A row's "show" entry: tells the screen a value that differs from the
/// one it showed.
const ROW_PAINT: usize = 0x023a_4590;
/// A definition reference's vtable.
const DEF_VT: usize = 0x0659_e6c0;
/// One of the title's integer settings' type records (0x30 bytes, not
/// aligned): copied for ours.
const INT_RECORD: usize = 0x06c3_3959;
/// The attribute ids for a setting's min, max and step.
const ATTR_MIN: usize = 0x098d_4ac0;
const ATTR_MAX: usize = 0x098d_4ac4;
const ATTR_STEP: usize = 0x098d_4ad0;
/// The option lists' registry: array, then u16 count and capacity.
const LISTS: usize = 0x0745_84d0;
/// An options object's vtable.
const OPTIONS_VT: usize = 0x061a_e530;

/// How a row is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    Slider,
    List,
    Switch,
    Button,
}

impl Style {
    fn hash(self) -> u32 {
        match self {
            Style::Slider => 0x80f3_187a,
            Style::List => 0xe870_16bd,
            Style::Switch => 0x21fd_55a2,
            Style::Button => 0xb45c_2d5a,
        }
    }
}

/// A section in the model, as the title lays it out.
#[repr(C)]
pub struct Section {
    cap: u32,
    count: u32,
    rows: *mut usize,
}

/// A row's attribute answers, after its vtable pointer.
#[repr(C)]
struct Limits {
    vt: usize,
    min: u32,
    max: u32,
    step: u32,
    _pad: u32,
}

/// A row of ours: the object and its limits.
pub struct Row {
    pub ptr: usize,
    limits: *mut Limits,
}

// SAFETY: the pointers are to memory we leaked for the process; only the
// game's UI thread uses them (inside the page hook).
unsafe impl Send for Row {}

/// The vtables shared by all our rows (made once): the row's, its two
/// interfaces', its value interface's, and our limits'.
#[derive(Clone, Copy)]
struct Shared {
    row_vt: usize,
    vt_08: usize,
    vt_10: usize,
    value_vt: usize,
    limits_vt: usize,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

/// The title's attribute ids for min, max and step (read once).
static ATTR: [AtomicU32; 3] = [const { AtomicU32::new(u32::MAX) }; 3];

/// Copies `n` vtable entries at `image + vt` (and the one before: the type
/// information) into memory of ours with entry 0 made `first`; returns the
/// copy's vtable pointer.
///
/// # Safety
/// `image + vt` must be a vtable with at least `n` entries readable.
unsafe fn copy_vtable(image: usize, vt: usize, n: usize, first: usize) -> usize {
    let mut v = vec![0usize; n + 1];
    // SAFETY: the caller's promise.
    unsafe {
        let src = (image + vt - 8) as *const usize;
        for (i, slot) in v.iter_mut().enumerate() {
            *slot = std::ptr::read_unaligned(src.add(i));
        }
    }
    v[1] = first;
    v.leak().as_ptr() as usize + 8
}

/// A delete that keeps the object: returns it.
extern "win64" fn keep(this: usize, _flags: u32) -> usize {
    this
}

/// A row's attribute answer: its limits by attribute id.
extern "win64" fn limit(this: usize, id: u32) -> *const u32 {
    match ATTR.iter().position(|a| a.load(Ordering::Relaxed) == id) {
        // SAFETY: `this` is one of our Limits (only they have this vtable).
        Some(i) => (this + 8 + i * 4) as *const u32,
        None => std::ptr::null(),
    }
}

fn shared(image: usize) -> Shared {
    let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = *g {
        return s;
    }
    // SAFETY: this build's vtables (their sizes read from the title) and
    // its attribute id words.
    let s = unsafe {
        for (a, at) in ATTR.iter().zip([ATTR_MIN, ATTR_MAX, ATTR_STEP]) {
            a.store(*((image + at) as *const u32), Ordering::Relaxed);
        }
        Shared {
            row_vt: copy_vtable(image, ROW_VT, 10, keep as *const () as usize),
            vt_08: copy_vtable(image, ROW_VT_08, 6, keep as *const () as usize),
            vt_10: copy_vtable(image, ROW_VT_10, 6, keep as *const () as usize),
            value_vt: copy_vtable(image, VALUE_VT, 2, keep as *const () as usize),
            limits_vt: vec![keep as *const () as usize, limit as *const () as usize]
                .leak()
                .as_ptr() as usize,
        }
    };
    *g = Some(s);
    s
}

/// What a row shows; see [`Row::set`].
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub style: Style,
    pub label: u32,
    pub description: u32,
    /// The option list (lists and switches), from [`list_id`].
    pub list: u32,
    pub min: u32,
    pub max: u32,
}

impl Row {
    /// A new row showing `value` (a `u32` that lives for the process).
    ///
    /// # Safety
    /// `image` must be this build's title; call on the game's UI thread.
    pub unsafe fn new(image: usize, value: *mut u32) -> Row {
        let s = shared(image);
        let limits = Box::leak(Box::new(Limits {
            vt: s.limits_vt,
            min: 0,
            max: 0,
            step: 1,
            _pad: 0,
        })) as *mut Limits;
        // The definition: a copy of an integer setting's type record whose
        // limits are ours, behind a definition reference.
        let mut record = vec![0u8; 0x30];
        // SAFETY: the record is 0x30 readable bytes in the image.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (image + INT_RECORD) as *const u8,
                record.as_mut_ptr(),
                0x30,
            )
        };
        record[..8].copy_from_slice(&(limits as usize).to_le_bytes());
        let record = record.leak().as_ptr() as usize;
        let def = vec![image + DEF_VT, record].leak().as_ptr() as usize;
        let r = vec![0u8; 0x90].leak().as_mut_ptr() as usize;
        // SAFETY: our new 0x90 bytes.
        unsafe {
            let w64 = |o: usize, v: usize| *((r + o) as *mut usize) = v;
            w64(0x00, s.row_vt);
            w64(0x08, s.vt_08);
            w64(0x10, s.vt_10);
            *((r + 0x38) as *mut u32) = 0x100;
            w64(0x40, def);
            w64(0x50, value as usize);
            w64(0x60, s.value_vt);
        }
        Row { ptr: r, limits }
    }

    /// Where the row's value is.
    pub fn value_ptr(&self) -> usize {
        // SAFETY: our row.
        unsafe { *((self.ptr + 0x50) as *const usize) }
    }

    /// Shows `look` and reads the value again.
    ///
    /// # Safety
    /// On the game's UI thread, `image` this build's title.
    pub unsafe fn set(&self, image: usize, look: &Look) {
        // SAFETY: our row and limits; then the title's own "read" entry.
        unsafe {
            let r = self.ptr;
            *((r + 0x1c) as *mut u32) = look.label;
            *((r + 0x20) as *mut u32) = look.description;
            *((r + 0x34) as *mut u32) = look.style.hash();
            *((r + 0x58) as *mut u32) = look.list;
            (*self.limits).min = look.min;
            (*self.limits).max = look.max.max(look.min);
            let init: extern "win64" fn(usize) = std::mem::transmute(image + ROW_INIT);
            init(r);
        }
    }
}

/// The screen's "an item's key" function: an index as the key the screen's
/// paths use (0 for none).
const ITEM_KEY: usize = 0x01b1_9d80;
/// The page model's own path to the screen's data: keys at +0x150, count at
/// +0x210.
const MODEL_PATH: usize = 0x150;
const MODEL_PATH_LEN: usize = 0x210;
/// The path keys of the rows list and of a section's rows.
const ROWS_KEY: u32 = 0x950f_c840;
/// A section's size in the model's array.
const SECTION_SIZE: usize = 0x20;
const SECTION_ROWS_KEY: u32 = 0xabb1_e011;

/// The path the screen's data is written to, as the title builds one.
#[repr(C)]
struct Writer {
    keys: *const u32,
    len: u64,
    path: [u32; 48],
    count: i32,
    _rest: [u8; 0x2c],
}

impl Writer {
    fn push(&mut self, key: u32) {
        let n = self.count as usize;
        if n < self.path.len() {
            self.path[n] = key;
            self.count += 1;
        }
        self.keys = self.path.as_ptr();
        self.len = self.count as u64;
    }
}

/// Tells the screen a row's value now (it changed outside the screen),
/// when the row is on the page shown.
///
/// # Safety
/// On the game's UI thread, `image` this build's title.
pub unsafe fn paint(image: usize, row: usize) {
    // SAFETY: the screen's single instance and its page model, read as the
    // title lays them out; the title's own functions.
    unsafe {
        let screen = *((image + SCREEN) as *const usize);
        if screen == 0 {
            return;
        }
        let model = screen + MODEL;
        let sections = *((model + MODEL_SECTIONS) as *const u32) as usize;
        let array = *((model + MODEL_SECTION_ARRAY) as *const usize);
        if array == 0 {
            return;
        }
        let Some((s, r)) = (0..sections).find_map(|s| {
            let sec = &*((array + s * SECTION_SIZE) as *const Section);
            (0..sec.count as usize)
                .find(|&r| *sec.rows.add(r) == row)
                .map(|r| (s, r))
        }) else {
            return;
        };
        let key: extern "win64" fn(*mut u32, u32) -> *mut u32 =
            std::mem::transmute(image + ITEM_KEY);
        let item = |i: usize| {
            let mut k = 0u32;
            key(&mut k, i as u32);
            k
        };
        let mut w: Writer = std::mem::zeroed();
        let n = (*((model + MODEL_PATH_LEN) as *const i32)).clamp(0, 40) as usize;
        for i in 0..n {
            w.push(*((model + MODEL_PATH + i * 4) as *const u32));
        }
        w.push(ROWS_KEY);
        for k in [item(s), SECTION_ROWS_KEY, item(r)] {
            if k != 0 || k == SECTION_ROWS_KEY {
                w.push(k);
            }
        }
        let paint: extern "win64" fn(usize, *mut Writer) = std::mem::transmute(image + ROW_PAINT);
        paint(row, &mut w);
    }
}

/// The tab the model was filled for.
///
/// # Safety
/// `model` must be the screen's page model.
pub unsafe fn tab(model: usize) -> u32 {
    // SAFETY: the caller's promise.
    unsafe { *((model + MODEL_TAB) as *const u32) }
}

/// The model's section titled `key` (made if new).
///
/// # Safety
/// On the game's UI thread, inside the page fill; `model` the screen's.
pub unsafe fn section(image: usize, model: usize, key: u32) -> *mut Section {
    // SAFETY: the title's own function, its arguments as it calls it.
    unsafe {
        let f: extern "win64" fn(usize, *const u32) -> *mut Section =
            std::mem::transmute(image + SECTION);
        f(model, &key)
    }
}

/// The model's item counts, as the fill takes them: (answer, second
/// result).
///
/// # Safety
/// On the game's UI thread, inside the page fill; `model` the screen's.
pub unsafe fn count(image: usize, model: usize) -> (u32, u32) {
    let mut more = 0u32;
    // SAFETY: the title's own counter, called as the fill calls it.
    let n = unsafe {
        let f: extern "win64" fn(usize, *mut u32) -> u32 = std::mem::transmute(image + COUNT);
        f(model, &mut more)
    };
    (n, more)
}

/// Adds `row` at the end of `section`.
///
/// # Safety
/// On the game's UI thread; `section` from [`section`].
pub unsafe fn push(image: usize, section: *mut Section, row: usize) {
    // SAFETY: the title's array, grown by the title's own function.
    unsafe {
        let s = &mut *section;
        if s.count == s.cap || s.rows.is_null() {
            let grow: extern "win64" fn(*mut Section, u32) = std::mem::transmute(image + GROW);
            grow(s, (s.cap * 2).max(8));
        }
        *s.rows.add(s.count as usize) = row;
        s.count += 1;
    }
}

/// The option lists we made: their keys -> id.
static LIST_IDS: Mutex<Option<HashMap<Vec<u32>, u32>>> = Mutex::new(None);
/// Our ids start here, above every id of the title's.
const FIRST_LIST: u32 = 0xffff_0000;
/// Room in our copy of the registry.
const LISTS_ROOM: usize = 512;

/// murmur3's finalizer: the options map's hash of an index.
fn fmix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// An options map's groups (as the title's maps have), each 16 tags then 16
/// (index, text key) slots; an index's hash picks its group and tag.
const MAP_GROUPS: usize = 2;
const MAP_GROUP: usize = 16 + 16 * 8;

/// An options map naming indices 0.. with `keys` (at most 16).
pub fn options_map(keys: &[u32]) -> Vec<u8> {
    let mut map = vec![0u8; MAP_GROUPS * MAP_GROUP];
    for g in 0..MAP_GROUPS {
        map[g * MAP_GROUP..g * MAP_GROUP + 16].fill(0x80);
    }
    let mut used = [0usize; MAP_GROUPS];
    for (i, k) in keys.iter().take(16).enumerate() {
        let h = fmix(i as u32);
        let g = (h >> 7) as usize % MAP_GROUPS;
        let s = used[g];
        used[g] += 1;
        let at = g * MAP_GROUP;
        map[at + s] = (h & 0x7f) as u8;
        let slot = at + 16 + s * 8;
        map[slot..slot + 4].copy_from_slice(&(i as u32).to_le_bytes());
        map[slot + 4..slot + 8].copy_from_slice(&k.to_le_bytes());
    }
    map
}

/// The id of an option list naming its options with `keys` (at most 16),
/// registered with the screen the first time.
///
/// # Safety
/// On the game's UI thread (the screen reads the registry there).
pub unsafe fn list_id(image: usize, keys: &[u32]) -> u32 {
    let keys: Vec<u32> = keys.iter().copied().take(16).collect();
    let mut g = LIST_IDS.lock().unwrap_or_else(|e| e.into_inner());
    let ids = g.get_or_insert_with(HashMap::new);
    if let Some(id) = ids.get(&keys) {
        return *id;
    }
    let id = FIRST_LIST + ids.len() as u32;
    let map = options_map(&keys).leak().as_ptr() as usize;
    let obj = vec![0u8; 0x30].leak().as_mut_ptr() as usize;
    // SAFETY: our object; then the registry at LISTS as the title keeps it
    // (array, u16 count, u16 capacity), replaced by ours with room.
    unsafe {
        *(obj as *mut usize) = image + OPTIONS_VT;
        *((obj + 0x18) as *mut u32) = MAP_GROUPS as u32;
        *((obj + 0x1c) as *mut u32) = keys.len() as u32 + 1;
        *((obj + 0x20) as *mut usize) = map;
        let reg = image + LISTS;
        let arr = *(reg as *const usize);
        let count = *((reg + 8) as *const u16) as usize;
        let cap = *((reg + 10) as *const u16) as usize;
        let ours = ids.is_empty();
        let arr = if ours || count >= cap {
            let mut v: Vec<[usize; 2]> = Vec::with_capacity(count + LISTS_ROOM);
            for i in 0..count {
                v.push(*((arr + i * 16) as *const [usize; 2]));
            }
            v.resize(count + LISTS_ROOM, [0, 0]);
            let p = v.leak().as_mut_ptr() as usize;
            *(reg as *mut usize) = p;
            *((reg + 10) as *mut u16) = (count + LISTS_ROOM).min(u16::MAX as usize) as u16;
            p
        } else {
            arr
        };
        *((arr + count * 16) as *mut [usize; 2]) = [id as usize, obj];
        *((reg + 8) as *mut u16) = (count + 1) as u16;
    }
    ids.insert(keys, id);
    id
}

/// The screen's focused item: its index among all the page's rows.
const SCREEN_FOCUS: usize = 0x1b70;

/// The row the player is on, if the screen is up.
///
/// # Safety
/// On the game's UI thread, `image` this build's title.
pub unsafe fn focused_row(image: usize) -> Option<usize> {
    // SAFETY: the screen's single instance and its page model, read as the
    // title lays them out.
    unsafe {
        let screen = *((image + SCREEN) as *const usize);
        if screen == 0 {
            return None;
        }
        let mut at = *((screen + SCREEN_FOCUS) as *const u32) as usize;
        let model = screen + MODEL;
        let sections = *((model + MODEL_SECTIONS) as *const u32) as usize;
        let array = *((model + MODEL_SECTION_ARRAY) as *const usize);
        if array == 0 {
            return None;
        }
        for s in 0..sections {
            let sec = &*((array + s * SECTION_SIZE) as *const Section);
            let n = sec.count as usize;
            if at < n {
                return Some(*sec.rows.add(at));
            }
            at -= n;
        }
        None
    }
}

/// The screen's tab picked (its index).
const SCREEN_TAB: usize = 0x1b6c;
/// `focus(screen)`: the screen goes to the item its focus index names.
const FOCUS: usize = 0x0239_ac10;

/// The screen's tab (index) and the item the player is on, if it is up.
///
/// # Safety
/// On the game's UI thread, `image` this build's title.
pub unsafe fn place(image: usize) -> Option<(u32, u32)> {
    // SAFETY: the screen's single instance, read as the title lays it out.
    unsafe {
        let screen = *((image + SCREEN) as *const usize);
        (screen != 0).then(|| {
            (
                *((screen + SCREEN_TAB) as *const u32),
                *((screen + SCREEN_FOCUS) as *const u32),
            )
        })
    }
}

/// The id of the tab whose page is shown, if the screen is up (the title
/// forgets its screen when it closes).
///
/// # Safety
/// On the game's UI thread, `image` this build's title.
pub unsafe fn shown_tab(image: usize) -> Option<u32> {
    // SAFETY: the screen's single instance and its page model.
    unsafe {
        let screen = *((image + SCREEN) as *const usize);
        (screen != 0).then(|| tab(screen + MODEL))
    }
}

/// Puts the player on item `at` of the page shown (its last, if it has
/// fewer now).
///
/// # Safety
/// On the game's UI thread, `image` this build's title.
pub unsafe fn go_to(image: usize, at: u32) {
    // SAFETY: the screen's single instance; the title's own function.
    unsafe {
        let screen = *((image + SCREEN) as *const usize);
        if screen == 0 {
            return;
        }
        let model = screen + MODEL;
        let sections = *((model + MODEL_SECTIONS) as *const u32) as usize;
        let array = *((model + MODEL_SECTION_ARRAY) as *const usize);
        if array == 0 {
            return;
        }
        let items: u32 = (0..sections)
            .map(|s| (*((array + s * SECTION_SIZE) as *const Section)).count)
            .sum();
        if items == 0 {
            return;
        }
        *((screen + SCREEN_FOCUS) as *mut u32) = at.min(items - 1);
        let f: extern "win64" fn(usize) = std::mem::transmute(image + FOCUS);
        f(screen);
    }
}
/// A drawn part (component) of the screen: its parent part, its "shown"
/// bytes (what it asks for and what it is: a part not shown takes no room
/// when laid out) and its node (what is drawn), with the node's opacity and
/// the part's children (count and array).
const PART_PARENT: usize = 0x70;
const PART_SHOWN: usize = 0x154;
const PART_NODE: usize = 0xc8;
const NODE_VT: usize = 0x0658_ff50;
const NODE_OPACITY: usize = 0x8f;
const NODE_CHILD_COUNT: usize = 0xa0;
const NODE_CHILDREN: usize = 0xa8;
/// Part classes: the value's holder in a row (the value and the counter),
/// a row's counter ("1 / 2" and its arrows) and a list row.
const HOLDER_PART_VT: usize = 0x0631_00a0;
const COUNTER_PART_VT: usize = 0x0631_ad00;
const ROW_PART_VT: usize = 0x0631_b060;
/// Levels from a counter up to its row.
const COUNTER_TO_ROW: usize = 3;
/// More children than a part here has: not one of these.
const MAX_CHILDREN: u32 = 8;

/// Parts of counters hidden on the binds page, with their "shown" bytes
/// and opacity as they were: the rows' parts go on to the other pages as
/// they are, and get them back there.
static HIDDEN: Mutex<Vec<(usize, u16, u8)>> = Mutex::new(Vec::new());
/// More hidden parts than the screen has: the oldest are let go.
const MAX_HIDDEN: usize = 4096;

/// The children of a part, by its node (at most [`MAX_CHILDREN`]).
///
/// # Safety
/// `part` a live part of the screen.
unsafe fn children(part: usize) -> &'static [usize] {
    // SAFETY: a live part's node and the array of its children.
    unsafe {
        let node = part + PART_NODE;
        let n = ((node + NODE_CHILD_COUNT) as *const u32).read();
        let at = ((node + NODE_CHILDREN) as *const usize).read();
        if n == 0 || n > MAX_CHILDREN || at == 0 {
            return &[];
        }
        std::slice::from_raw_parts(at as *const usize, n as usize)
    }
}

/// The counter among the children of `holder`, when it is a list row's.
///
/// # Safety
/// `holder` a live part the game is calling.
unsafe fn counter_in(image: usize, holder: usize) -> Option<usize> {
    // SAFETY: a live part's children and parents are live: their vtables
    // and parents.
    unsafe {
        let vt = |p: usize| (p as *const usize).read();
        let parent = |p: usize| ((p + PART_PARENT) as *const usize).read();
        let counter = children(holder)
            .iter()
            .copied()
            .find(|&c| c != 0 && vt(c) == image + COUNTER_PART_VT)?;
        let mut up = counter;
        for _ in 0..COUNTER_TO_ROW {
            up = parent(up);
            if up == 0 {
                return None;
            }
            if vt(up) == image + ROW_PART_VT {
                return Some(counter);
            }
        }
        None
    }
}

/// A part of the settings screen is being called (`part`, on the game's
/// UI thread). On the binds page (`binds`) the rows' counters ("1 / 2" and
/// the arrows) are not shown: laid out without them, the value takes their
/// place, at the row's right edge; only the keys show. On other pages the
/// counters hidden are shown again.
///
/// # Safety
/// `part` a live part of the settings screen the game is calling.
pub unsafe fn on_part(image: usize, part: usize, binds: impl FnOnce() -> bool) {
    // SAFETY: a live part: its vtable.
    if unsafe { (part as *const usize).read() } != image + HOLDER_PART_VT {
        return;
    }
    // SAFETY: as above.
    let Some(counter) = (unsafe { counter_in(image, part) }) else {
        return;
    };
    let mut hidden = HIDDEN.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the counter and its parts are live (their holder is being
    // called); a part is written only with its node's vtable checked.
    unsafe {
        let drawn =
            |p: usize| p != 0 && ((p + PART_NODE) as *const usize).read() == image + NODE_VT;
        let mut parts: Vec<usize> = Vec::with_capacity(8);
        for &c in children(counter) {
            if drawn(c) {
                parts.push(c);
                parts.extend(children(c).iter().copied().filter(|&cc| drawn(cc)));
            }
        }
        if !binds() {
            if !hidden.is_empty() {
                hidden.retain(|&(p, shown, opacity)| {
                    if parts.contains(&p) {
                        ((p + PART_SHOWN) as *mut u16).write_volatile(shown);
                        ((p + PART_NODE + NODE_OPACITY) as *mut u8).write_volatile(opacity);
                        return false;
                    }
                    true
                });
            }
            return;
        }
        for &p in &parts {
            let shown = (p + PART_SHOWN) as *mut u16;
            let opacity = (p + PART_NODE + NODE_OPACITY) as *mut u8;
            let (s, o) = (shown.read_volatile(), opacity.read_volatile());
            if s == 0 && o == 0 {
                continue;
            }
            if !hidden.iter().any(|&(h, ..)| h == p) {
                if hidden.len() >= MAX_HIDDEN {
                    hidden.remove(0);
                }
                hidden.push((p, s, o));
            }
            shown.write_volatile(0);
            opacity.write_volatile(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_maps_are_tagged_as_the_title_tags_them() {
        // The title's map for a list naming indices 0, 2 and 3 has the tags
        // 00, 06 and 27.
        assert_eq!(fmix(0) & 0x7f, 0x00);
        assert_eq!(fmix(2) & 0x7f, 0x06);
        assert_eq!(fmix(3) & 0x7f, 0x27);
        // Its 8-option map keeps 0, 2, 3 and 6 in the first group and 1,
        // 4, 5 and 7 (tags 37, 05, 4d, 44) in the second.
        let m = options_map(&[10, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(&m[..5], &[0x00, 0x06, 0x27, 0x08, 0x80]);
        assert_eq!(&m[16..24], &[0, 0, 0, 0, 10, 0, 0, 0]);
        assert_eq!(&m[24..32], &[2, 0, 0, 0, 12, 0, 0, 0]);
        let g = MAP_GROUP;
        assert_eq!(&m[g..g + 5], &[0x37, 0x05, 0x4d, 0x44, 0x80]);
        assert_eq!(&m[g + 16..g + 24], &[1, 0, 0, 0, 11, 0, 0, 0]);
    }
}
