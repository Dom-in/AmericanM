//! The loading screen: a page over the game from the moment the client
//! starts until the player is placed in the world, showing what is happening.
//!
//! Steps come from the launcher (the translation layer's own progress:
//! pipelines compiling, the graphics device; through the file named in
//! [`am_shared::loading::ENV`]) and from the client itself (boot states,
//! joining, downloads; [`step`]). A server replaces the built-in page with
//! a resource's `loadscreen` page ([`use_page`]).
//!
//! The page gets the whole state as one `message` event, again whenever it
//! changes and once a second (a page that was still loading misses none):
//!
//! ```js
//! window.addEventListener("message", (e) => {
//!   if (e.data.type !== "americanm:loading") return;
//!   // e.data.steps: [{ stage, text, t }] (t: seconds since the start)
//!   // e.data.elapsed: seconds since the start; e.data.done: the player
//!   // stands in the world (a resource's spawn point included)
//! });
//! ```

use std::sync::Mutex;
use std::time::{Duration, Instant};

use am_shared::loading::Step;

use crate::Log;

struct State {
    started: Option<Instant>,
    steps: Vec<(Step, f32)>,
    page: Option<(String, String)>,
    server: Option<String>,
    ready: bool,
    changed: bool,
    /// The page stays until a script shuts it ([`shutdown`]).
    manual: bool,
    /// A script asked for the page to close.
    shut: bool,
    /// Scripts' messages for the page (`SendLoadingScreenMessage`).
    to_page: Vec<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    started: None,
    steps: Vec::new(),
    page: None,
    server: None,
    ready: false,
    changed: false,
    manual: false,
    shut: false,
    to_page: Vec::new(),
});

/// How long the page stays after the world is ready (it may fade out).
const LINGER: Duration = Duration::from_millis(1500);
/// The longest the loading screen stays up, whatever happens.
const LONGEST: Duration = Duration::from_secs(600);
/// How long the page waits for the player to be placed after the world is
/// ready, at most (the spawn hold ends within a minute).
const PLACING_LONGEST: Duration = Duration::from_secs(75);
/// How long a page with a manual shutdown may stay after the player is
/// placed, at most (a script that never shuts it does not lock the game).
const MANUAL_LONGEST: Duration = Duration::from_secs(120);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.lock().ok().map(|mut s| f(&mut s))
}

/// Records a step of the client's own.
pub fn step(stage: &str, text: impl Into<String>) {
    let text = text.into();
    with(|s| {
        let t = s.started.map_or(0.0, |t| t.elapsed().as_secs_f32());
        // The same step twice in a row is shown once.
        if s.steps
            .last()
            .is_none_or(|(l, _)| l.stage != stage || l.text != text)
        {
            s.steps.push((Step::new(stage, text), t));
            s.changed = true;
        }
    });
}

/// The server being joined, shown on the page.
pub fn server(name: &str) {
    with(|s| {
        s.server = Some(name.to_owned());
        s.changed = true;
    });
}

/// Shows a resource's page instead of the built-in one; with `manual` it
/// stays after the player is placed, until a script calls [`shutdown`].
pub fn use_page(resource: &str, path: &str, manual: bool) {
    with(|s| {
        s.page = Some((resource.to_owned(), path.to_owned()));
        s.manual = manual;
        s.changed = true;
    });
}

/// A script is done with the loading screen (`ShutdownLoadingScreenNui`).
/// It closes once the player is placed; before that it would show the
/// world still streaming in.
pub fn shutdown() {
    with(|s| {
        s.shut = true;
        s.changed = true;
    });
}

/// Most messages kept for the page between two sends.
const TO_PAGE_MAX: usize = 64;

/// A script's message for the loading page (`SendLoadingScreenMessage`):
/// false once the page is gone or too many wait.
pub fn send_to_page(json: String) -> bool {
    with(|s| {
        let open = s.started.is_some() && !CLOSED.load(std::sync::atomic::Ordering::Acquire);
        if !open || s.to_page.len() >= TO_PAGE_MAX {
            return false;
        }
        s.to_page.push(json);
        true
    })
    .unwrap_or(false)
}

/// The loading page was closed.
static CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the world was ready (the boot is over).
pub fn is_ready() -> bool {
    with(|s| s.ready).unwrap_or(false)
}

/// The world is ready: the page is told and closed shortly after.
pub fn world_ready() {
    with(|s| {
        if !s.ready {
            s.ready = true;
            s.changed = true;
        }
    });
}

pub(crate) fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn message(steps: &[(Step, f32)], server: Option<&str>, elapsed: f32, done: bool) -> String {
    let steps: Vec<String> = steps
        .iter()
        .map(|(s, t)| {
            format!(
                "{{\"stage\":{},\"text\":{},\"t\":{t:.1}}}",
                json_str(&s.stage),
                json_str(&s.text)
            )
        })
        .collect();
    format!(
        "{{\"type\":\"americanm:loading\",\"steps\":[{}],\"server\":{},\"elapsed\":{elapsed:.1},\"done\":{done}}}",
        steps.join(","),
        server.map_or("null".into(), json_str)
    )
}

/// New complete lines of the launcher's progress file since `offset`.
fn read_new(path: &std::path::Path, offset: &mut u64) -> Vec<Step> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(*offset)).is_err() || f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let Some(end) = buf.iter().rposition(|&b| b == b'\n') else {
        return Vec::new();
    };
    *offset += end as u64 + 1;
    String::from_utf8_lossy(&buf[..end])
        .lines()
        .filter_map(Step::decode)
        .collect()
}

