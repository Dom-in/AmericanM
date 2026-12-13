//! The game's settings screen, made AmericanM's (build b99f876b only).
//!
//! The screen's tabs are added one by one by a builder in the title, each
//! with an id, a page and a label key. The account tab (KONTO: the
//! publisher's account, credits and legal pages) is added last, and only
//! when a check before it says so: that check's branch is made to always
//! skip it, so the tab is never made.
//!
//! AmericanM's own pages ([`pages`]: voice chat, resources' tabs) become
//! tabs of the same screen, after the game's: when the builder has added
//! its tabs ([`TABS_END`]) the title's own "add tab" adds one per page,
//! laid out as the game's plain list pages. When a tab is shown the title
//! fills the screen's page model ([`native`]); at the end of that fill
//! ([`PAGE_END`]) a page of ours gets its sections and rows, made as the
//! title makes its own. The screen draws and edits them as its own: the
//! player's changes land in the rows' values, read by [`pages::changes`].

pub mod binds_page;
pub mod native;
pub mod pages;
pub mod server_tabs;
pub mod voice_page;
pub mod words;

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The branch over the account tab's add (`jne +0x27`), and what it
/// becomes (`jmp +0x27`).
const ACCOUNT_SKIP: usize = 0x023a_56da;
const ACCOUNT_SKIP_WAS: [u8; 2] = [0x75, 0x27];
const ACCOUNT_SKIP_NOW: [u8; 2] = [0xeb, 0x27];

/// After the tab builder's last add: `nop; add rsp, 0x58` (`rsi` the
/// screen).
const TABS_END: usize = 0x023a_5703;
const TABS_END_BYTES: [u8; 5] = [0x90, 0x48, 0x83, 0xc4, 0x58];
/// `add_tab(screen, &id, page, label, layout)`.
const ADD_TAB: usize = 0x023a_5790;
/// The layout of the game's plain list pages.
const LIST_LAYOUT: u32 = 0xe4df_46d5;
/// The end of the page fill: `cmp edi, 2; mov rcx, rsi` (`rsi` the model).
const PAGE_END: usize = 0x0239_dc44;
const PAGE_END_BYTES: [u8; 6] = [0x83, 0xff, 0x02, 0x48, 0x89, 0xf1];

static IMAGE: AtomicUsize = AtomicUsize::new(0);

/// Takes the account tab out of the settings and makes room for ours.
/// Called when the title is mapped, before any menu is built.
pub fn install(image: usize) -> Result<(), String> {
    IMAGE.store(image, Ordering::Relaxed);
    // SAFETY: this build's code, checked before it is changed; no menu is
    // being built yet.
    unsafe {
        crate::hook::patch_bytes(image + ACCOUNT_SKIP, &ACCOUNT_SKIP_WAS, &ACCOUNT_SKIP_NOW)
            .map_err(|e| format!("account tab branch: {e:?}"))?;
        hook_rsi(
            image + TABS_END,
            &TABS_END_BYTES,
            tabs_added as *const () as usize,
        )
        .map_err(|e| format!("tab builder: {e}"))?;
        hook_rsi(
            image + PAGE_END,
            &PAGE_END_BYTES,
            page_filled as *const () as usize,
        )
        .map_err(|e| format!("page fill: {e}"))?;
    }
    Ok(())
}

/// Replaces `bytes` at `site` with a call of `ours(rsi) -> u64`: the
/// volatile registers kept; a non-zero answer goes to `edi` (low half) and
/// `ebx` (high half); then `bytes` run as they were, then on.
///
/// # Safety
/// `site` must be this build's code holding `bytes` (whole instructions, no
/// RIP-relative ones), with the stack 16-aligned there.
unsafe fn hook_rsi(site: usize, bytes: &[u8], ours: usize) -> Result<(), String> {
    // SAFETY: the caller's promise.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, bytes.len()) };
    if found != bytes {
        return Err(format!("unexpected code {found:02x?}"));
    }
    let mut t: Vec<u8> = vec![
        0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53, // push rax..r11
        0x48, 0x83, 0xec, 0x28, // sub rsp, 0x28 (shadow space; aligned)
        0x48, 0x89, 0xf1, // mov rcx, rsi
        0x48, 0xb8, // mov rax, ours
    ];
    t.extend_from_slice(&(ours as u64).to_le_bytes());
    t.extend_from_slice(&[
        0xff, 0xd0, // call rax
        // A non-zero answer is the fill's item counts: edi (low), ebx.
        0x48, 0x85, 0xc0, // test rax, rax
        0x74, 0x08, // jz +8
        0x89, 0xc7, // mov edi, eax
        0x48, 0xc1, 0xe8, 0x20, // shr rax, 32
        0x89, 0xc3, // mov ebx, eax
        0x48, 0x83, 0xc4, 0x28, // add rsp, 0x28
        0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58, // pop
    ]);
    t.extend_from_slice(bytes);
    // SAFETY: checked above; no thread runs a menu build yet.
    unsafe { crate::hook::patch_with_thunk(site, bytes.len(), &t, site + bytes.len()) }
        .map_err(|e| format!("{e:?}"))
}

