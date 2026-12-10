//! The game's language, through the game's own language setting (build
//! b99f876b only).
//!
//! larp's `LARP_LANGUAGE` is the language of larp's own menu and overlay;
//! it never reaches the title. The title picks its text language like
//! this (read with `calls`, `disasm`, `refs` and `dump` in this
//! repository):
//!
//! * At start it asks Windows for the user's locale
//!   (`GetUserDefaultLocaleName`, which larp passes through to the host),
//!   maps it to one of its languages and keeps that as the *system
//!   language*. On a PC with Polish regional settings that is Polish,
//!   whatever larp's own language is.
//! * Its settings (the same block its settings menu edits and its profile
//!   saves) have a language field: 0 follows the system language, any
//!   other value is a language id, the joaat hash of the language code
//!   (`en`, `pl`, ...). When the profile's settings are loaded, and on
//!   every settings change, the title applies that field with its own
//!   "set language" function, which checks the id against the languages
//!   its text system has and asks for the text to be reloaded.
//!
//! So choosing a language is choosing that setting. `AMERICANM_LANGUAGE`
//! (the launcher's `--language`) names it: once the profile's settings are
//! loaded we put the id into the setting and do what the title does on a
//! settings change: its "set language", then its text reload. `system`
//! puts 0 back. An id the title's text system does not know is left out
//! (the setting keeps its value) and noted in the log. Nothing here skips
//! or answers any check: the title validates the language itself.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// The settings manager (pointer); its object at `+8` hands out the
/// settings block through virtual function [`SETTINGS_FN`].
const SETTINGS_MANAGER: usize = 0x0aad_3ce0;
const SETTINGS_OBJECT: usize = 0x8;
/// `fn(object) -> *mut settings`, as a vtable offset.
const SETTINGS_FN: usize = 0x48;
/// The language field of the settings block (u32 language id, 0: system).
const LANGUAGE_FIELD: usize = 0x424;
/// "Set language": `fn(id: u32) -> bool`, 0 back to the system language;
/// false (nothing changed) for a language the text system lacks or before
/// it is up.
const SET_LANGUAGE: usize = 0x0221_7630;
/// Asks for the text to be reloaded in the language now in use: `fn()`.
const RELOAD_TEXT: usize = 0x0375_c2f0;
/// Whether the text system has a language: `fn(id: u32) -> bool`.
const LANGUAGE_KNOWN: usize = 0x0068_9230;
/// The text system (pointer): null until it is up.
const TEXT_SYSTEM: usize = 0x0744_64c0;
/// The language in use when set through the setting (u32, 0: none).
const CURRENT: usize = 0x071b_8c70;
/// The system language the title worked out at start (u32).
const SYSTEM: usize = 0x071b_8c74;

/// The language the title shows its text in: the one set through the
/// setting, else the system language it worked out at start (the joaat of
/// the language code; 0 before either is known).
pub fn in_use(image: usize) -> u32 {
    // SAFETY: two u32 globals of this build, written by the title.
    unsafe {
        let word = |rva: usize| ((image + rva) as *const u32).read_volatile();
        match word(CURRENT) {
            0 => word(SYSTEM),
            id => id,
        }
    }
}

/// What the player asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Follow the system language (the setting's 0).
    System,
    /// A language code, and the ids to try for it: the whole tag, then its
    /// first part (`en-GB`, then `en`).
    Code(String, Vec<u32>),
}

/// Parses `AMERICANM_LANGUAGE`: `system` or a language tag.
pub fn parse(value: &str) -> Option<Choice> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("system") {
        return Some(Choice::System);
    }
    if !am_shared::language::is_tag(v) {
        return None;
    }
    let mut ids = vec![am_protocol::joaat(v)];
    if let Some((first, _)) = v.split_once('-') {
        let id = am_protocol::joaat(first);
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Some(Choice::Code(v.to_ascii_lowercase(), ids))
}

static WANTED: Mutex<Option<Choice>> = Mutex::new(None);
/// Times we wrote the setting; a few at most, in case a later settings
/// load puts the profile's value back.
static APPLIED: AtomicUsize = AtomicUsize::new(0);
const MAX_APPLIES: usize = 4;
/// The id we settled on (0: system or none yet).
static CHOSEN: AtomicU32 = AtomicU32::new(0);
/// The game's own values were logged once.
static REPORTED: AtomicBool = AtomicBool::new(false);
/// Change the language as soon as the profile is loaded instead of once
/// the world is in (`AMERICANM_LANGUAGE_AT=boot`).
static AT_BOOT: AtomicBool = AtomicBool::new(false);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(s: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(s);
    }
}

pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// Reads `AMERICANM_LANGUAGE` once, at install.
pub fn init() {
    AT_BOOT.store(
        std::env::var("AMERICANM_LANGUAGE_AT").is_ok_and(|v| v == "boot"),
        Ordering::Relaxed,
    );
    let Ok(v) = std::env::var(am_shared::language::ENV) else {
        return;
    };
    match parse(&v) {
        Some(c) => {
            note(format!("asked for {v:?}"));
            *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
        }
        None => note(format!(
            "{v:?} is not a language tag; the game's setting stays"
        )),
    }
}

