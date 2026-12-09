//! The one overlay window of the client, shared by the loading screen and
//! resource pages, started on first use (`AMERICANM_NUI=0` turns it off).
//!
//! Pages of the resource [`BUILTIN`] come from this DLL; every other
//! resource's files come from what the session installs with
//! [`set_resource_files`].

use std::sync::{Arc, Mutex, OnceLock, RwLock};

use am_nui::{Command, Files, Nui};

/// The resource name of the client's own pages.
pub const BUILTIN: &str = "americanm";

static RESOURCE_FILES: RwLock<Option<Files>> = RwLock::new(None);
static NUI: OnceLock<Mutex<Option<Nui>>> = OnceLock::new();

fn builtin(path: &str) -> Option<Vec<u8>> {
    match path {
        "loading/index.html" => Some(include_bytes!("../ui/loading/index.html").to_vec()),
        _ => crate::frontend::menu_file(path),
    }
}

/// Where resource pages' files come from from now on.
pub fn set_resource_files(files: Files) {
    if let Ok(mut f) = RESOURCE_FILES.write() {
        *f = Some(files);
    }
}

/// Starts the overlay if it is not running yet. `Err` says why there is
/// none (turned off, or it could not start); later calls return the same.
pub fn start(data_dir: std::path::PathBuf) -> Result<(), String> {
    let cell = NUI.get_or_init(|| {
        if std::env::var_os("AMERICANM_NUI").is_some_and(|v| v == "0") {
            return Mutex::new(None);
        }
        let serve: Files = Arc::new(|res, path| {
            if res == BUILTIN {
                return builtin(path);
            }
            if res == crate::debug::RESOURCE {
                return (path == crate::debug::PAGE)
                    .then(|| include_bytes!("../ui/debug/index.html").to_vec());
            }
            if res == crate::frontend::RESOURCE {
                return if path == crate::frontend::PAGE {
                    Some(include_bytes!("../ui/menu/index.html").to_vec())
                } else {
                    crate::frontend::menu_file(path)
                };
            }
            if res == crate::pausemouse::RESOURCE {
                return (path == crate::pausemouse::PAGE)
                    .then(|| include_bytes!("../ui/pausemouse/index.html").to_vec());
            }
            if res == crate::console::RESOURCE {
                return (path == crate::console::PAGE)
                    .then(|| include_bytes!("../ui/console/index.html").to_vec());
            }
            if res == crate::voice::RESOURCE {
                return (path == crate::voice::PAGE)
                    .then(|| include_bytes!("../ui/voice/index.html").to_vec());
            }
            let f = RESOURCE_FILES.read().ok()?.clone()?;
            f(res, path)
        });
        // What pages post: the menu and console are ours; a resource's are
        // calls to its scripts (`RegisterNUICallback`).
        let inbox: am_nui::Inbox = Arc::new(|res, text| {
            if res == crate::frontend::RESOURCE {
                crate::frontend::with(|f| f.page_message(&text));
            } else if res == crate::console::RESOURCE {
                crate::console::from_page(&text);
            } else if res == crate::pausemouse::RESOURCE {
                crate::pausemouse::from_page(&text);
            } else if let Some((name, data, id)) = page_call(&text)
                && !crate::page_call(res, name, data, id)
            {
                // No scripts to answer: the page's call must not hang.
                send(Command::Message {
                    resource: res.to_owned(),
                    json: format!("{{\"__nuiReply\":{id},\"data\":null}}"),
                });
            }
        });
        Mutex::new(am_nui::start(data_dir, serve, Arc::new(crate::game_window), inbox).ok())
    });
    match cell.lock() {
        Ok(n) if n.is_some() => Ok(()),
        _ => Err("the UI overlay is off or could not start (WebView2 runtime missing?)".into()),
    }
}

/// Sends a command to the overlay; false when there is none.
pub fn send(c: Command) -> bool {
    let Some(cell) = NUI.get() else { return false };
    let Ok(mut n) = cell.lock() else { return false };
    match n.as_ref() {
        Some(nui) if nui.send(c) => true,
        Some(_) => {
            *n = None;
            false
        }
        None => false,
    }
}

/// Longest call a page may post (callback name, data and all).
const PAGE_CALL_MAX: usize = 64 * 1024;

/// A page's call to its scripts, as the page shim posts it:
/// `{"__nui": name, "id": n, "data": …}` → (name, data as JSON, id).
fn page_call(text: &str) -> Option<(String, String, u64)> {
    if text.len() > PAGE_CALL_MAX {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let name = v.get("__nui")?.as_str()?;
    if name.is_empty() || name.len() > 64 {
        return None;
    }
    let id = v.get("id")?.as_u64()?;
    let data = v.get("data").cloned().unwrap_or(serde_json::Value::Null);
    Some((name.to_owned(), data.to_string(), id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_calls_are_read_and_junk_ignored() {
        assert_eq!(
            page_call(r#"{"__nui":"send","id":3,"data":{"text":"hi"}}"#),
            Some(("send".into(), r#"{"text":"hi"}"#.into(), 3))
        );
        assert_eq!(
            page_call(r#"{"__nui":"close","id":4}"#),
            Some(("close".into(), "null".into(), 4))
        );
        assert_eq!(page_call("hello"), None);
        assert_eq!(page_call(r#"{"__nui":"","id":1}"#), None);
        assert_eq!(page_call(r#"{"__nui":"x","id":-1}"#), None);
    }
}