/// A tab's id and page hash for our page `id`.
fn tab_ids(id: &str) -> (u32, u32) {
    (
        crate::text::our_key(&format!("tab:{id}")),
        crate::text::our_key(&format!("page:{id}")),
    )
}

/// The title has added its tabs to `screen`: ours after them.
extern "win64" fn tabs_added(screen: usize) -> u64 {
    let image = IMAGE.load(Ordering::Relaxed);
    let mut bar = BAR.lock().unwrap_or_else(|e| e.into_inner());
    bar.clear();
    let tabs: Vec<(u32, u32, u32)> = pages::with_pages(|ps| {
        ps.iter()
            .filter(|p| p.on.is_none())
            .inspect(|p| bar.push((tab_ids(&p.id).0, p.label.clone())))
            .map(|p| {
                let (id, page) = tab_ids(&p.id);
                (
                    id,
                    page,
                    crate::text::set(image, &format!("tab:{}", p.id), &p.label),
                )
            })
            .collect()
    });
    drop(bar);
    for (id, page, label) in tabs {
        // SAFETY: the title's own add, called as its builder calls it, on
        // the thread building the screen.
        unsafe {
            let add: extern "win64" fn(usize, *const u32, u32, u32, u32) =
                std::mem::transmute(image + ADD_TAB);
            add(screen, &id, page, label, LIST_LAYOUT);
        }
    }
    0
}

/// Our tabs on the bar as it was built (id, label): the title builds it
/// each time the screen opens and keeps it until the screen closes, so a
/// page taken away meanwhile still has its tab there.
static BAR: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

/// What the tab (`label`) of a page that is gone shows until the screen
/// closes: one line that says so.
fn gone_page(label: &str, w: &words::Words) -> pages::Page {
    pages::Page {
        id: "gone".into(),
        label: label.to_owned(),
        on: None,
        sections: vec![pages::Section {
            title: label.to_owned(),
            rows: vec![pages::Row {
                id: "gone".into(),
                label: w.get("tabs.gone").to_owned(),
                description: String::new(),
                kind: pages::Kind::Button,
                value: 0,
            }],
        }],
    }
}

/// Our rows, by (page, row): made once, kept for the process.
static ROWS: Mutex<Option<HashMap<(String, String), native::Row>>> = Mutex::new(None);

