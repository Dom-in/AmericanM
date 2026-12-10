//! The game's settings screen, made AmericanM's (build b99f876b only).
//!
//! The screen's tabs are added one by one by a builder in the title, each
//! with an id, a page and a label key. The account tab (KONTO: the
//! publisher's account, credits and legal pages) is added last, and only
//! when a check before it says so: that check's branch is made to always
//! skip it, so the tab is never made.

/// The branch over the account tab's add (`jne +0x27`), and what it
/// becomes (`jmp +0x27`).
const ACCOUNT_SKIP: usize = 0x023a_56da;
const ACCOUNT_SKIP_WAS: [u8; 2] = [0x75, 0x27];
const ACCOUNT_SKIP_NOW: [u8; 2] = [0xeb, 0x27];

/// Takes the account tab out of the settings. Called when the title is
/// mapped, before any menu is built.
pub fn install(image: usize) -> Result<(), String> {
    // SAFETY: this build's code, checked before it is changed; no menu is
    // being built yet.
    unsafe {
        crate::hook::patch_bytes(image + ACCOUNT_SKIP, &ACCOUNT_SKIP_WAS, &ACCOUNT_SKIP_NOW)
    }
    .map_err(|e| format!("account tab branch: {e:?}"))
}