/// Runs the loading screen until the world is ready; on its own thread.
pub fn run(log: &mut Log, data_dir: std::path::PathBuf, can_show: impl Fn() -> bool) {
    use am_nui::Command;
    let t0 = Instant::now();
    with(|s| s.started = Some(t0));
    let progress = std::env::var_os(am_shared::loading::ENV).map(std::path::PathBuf::from);
    let mut offset = 0;
    // The launcher's steps, timed when they arrive.
    let mut pull = || {
        let Some(p) = &progress else { return };
        for s in read_new(p, &mut offset) {
            let elapsed = t0.elapsed().as_secs_f32();
            with(|st| {
                st.steps.push((s, elapsed));
                st.changed = true;
            });
        }
    };
    // No window of ours before the title has made its own: one made during
    // its system init broke the title's window setup (it asserted, frame 0).
    // Steps found meanwhile are kept and shown once the page is up.
    // (A menu may hold the world for as long as the player likes: no limit.)
    while !can_show() {
        pull();
        if t0.elapsed() >= LONGEST && crate::boot::released() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Err(e) = crate::ui::start(data_dir) {
        log.line(&format!("loading screen off: {e}"));
        return;
    }
    let mut shown: Option<(String, String)> = None;
    let mut last_send = t0;
    let mut ready_at = None;
    let mut ready_seen: Option<Instant> = None;
    let mut placed_at: Option<Instant> = None;
    let shown_at = Instant::now();
    log.line("loading screen shown");
    loop {
        pull();
        let Some((page, steps, server, ready, changed, (manual, shut), to_page)) = with(|s| {
            let changed = std::mem::take(&mut s.changed);
            (
                s.page.clone(),
                s.steps.clone(),
                s.server.clone(),
                s.ready,
                changed,
                (s.manual, s.shut),
                std::mem::take(&mut s.to_page),
            )
        }) else {
            return;
        };
        let want = page.unwrap_or_else(|| (crate::ui::BUILTIN.into(), "loading/index.html".into()));
        if shown.as_ref() != Some(&want) {
            if let Some((res, _)) = shown.take() {
                crate::ui::send(Command::Close { resource: res });
            }
            if !crate::ui::send(Command::Open {
                resource: want.0.clone(),
                path: want.1.clone(),
            }) {
                log.line("loading screen: the overlay ended");
                return;
            }
            log.line(&format!("loading screen page: {}/{}", want.0, want.1));
            shown = Some(want.clone());
        }
        // Up until the player stands where they spawn (FiveM keeps its
        // loading screen until then too): the page is told it is done then.
        if ready && ready_seen.is_none() {
            ready_seen = Some(Instant::now());
        }
        let placed =
            !crate::boot::placing() || ready_seen.is_some_and(|t| t.elapsed() >= PLACING_LONGEST);
        if ready && placed && placed_at.is_none() {
            placed_at = Some(Instant::now());
        }
        // A page with a manual shutdown waits for its script (a while).
        let released = !manual || shut || placed_at.is_some_and(|t| t.elapsed() >= MANUAL_LONGEST);
        let mut done_now = false;
        if ready && ready_at.is_none() {
            if placed && released {
                ready_at = Some(Instant::now());
                done_now = true;
            } else if !placed {
                step("spawn", "Placing you in the world");
            }
        }
        for json in to_page {
            crate::ui::send(Command::Message {
                resource: want.0.clone(),
                json,
            });
        }
        if changed || done_now || last_send.elapsed() >= Duration::from_secs(1) {
            last_send = Instant::now();
            crate::ui::send(Command::Message {
                resource: want.0.clone(),
                json: message(
                    &steps,
                    server.as_deref(),
                    t0.elapsed().as_secs_f32(),
                    ready_at.is_some(),
                ),
            });
        }
        if ready_at.is_some_and(|t| t.elapsed() >= LINGER) || shown_at.elapsed() >= LONGEST {
            crate::ui::send(Command::Close { resource: want.0 });
            CLOSED.store(true, std::sync::atomic::Ordering::Release);
            log.line(&format!(
                "loading screen closed after {:.1} s",
                t0.elapsed().as_secs_f32()
            ));
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_is_json_with_escaped_text() {
        let m = message(
            &[(Step::new("game", "say \"hi\"\n"), 1.25)],
            None,
            2.0,
            false,
        );
        assert_eq!(
            m,
            r#"{"type":"americanm:loading","steps":[{"stage":"game","text":"say \"hi\"\u000a","t":1.2}],"server":null,"elapsed":2.0,"done":false}"#
        );
    }

    #[test]
    fn reads_only_whole_new_lines() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("loading.txt");
        std::fs::write(&p, "game\tA\npipelines\tB\npart").unwrap();
        let mut off = 0;
        let s = read_new(&p, &mut off);
        assert_eq!(s, vec![Step::new("game", "A"), Step::new("pipelines", "B")]);
        assert!(read_new(&p, &mut off).is_empty());
        std::fs::write(&p, "game\tA\npipelines\tB\npartial\tC\n").unwrap();
        assert_eq!(read_new(&p, &mut off), vec![Step::new("partial", "C")]);
    }
}