/// The title has filled the page model `model`: if the tab is ours, its
/// sections and rows go in.
extern "win64" fn page_filled(model: usize) -> u64 {
    let image = IMAGE.load(Ordering::Relaxed);
    // SAFETY: called from the page fill with the screen's model.
    let tab = unsafe { native::tab(model) };
    // Built now: what changes from here on makes it stale again.
    STALE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|&t| t != tab);
    let page = pages::with_pages(|ps| {
        ps.iter()
            .find(|p| p.on.unwrap_or(tab_ids(&p.id).0) == tab)
            .cloned()
    })
    .or_else(|| {
        let bar = BAR.lock().unwrap_or_else(|e| e.into_inner());
        let (_, label) = bar.iter().find(|(t, _)| *t == tab)?;
        let page = gone_page(label, &words::for_language(language()));
        pages::add_cells(&page);
        Some(page)
    });
    let Some(page) = page else {
        return 0;
    };
    let text = |name: String, t: &str| crate::text::set(image, &name, t);
    let mut rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
    let rows = rows.get_or_insert_with(HashMap::new);
    for (si, sec) in page.sections.iter().enumerate() {
        let title = text(format!("{}:s{si}", page.id), &sec.title);
        // SAFETY: inside the fill, on its thread, with its model.
        let s = unsafe { native::section(image, model, title) };
        if s.is_null() {
            continue;
        }
        for r in &sec.rows {
            let Some(cell) = pages::cell(&page.id, &r.id) else {
                continue;
            };
            let name = format!("{}:{}", page.id, r.id);
            let label = text(format!("{name}:l"), &r.label);
            let description = text(format!("{name}:d"), &r.description);
            let (style, list, min, max) = match &r.kind {
                pages::Kind::Slider { min, max } => (native::Style::Slider, 0, *min, *max),
                pages::Kind::Button => (native::Style::Button, 0, 0, 0),
                pages::Kind::Text(t) => {
                    // Two places for the text: a new text goes to the one not
                    // shown, and the row moves to it (the screen draws an
                    // option's text when the value changes).
                    let keys = [text(format!("{name}:v0"), t), text(format!("{name}:v1"), t)];
                    // SAFETY: on the UI thread, inside the fill.
                    let list = unsafe { native::list_id(image, &keys) };
                    (native::Style::List, list, 0, 1)
                }
                pages::Kind::List(_) | pages::Kind::Switch { .. } => {
                    let words: Vec<&str> = match &r.kind {
                        pages::Kind::Switch { off, on } => vec![off, on],
                        pages::Kind::List(o) => o.iter().map(String::as_str).collect(),
                        pages::Kind::Slider { .. } | pages::Kind::Button | pages::Kind::Text(_) => {
                            Vec::new()
                        }
                    };
                    // A resource's words go by their place in the row, so
                    // that a server changing them does not fill the game's
                    // text table.
                    let theirs = server_tabs::is_resource_page(&page.id);
                    let keys: Vec<u32> = words
                        .iter()
                        .enumerate()
                        .map(|(i, w)| {
                            if theirs {
                                text(format!("{name}:o{i}"), w)
                            } else {
                                text(format!("word:{w}"), w)
                            }
                        })
                        .collect();
                    let style = if matches!(r.kind, pages::Kind::Switch { .. }) {
                        native::Style::Switch
                    } else {
                        native::Style::List
                    };
                    // SAFETY: on the UI thread, inside the fill.
                    let list = unsafe { native::list_id(image, &keys) };
                    (style, list, 0, keys.len().saturating_sub(1) as u32)
                }
            };
            let row = rows
                .entry((page.id.clone(), r.id.clone()))
                // SAFETY: on the UI thread; the cell lives forever.
                .or_insert_with(|| unsafe { native::Row::new(image, cell.as_ptr()) });
            let look = native::Look {
                style,
                label,
                description,
                list,
                min,
                max,
            };
            // SAFETY: our row, on the UI thread, inside the fill.
            unsafe {
                row.set(image, &look);
                native::push(image, s, row.ptr);
            }
        }
    }
    // The fill counted its items before ours went in: counted again, as
    // the fill counts them.
    // SAFETY: inside the fill, with its model.
    let (items, more) = unsafe { native::count(image, model) };
    (u64::from(more) << 32) | u64::from(items)
}

/// The title's "a setting's value changed" (its value's address): the
/// screen reads the rows showing it again.
const VALUE_CHANGED: usize = 0x023a_3420;
/// The settings screen's panel (low half of its id).
const SCREEN_PANEL: u32 = 0x2e95_ba1e;

/// Values an owner changed, to be shown: told to the screen on its thread.
static CHANGED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Sets a row's value from its owner and has the screen show it, open or
/// not.
pub fn update(page: &str, row: &str, value: u32) {
    if pages::value(page, row) == Some(value) {
        return;
    }
    pages::set_value(page, row, value);
    if let Some(cell) = pages::cell(page, row) {
        let p = cell.as_ptr() as usize;
        let mut q = CHANGED.lock().unwrap_or_else(|e| e.into_inner());
        if !q.contains(&p) {
            q.push(p);
        }
    }
}