/// The game's settings block, or `None` before its settings manager is up.
///
/// # Safety
/// `image` is build b99f876b's image; main thread.
pub(crate) unsafe fn settings_block(image: usize) -> Option<usize> {
    // SAFETY: the caller's promise; the manager owns its object.
    unsafe {
        let manager = ((image + SETTINGS_MANAGER) as *const usize).read_volatile();
        if manager == 0 {
            return None;
        }
        let object = ((manager + SETTINGS_OBJECT) as *const usize).read_volatile();
        if object == 0 {
            return None;
        }
        let vtable = (object as *const usize).read_volatile();
        let get: extern "C" fn(usize) -> usize =
            std::mem::transmute(((vtable + SETTINGS_FN) as *const usize).read_volatile());
        Some(get(object)).filter(|&s| s != 0)
    }
}

/// Runs on the main thread from the boot tick.
///
/// # Safety
/// `image` is build b99f876b's image; main thread.
pub unsafe fn tick(image: usize, session_state: u32, world_ready: bool) {
    // Changing the language reloads the game's text. Done while the
    // world session was still starting (state 0, before the world was
    // in) the game stopped there for good; once the world is in it is
    // the same situation as a change in the game's settings menu.
    // `AMERICANM_LANGUAGE_AT=boot` keeps the early change (for testing).
    if !world_ready && !AT_BOOT.load(Ordering::Relaxed) {
        return;
    }
    // The profile's settings are loaded in session state 6; before that a
    // value of ours would be overwritten by the load.
    if !matches!(session_state, 0 | 13) || APPLIED.load(Ordering::Relaxed) >= MAX_APPLIES {
        return;
    }
    // SAFETY: this build's globals and functions, on the main thread.
    unsafe {
        let ptr = |rva: usize| ((image + rva) as *const usize).read_volatile();
        let word = |rva: usize| ((image + rva) as *const u32).read_volatile();
        if ptr(TEXT_SYSTEM) == 0 {
            return;
        }
        let Some(settings) = settings_block(image) else {
            return;
        };
        let field = (settings + LANGUAGE_FIELD) as *mut u32;
        if !REPORTED.swap(true, Ordering::Relaxed) {
            note(format!(
                "game setting {:#010x}, in use {:#010x}, system {:#010x}",
                field.read_volatile(),
                word(CURRENT),
                word(SYSTEM)
            ));
        }
        let wanted = WANTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(wanted) = wanted else {
            APPLIED.store(MAX_APPLIES, Ordering::Relaxed);
            return;
        };
        let id = match &wanted {
            Choice::System => 0,
            Choice::Code(code, ids) => match CHOSEN.load(Ordering::Relaxed) {
                0 => {
                    let known: extern "C" fn(u32) -> bool =
                        std::mem::transmute(image + LANGUAGE_KNOWN);
                    let Some(id) = ids.iter().copied().find(|&id| known(id)) else {
                        note(format!(
                            "the game has no language {code:?}; its setting stays"
                        ));
                        APPLIED.store(MAX_APPLIES, Ordering::Relaxed);
                        return;
                    };
                    CHOSEN.store(id, Ordering::Relaxed);
                    id
                }
                id => id,
            },
        };
        let before = field.read_volatile();
        if before == id && word(CURRENT) == id {
            return;
        }
        // What the title does when its settings change the language: the
        // setting, then "set language" and, if that took, a text reload.
        field.write_volatile(id);
        let set: extern "C" fn(u32) -> bool = std::mem::transmute(image + SET_LANGUAGE);
        let took = set(id);
        if took {
            std::mem::transmute::<usize, extern "C" fn()>(image + RELOAD_TEXT)();
        }
        APPLIED.fetch_add(1, Ordering::Relaxed);
        note(format!(
            "setting {before:#010x} -> {id:#010x} ({wanted:?}): {}; in use {:#010x}, system {:#010x}",
            if took { "applied" } else { "not taken" },
            word(CURRENT),
            word(SYSTEM)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tags_and_system() {
        assert_eq!(parse("system"), Some(Choice::System));
        assert_eq!(parse(" System "), Some(Choice::System));
        // The ids are the joaat hashes of the codes: the title's own
        // fallback language is `en` (0x08659ed8); Polish settings give `pl`.
        assert_eq!(
            parse("en"),
            Some(Choice::Code("en".into(), vec![0x0865_9ed8]))
        );
        assert_eq!(
            parse("PL"),
            Some(Choice::Code("pl".into(), vec![0x0ffe_1db5]))
        );
        let Some(Choice::Code(code, ids)) = parse("en-GB") else {
            panic!("en-GB");
        };
        assert_eq!(code, "en-gb");
        assert_eq!(ids, vec![am_protocol::joaat("en-gb"), 0x0865_9ed8]);
        assert_eq!(parse(""), None);
        assert_eq!(parse("english!"), None);
    }
}