/// Shows `text` on the right of a `Kind::Text` row, in place.
pub fn show_text(page: &str, row: &str, text: &str) {
    let image = IMAGE.load(Ordering::Relaxed);
    if image == 0 {
        return;
    }
    let now = pages::value(page, row).unwrap_or(0).min(1);
    let next = 1 - now;
    crate::text::set(image, &format!("{page}:{row}:v{next}"), text);
    update(page, row, next);
    // The other place too, for when the player moves the row.
    crate::text::set(image, &format!("{page}:{row}:v{now}"), text);
}

/// A panel of the game's is being called (on the game's UI thread): while
/// it is the settings screen, the changed values are told to it.
///
/// # Safety
/// `part` the live panel the game is calling, `id` its id.
pub unsafe fn on_panel(id: u64, part: usize) {
    if id as u32 != SCREEN_PANEL {
        return;
    }
    let image = IMAGE.load(Ordering::Relaxed);
    note_focus(image);
    refresh_step(image);
    // The binds rows show only their keys, where the counters were.
    // SAFETY: a part of the screen the game is calling, on its UI thread.
    unsafe {
        native::on_part(image, part, || {
            let screen = *((image + native::SCREEN) as *const usize);
            screen != 0 && native::tab(screen + native::MODEL) == tab_ids(binds_page::PAGE).0
        });
    }
    let Ok(mut q) = CHANGED.try_lock() else {
        return;
    };
    if q.is_empty() {
        return;
    }
    let Ok(rows) = ROWS.try_lock() else {
        return;
    };
    for p in q.drain(..) {
        // SAFETY: the title's own notice, on its UI thread, for a value
        // that lives forever.
        unsafe {
            let row = rows
                .iter()
                .flat_map(|m| m.values())
                .find(|r| r.value_ptr() == p);
            let f: extern "win64" fn(usize) = std::mem::transmute(image + VALUE_CHANGED);
            f(p);
            if let Some(r) = row {
                native::paint(image, r.ptr);
            }
        }
    }
}

/// The language the game shows its text in (the joaat of its code; 0 while
/// unknown).
fn language() -> u32 {
    match IMAGE.load(Ordering::Relaxed) {
        0 => 0,
        image => crate::language::in_use(image),
    }
}

/// Our row the player is on: (page, row), and when it was seen.
static FOCUSED: Mutex<Option<(String, String, std::time::Instant)>> = Mutex::new(None);

/// Notes which of our rows the player is on (on the UI thread, while the
/// screen is up).
fn note_focus(image: usize) {
    // SAFETY: the screen's panel is being called, on its UI thread.
    let row = unsafe { native::focused_row(image) };
    let Ok(rows) = ROWS.try_lock() else {
        return;
    };
    let ours = row.and_then(|p| {
        rows.iter()
            .flat_map(|m| m.iter())
            .find(|(_, r)| r.ptr == p)
            .map(|((page, row), _)| (page.clone(), row.clone()))
    });
    *FOCUSED.lock().unwrap_or_else(|e| e.into_inner()) =
        ours.map(|(p, r)| (p, r, std::time::Instant::now()));
}

/// Our row the player is on now, as (page, row): none when the screen is
/// not up or the player is on one of the game's rows.
pub fn focused() -> Option<(String, String)> {
    let g = FOCUSED.lock().unwrap_or_else(|e| e.into_inner());
    let (p, r, at) = g.as_ref()?;
    (at.elapsed() < std::time::Duration::from_millis(300)).then(|| (p.clone(), r.clone()))
}

/// Changes the game's texts of `page`'s rows and sections in place (as
/// the page fill names them), for a page that is up.
pub fn retext(page: &pages::Page) {
    let image = IMAGE.load(Ordering::Relaxed);
    if image == 0 {
        return;
    }
    for (si, sec) in page.sections.iter().enumerate() {
        crate::text::set(image, &format!("{}:s{si}", page.id), &sec.title);
        for r in &sec.rows {
            let name = format!("{}:{}", page.id, r.id);
            crate::text::set(image, &format!("{name}:l"), &r.label);
            crate::text::set(image, &format!("{name}:d"), &r.description);
        }
    }
}

/// Our tabs whose pages changed since they were built (tab ids): a page
/// that is up is built again, the others are when the player goes to them.
static STALE: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// A rebuild under way: the tab (index) and the item the player was on.
static REBUILDING: Mutex<Option<(u32, u32, Instant)>> = Mutex::new(None);
static PACE: Mutex<Pace> = Mutex::new(Pace::new());

/// Has `page` built again (its rows or labels changed, or it is gone), if
/// it is the one the player looks at.
pub fn refresh(page: &str) {
    let tab = tab_ids(page).0;
    let mut stale = STALE.lock().unwrap_or_else(|e| e.into_inner());
    if !stale.contains(&tab) {
        stale.push(tab);
    }
}

/// When the page the player looks at is built again: once its changes
/// settle, and not again at once, so that a resource changing its tab all
/// the time does not keep the player from using the screen.
struct Pace {
    /// The last call (calls stop while the screen is closed).
    called: Option<Instant>,
    /// The page has been stale since.
    since: Option<Instant>,
    /// The last rebuild.
    last: Option<Instant>,
}

impl Pace {
    /// Longer without a call: the screen was closed.
    const CLOSED: Duration = Duration::from_millis(300);
    const SETTLE: Duration = Duration::from_millis(400);
    const BETWEEN: Duration = Duration::from_secs(3);

    const fn new() -> Self {
        Self {
            called: None,
            since: None,
            last: None,
        }
    }

    /// Whether to build the page shown again at `now` (`stale`: it changed
    /// since it was built).
    fn due(&mut self, now: Instant, stale: bool) -> bool {
        let closed = self.called.is_none_or(|t| now - t > Self::CLOSED);
        self.called = Some(now);
        if !stale || closed {
            self.since = None;
        }
        if !stale {
            return false;
        }
        let since = *self.since.get_or_insert(now);
        let due = now - since >= Self::SETTLE && self.last.is_none_or(|t| now - t >= Self::BETWEEN);
        if due {
            self.last = Some(now);
            self.since = None;
        }
        due
    }
}

/// A rebuild's steps, on the UI thread: the player switches to the tab
/// before and back (as with LB and RB: the title builds the page again just
/// as it does then), then is put back on the item they were on. Ours come
/// after the title's tabs, so there always is one before.
fn refresh_step(image: usize) {
    // Held by this very thread when going to an item calls panels.
    let Ok(mut g) = REBUILDING.try_lock() else {
        return;
    };
    // SAFETY: the screen's panel is being called, on its UI thread.
    let (Some((tab, at)), Some(shown)) =
        (unsafe { (native::place(image), native::shown_tab(image)) })
    else {
        return;
    };
    let now = Instant::now();
    match *g {
        None => {
            let stale = STALE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&shown);
            if PACE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .due(now, stale)
            {
                *g = Some((tab, at, now));
                crate::input::tap(crate::input::LB);
                crate::input::tap(crate::input::RB);
            }
        }
        Some((was, item, since)) if crate::input::taps_done() => {
            // Not when the screen was closed and opened meanwhile.
            if tab == was && now - since < Duration::from_secs(2) {
                // SAFETY: as above.
                unsafe { native::go_to(image, item) };
            }
            *g = None;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_built_again_once_its_changes_settle_and_not_at_once() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut p = Pace::new();
        // Nothing changed.
        assert!(!p.due(at(0), false));
        // Changed: it settles first.
        assert!((1..5).all(|i| !p.due(at(i * 100), true)));
        assert!(p.due(at(500), true));
        // Changed all the time: again only after a while.
        let again = (6..60).map(|i| i * 100).find(|&ms| p.due(at(ms), true));
        assert_eq!(again, Some(3500));
        // Closed for long, opened again: the time before does not count
        // (the title fills the page anew on opening).
        assert!(!p.due(at(20_000), true));
        assert!(!p.due(at(20_016), false));
    }

    #[test]
    fn a_tab_whose_page_is_gone_says_so() {
        for code in ["en", "pl"] {
            let w = words::for_language(am_protocol::joaat(code));
            let p = gone_page("HUD", &w);
            let row = &p.sections[0].rows[0];
            assert_eq!(p.sections[0].title, "HUD");
            assert_eq!(row.kind, pages::Kind::Button);
            assert!(!row.label.is_empty() && row.label != "tabs.gone");
            assert!(!server_tabs::is_resource_page(&p.id));
            pages::add_cells(&p);
            assert_eq!(pages::value("gone", "gone"), Some(0));
        }
    }
}
