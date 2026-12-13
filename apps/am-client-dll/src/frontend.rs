//! The main menu and what it knows: servers (history, favorites, ones
//! typed in), the player's name, what the connection is doing, and a
//! popup when a session ends. The menu page (`ui/menu/index.html`) shows
//! this state and sends back what the player picked ([`Request`]).
//!
//! Saved in `<home>/menu.json`. Platform-free; the DLL's session loop
//! drives it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::loading::json_str;

pub const RESOURCE: &str = "americanm-menu";
pub const PAGE: &str = "menu/index.html";
/// History entries kept.
const HISTORY: usize = 20;
/// A server on this PC, listed until one is joined.
pub const LOCAL: &str = "127.0.0.1:30199";

/// What the player asked for on the page or in the console.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Connect(String),
    Disconnect,
    Quit,
    Refresh,
    Favorite(String, bool),
    Forget(String),
    Name(String),
    DismissPopup,
}

/// What a server answered when asked (or that it didn't).
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub name: String,
    pub description: String,
    pub players: u16,
    pub max: u16,
    pub locked: bool,
    pub ping_ms: u32,
    /// `SetGameType` / `SetMapName` of the server's scripts ("" if unset).
    pub game_type: String,
    pub map_name: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Entry {
    addr: String,
    /// Its name when last seen.
    name: String,
    /// Seconds since 1970 it was last joined (0: never).
    last: u64,
}

static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(text: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(text);
    }
}

/// What happened to the menu since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

fn screen_name(s: &Screen) -> &'static str {
    match s {
        Screen::Hidden => "hidden",
        Screen::Menu => "menu",
        Screen::Connecting { .. } => "connecting",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    /// Nothing shown (playing).
    Hidden,
    Menu,
    Connecting {
        server: String,
        step: String,
        /// Files done and to do, while downloading.
        files: Option<(u32, u32)>,
    },
}

#[derive(Debug)]
pub struct Front {
    path: Option<PathBuf>,
    name: String,
    favorites: Vec<String>,
    history: Vec<Entry>,
    /// Latest answers, by address (`None`: did not answer).
    answers: Vec<(String, Option<Answer>)>,
    /// Servers found on the local network at the last search.
    lan: Vec<String>,
    /// Servers the master list gave (`AMERICANM_MASTER`).
    public: Vec<String>,
    pub screen: Screen,
    popup: Option<(String, String)>,
    requests: VecDeque<Request>,
    /// Something the page shows changed since the last message.
    pub changed: bool,
}

impl Default for Front {
    fn default() -> Self {
        Self {
            path: None,
            name: String::new(),
            favorites: Vec::new(),
            history: Vec::new(),
            answers: Vec::new(),
            lan: Vec::new(),
            public: Vec::new(),
            screen: Screen::Hidden,
            popup: None,
            requests: VecDeque::new(),
            changed: true,
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Front {
    /// Loads `path` (missing or broken: a fresh menu).
    pub fn load(path: PathBuf) -> Self {
        let mut f = Front {
            path: Some(path.clone()),
            ..Default::default()
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return f;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return f;
        };
        f.name = v["name"].as_str().unwrap_or_default().to_owned();
        f.favorites = v["favorites"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        f.history = v["history"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        Some(Entry {
                            addr: e["addr"].as_str()?.to_owned(),
                            name: e["name"].as_str().unwrap_or_default().to_owned(),
                            last: e["last"].as_u64().unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        f
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let history: Vec<serde_json::Value> = self
            .history
            .iter()
            .map(|e| serde_json::json!({ "addr": e.addr, "name": e.name, "last": e.last }))
            .collect();
        let v = serde_json::json!({
            "name": self.name,
            "favorites": self.favorites,
            "history": history,
        });
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&v).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// The name to join with: the menu's, else `fallback` (the launcher's).
    pub fn name_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.name.trim().is_empty() {
            fallback
        } else {
            self.name.trim()
        }
    }

    /// The servers a LAN search found (replacing the last search's);
    /// whether that changed the list.
    pub fn found_on_lan(&mut self, addrs: Vec<String>) -> bool {
        if self.lan == addrs {
            return false;
        }
        self.lan = addrs;
        self.changed = true;
        true
    }

    /// Replaces the servers from the master list; true if they changed.
    pub fn found_public(&mut self, addrs: Vec<String>) -> bool {
        if self.public == addrs {
            return false;
        }
        self.public = addrs;
        self.changed = true;
        true
    }

    /// Every address the menu lists: favorites, history, this PC's, then
    /// the ones found on the local network.
    pub fn addresses(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let all = self
            .favorites
            .iter()
            .chain(self.history.iter().map(|e| &e.addr))
            .chain(std::iter::once(&LOCAL.to_owned()))
            .chain(self.lan.iter())
            .chain(self.public.iter())
            .cloned()
            .collect::<Vec<_>>();
        for a in all {
            if !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }

    /// Handles a page's message (JSON `{"op": ...}`); bad ones are ignored.
    pub fn page_message(&mut self, text: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        let addr = || {
            v["addr"]
                .as_str()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        let r = match v["op"].as_str().unwrap_or_default() {
            "connect" => addr().map(Request::Connect),
            "disconnect" => Some(Request::Disconnect),
            "quit" => Some(Request::Quit),
            "refresh" => Some(Request::Refresh),
            "favorite" => addr().map(|a| Request::Favorite(a, v["on"].as_bool().unwrap_or(true))),
            "forget" => addr().map(Request::Forget),
            "name" => v["name"].as_str().map(|n| Request::Name(n.to_owned())),
            "dismiss" => Some(Request::DismissPopup),
            // A page that just loaded wants the whole state.
            "seen" => {
                note(format!(
                    "page shows {}",
                    v["screen"].as_str().unwrap_or("?")
                ));
                None
            }
            "error" => {
                note(format!("page error: {}", v["text"].as_str().unwrap_or("?")));
                None
            }
            "ready" => {
                note("menu page loaded".into());
                self.changed = true;
                None
            }
            _ => None,
        };
        if let Some(r) = r {
            self.request(r);
        }
    }

    /// Queues a request; the menu's own (name, favorites) are done at once.
    pub fn request(&mut self, r: Request) {
        match r {
            Request::Favorite(addr, on) => {
                self.favorites.retain(|a| *a != addr);
                if on {
                    self.favorites.insert(0, addr);
                }
                self.save();
                self.changed = true;
            }
            Request::Forget(addr) => {
                self.favorites.retain(|a| *a != addr);
                self.history.retain(|e| e.addr != addr);
                self.answers.retain(|(a, _)| *a != addr);
                self.save();
                self.changed = true;
            }
            Request::Name(n) => {
                let n: String = n.trim().chars().take(32).collect();
                if n.chars().count() >= 2 || n.is_empty() {
                    self.name = n;
                    self.save();
                }
                self.changed = true;
            }
            Request::DismissPopup => {
                self.popup = None;
                self.changed = true;
            }
            other => self.requests.push_back(other),
        }
    }

    pub fn next_request(&mut self) -> Option<Request> {
        self.requests.pop_front()
    }

    pub fn answered(&mut self, addr: &str, a: Option<Answer>) {
        if let Some(a) = &a
            && let Some(e) = self.history.iter_mut().find(|e| e.addr == addr)
            && e.name != a.name
        {
            e.name = a.name.clone();
            self.save();
        }
        match self.answers.iter_mut().find(|(x, _)| x == addr) {
            Some(slot) => slot.1 = a,
            None => self.answers.push((addr.to_owned(), a)),
        }
        self.changed = true;
    }

    /// A server was joined: first in the history.
    pub fn joined(&mut self, addr: &str, name: &str) {
        self.history.retain(|e| e.addr != addr);
        self.history.insert(
            0,
            Entry {
                addr: addr.to_owned(),
                name: name.to_owned(),
                last: now(),
            },
        );
        self.history.truncate(HISTORY);
        self.save();
        self.changed = true;
    }

    pub fn show(&mut self, screen: Screen) {
        if self.screen != screen {
            if std::mem::discriminant(&self.screen) != std::mem::discriminant(&screen) {
                note(format!("screen: {}", screen_name(&screen)));
            }
            self.screen = screen;
            self.changed = true;
        }
    }

    pub fn popup(&mut self, title: &str, text: &str) {
        self.popup = Some((title.to_owned(), text.to_owned()));
        self.changed = true;
    }

    /// The page's message.
    pub fn message(&self, version: &str) -> String {
        let favorite = |a: &str| self.favorites.iter().any(|f| f == a);
        let rows: Vec<String> = self
            .addresses()
            .iter()
            .map(|addr| {
                let seen = self.history.iter().find(|e| e.addr == *addr);
                let answer = self.answers.iter().find(|(a, _)| a == addr);
                let mut row = format!(
                    "{{\"addr\":{},\"favorite\":{},\"last\":{},\"local\":{},\"lan\":{},\"public\":{}",
                    json_str(addr),
                    favorite(addr),
                    seen.map_or(0, |e| e.last),
                    addr == LOCAL,
                    self.lan.contains(addr),
                    self.public.contains(addr)
                );
                match answer {
                    Some((_, Some(a))) => row += &format!(
                        ",\"online\":true,\"name\":{},\"description\":{},\"gametype\":{},\"mapname\":{},\"players\":{},\"max\":{},\"locked\":{},\"ping\":{}}}",
                        json_str(&a.name),
                        json_str(&a.description),
                        json_str(&a.game_type),
                        json_str(&a.map_name),
                        a.players,
                        a.max,
                        a.locked,
                        a.ping_ms
                    ),
                    Some((_, None)) => row += &format!(
                        ",\"online\":false,\"name\":{}}}",
                        json_str(seen.map_or("", |e| e.name.as_str()))
                    ),
                    None => row += &format!(
                        ",\"online\":null,\"name\":{}}}",
                        json_str(seen.map_or("", |e| e.name.as_str()))
                    ),
                }
                row
            })
            .collect();
        let screen = match &self.screen {
            Screen::Hidden => "\"hidden\"".to_owned(),
            Screen::Menu => "\"menu\"".to_owned(),
            Screen::Connecting { .. } => "\"connecting\"".to_owned(),
        };
        let connecting = match &self.screen {
            Screen::Connecting {
                server,
                step,
                files,
            } => format!(
                "{{\"server\":{},\"step\":{},\"done\":{},\"total\":{}}}",
                json_str(server),
                json_str(step),
                files.map_or(0, |f| f.0),
                files.map_or(0, |f| f.1)
            ),
            _ => "null".into(),
        };
        let popup = self.popup.as_ref().map_or("null".into(), |(t, x)| {
            format!("{{\"title\":{},\"text\":{}}}", json_str(t), json_str(x))
        });
        format!(
            "{{\"type\":\"americanm:menu\",\"screen\":{screen},\"name\":{},\"version\":{},\"servers\":[{}],\"connecting\":{connecting},\"popup\":{popup}}}",
            json_str(&self.name),
            json_str(version),
            rows.join(",")
        )
    }
}

static FRONT: Mutex<Option<Front>> = Mutex::new(None);

/// The menu's state (loaded from `<AMERICANM_HOME>/menu.json` first).
pub fn with<R>(f: impl FnOnce(&mut Front) -> R) -> R {
    let mut g = FRONT.lock().unwrap_or_else(|e| e.into_inner());
    let front = g.get_or_insert_with(|| match std::env::var_os("AMERICANM_HOME") {
        Some(h) => Front::load(PathBuf::from(h).join("menu.json")),
        None => Front::default(),
    });
    f(front)
}

/// Why a session ended, as the popup says it.
pub fn ended_popup(reason: &End) -> Option<(&'static str, String)> {
    match reason {
        End::Left => None,
        End::Kicked(r) => Some(("Disconnected", format!("You were kicked: {r}"))),
        End::Closed => Some(("Disconnected", "The server closed the connection.".into())),
        End::Lost => Some(("Connection lost", "The server stopped responding.".into())),
        End::Failed(e) => Some(("Couldn't connect", e.clone())),
    }
}

pub use crate::SessionEnd as End;

/// Whether a session is up (the console sends server commands only then).
pub static CONNECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A server is being joined (connecting, downloading, loading): server
/// commands typed now wait for the session.
pub static JOINING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Server commands typed in the console, for the session to send.
pub static SERVER_COMMANDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Asks every listed server how it is, on a thread of its own; answers
/// land in the menu as they come.
pub fn refresh() {
    let _ = std::thread::Builder::new()
        .name("americanm-query".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async {
                // Servers on the local network first (half a second), so
                // they are asked along with the rest.
                let lan = am_net::lan::discover(
                    &am_net::lan::default_targets(),
                    std::time::Duration::from_millis(500),
                )
                .await;
                let lan: Vec<String> = lan.iter().map(ToString::to_string).collect();
                if with(|f| f.found_on_lan(lan.clone())) {
                    note(format!("LAN search found: {}", lan.join(", ")));
                }
                // Then the public list, if the launcher set one.
                if let Ok(master) = std::env::var("AMERICANM_MASTER") {
                    let got = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        am_net::master::list(&master),
                    )
                    .await;
                    match got {
                        Ok(Ok(list)) => {
                            let list: Vec<String> = list.iter().map(ToString::to_string).collect();
                            if with(|f| f.found_public(list.clone())) {
                                note(format!("master list {master}: {} server(s)", list.len()));
                            }
                        }
                        Ok(Err(e)) => note(format!("master list {master}: {e}")),
                        Err(_) => note(format!("master list {master}: no answer")),
                    }
                }
                let addrs = with(|f| f.addresses());
                let mut tasks = Vec::new();
                for addr in addrs {
                    tasks.push(tokio::spawn(async move {
                        let answer = query(&addr).await;
                        with(|f| f.answered(&addr, answer));
                    }));
                }
                for t in tasks {
                    let _ = t.await;
                }
            });
        });
}

async fn query(addr: &str) -> Option<Answer> {
    use std::net::ToSocketAddrs;
    let sa = addr.to_socket_addrs().ok()?.next()?;
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        am_client_core::query(sa, None),
    )
    .await
    .ok()?
    .ok()?;
    let (info, _, rtt) = r;
    Some(Answer {
        name: info.name,
        description: info.description,
        players: info.players,
        max: info.max_players,
        locked: info.locked,
        ping_ms: rtt.as_millis().min(9999) as u32,
        game_type: info.game_type,
        map_name: info.map_name,
    })
}

/// Carries out a line typed in the console.
fn console_line(line: &str) {
    use crate::console::{Command, Kind, push};
    push(Kind::Input, line);
    match crate::console::parse(line) {
        Command::Nothing => {}
        Command::Connect(a) => with(|f| f.request(Request::Connect(a))),
        Command::Disconnect => with(|f| f.request(Request::Disconnect)),
        Command::Quit => with(|f| f.request(Request::Quit)),
        Command::Clear => crate::console::clear(),
        Command::Help => push(Kind::Reply, crate::console::HELP),
        Command::Server(l) => {
            let joining = JOINING.load(std::sync::atomic::Ordering::Relaxed);
            if CONNECTED.load(std::sync::atomic::Ordering::Relaxed) || joining {
                if joining {
                    push(Kind::Reply, "joining the server: this runs once you are in");
                }
                if let Ok(mut q) = SERVER_COMMANDS.lock() {
                    q.push(l);
                }
            } else {
                push(Kind::Reply, "not connected: `connect <address>` first");
            }
        }
    }
}

pub fn in_front() -> bool {
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: queries only.
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

fn f8_down() -> bool {
    key_down(0x77)
}

fn key_down(vk: u8) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: reads key state only.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

/// The menu and console pages, kept in step with their state, and the
/// F8 key; on its own thread once the overlay runs. Never ends.
pub fn ui_loop(data_dir: PathBuf, version: &'static str) {
    use am_nui::Command as C;
    use std::time::{Duration, Instant};
    if let Err(e) = crate::ui::start(data_dir) {
        note(format!("overlay did not start: {e}"));
        return;
    }
    // The game's mouse camera needs raw mouse input on the game's window.
    let raw: Vec<String> = am_nui::raw_input_targets()
        .iter()
        .map(|(page, usage, hwnd)| format!("{page:x}/{usage:x} -> {hwnd:#x}"))
        .collect();
    note(format!(
        "raw input: {} (game window {:#x})",
        raw.join(", "),
        crate::game_window().unwrap_or(0)
    ));
    let mut menu_open = false;
    let mut console_open = false;
    let mut console_page = false;
    let mut f8_held = false;
    let mut focus: Option<Option<String>> = None;
    let (mut voice_page, mut voice_last) = (false, String::new());
    let mut last_menu = Instant::now();
    let mut pause_page = false;
    let mut pause_rows = 0;
    let mut pause_told = Instant::now();
    loop {
        let t = Instant::now();
        // F8 (only while the game is in front: it is read for the whole desktop).
        let f8 = in_front() && f8_down();
        if f8 && !f8_held {
            console_open = !console_open;
            if !console_page {
                crate::ui::send(C::Open {
                    resource: crate::console::RESOURCE.into(),
                    path: crate::console::PAGE.into(),
                });
                console_page = true;
            }
            if let Some(m) = crate::console::message(console_open, true) {
                crate::ui::send(C::Message {
                    resource: crate::console::RESOURCE.into(),
                    json: m,
                });
            }
        }
        f8_held = f8;
        while let Some(line) = crate::console::next_typed() {
            console_line(&line);
        }
        if console_page {
            let all = crate::console::take_wants_all();
            if let Some(m) = crate::console::message(console_open, all) {
                crate::ui::send(C::Message {
                    resource: crate::console::RESOURCE.into(),
                    json: m,
                });
            }
        }
        // The menu page: open while there is something to show.
        let (shown, msg) = with(|f| {
            let shown = f.screen != Screen::Hidden;
            let due = f.changed || last_menu.elapsed() >= Duration::from_secs(1);
            let msg = (shown && due).then(|| {
                f.changed = false;
                f.message(version)
            });
            (shown, msg)
        });
        if shown != menu_open {
            menu_open = shown;
            note(format!(
                "menu page {}",
                if shown { "opened" } else { "closed" }
            ));
            if shown {
                crate::ui::send(C::Open {
                    resource: RESOURCE.into(),
                    path: PAGE.into(),
                });
                with(|f| f.changed = true);
            } else {
                crate::ui::send(C::Close {
                    resource: RESOURCE.into(),
                });
            }
        }
        if let Some(m) = msg {
            last_menu = Instant::now();
            crate::ui::send(C::Message {
                resource: RESOURCE.into(),
                json: m,
            });
        }
        // Who has the keyboard and mouse: the console, the menu or the game.
        // A resource's page that asked for them (`SetNuiFocus`) comes last.
        // The game's pause menu: a see-through page brings the mouse
        // pointer; the keys stay with the game's menu.
        let pause = crate::pausemouse::open() && !console_open && !menu_open;
        if pause != pause_page {
            pause_page = pause;
            if pause {
                crate::ui::send(C::Open {
                    resource: crate::pausemouse::RESOURCE.into(),
                    path: crate::pausemouse::PAGE.into(),
                });
            } else {
                crate::ui::send(C::Close {
                    resource: crate::pausemouse::RESOURCE.into(),
                });
            }
        }
        // The page's rows: how many entries the menu has now, told again
        // each second (the page may still be loading the first time).
        let rows = crate::pausemouse::rows();
        if pause && (rows != pause_rows || pause_told.elapsed() > Duration::from_secs(1)) {
            pause_rows = rows;
            pause_told = Instant::now();
            crate::ui::send(C::Message {
                resource: crate::pausemouse::RESOURCE.into(),
                json: crate::pausemouse::page_message(rows),
            });
        }
        let want = if console_open {
            Some(crate::console::RESOURCE.to_owned())
        } else if menu_open {
            Some(RESOURCE.to_owned())
        } else if pause {
            Some(crate::pausemouse::RESOURCE.to_owned())
        } else {
            SCRIPT_FOCUS.lock().ok().and_then(|f| f.clone())
        };
        // Resources' keys, while the game has the keyboard.
        let playing =
            want.is_none() && in_front() && CONNECTED.load(std::sync::atomic::Ordering::Relaxed);
        let lines = KEY_MAPS
            .lock()
            .map(|mut k| k.step(playing, key_down))
            .unwrap_or_default();
        if !lines.is_empty()
            && let Ok(mut q) = SERVER_COMMANDS.lock()
        {
            q.extend(lines);
        }
        crate::voice::ui_step(&mut voice_page, &mut voice_last);
        if focus.as_ref() != Some(&want) {
            crate::input::set_page_has_keys(
                want.as_deref()
                    .is_some_and(|w| w != crate::pausemouse::RESOURCE),
            );
            crate::ui::send(C::Focus {
                resource: want.clone(),
            });
            focus = Some(want);
        }
        std::thread::sleep(Duration::from_millis(33).saturating_sub(t.elapsed()));
    }
}

/// The resource page that asked for the keyboard and mouse.
static SCRIPT_FOCUS: Mutex<Option<String>> = Mutex::new(None);

/// Keys that run resources' commands (`RegisterKeyMapping`).
#[derive(Default)]
pub struct KeyMaps {
    maps: Vec<KeyMap>,
    /// The player's own keys for commands (`keymaps.txt`): `None` is no
    /// key. They win over the keys resources ask for.
    own: Vec<(String, Option<u8>)>,
}

struct KeyMap {
    resource: String,
    command: String,
    description: String,
    /// The key the resource asked for.
    asked: u8,
    vk: Option<u8>,
    held: bool,
}

/// A resource's key as the settings show it.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyMapRow {
    pub command: String,
    pub description: String,
    pub vk: Option<u8>,
}

/// At most this many mappings, for all resources together.
const KEY_MAPS_MAX: usize = 256;

impl KeyMaps {
    /// Maps `key` (a `keybinds.txt` key name, such as `T` or `F5`) to
    /// `command`, unless the player chose another; a command mapped again
    /// moves to the new key. False for an unknown key.
    pub fn add(&mut self, resource: &str, command: &str, description: &str, key: &str) -> bool {
        let Some(asked) = crate::input::key_code(key) else {
            return false;
        };
        self.maps.retain(|m| m.command != command);
        if self.maps.len() >= KEY_MAPS_MAX {
            return false;
        }
        let vk = self.own_key(command).unwrap_or(Some(asked));
        self.maps.push(KeyMap {
            resource: resource.to_owned(),
            command: command.to_owned(),
            description: description.to_owned(),
            asked,
            vk,
            held: false,
        });
        true
    }

    fn own_key(&self, command: &str) -> Option<Option<u8>> {
        self.own.iter().find(|(c, _)| c == command).map(|(_, k)| *k)
    }

    pub fn remove_resource(&mut self, resource: &str) {
        self.maps.retain(|m| m.resource != resource);
    }

    /// The mappings, in the order they came.
    pub fn rows(&self) -> Vec<KeyMapRow> {
        self.maps
            .iter()
            .map(|m| KeyMapRow {
                command: m.command.clone(),
                description: m.description.clone(),
                vk: m.vk,
            })
            .collect()
    }

    /// The player's keys, from a `keymaps.txt` (`command = Key`, `-` for
    /// none; `#` comments).
    pub fn load_own(&mut self, text: &str) {
        self.own = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| {
                let (c, k) = l.split_once('=')?;
                let (c, k) = (c.trim(), k.trim());
                let k = if k == "-" {
                    None
                } else {
                    Some(crate::input::key_code(k)?)
                };
                (!c.is_empty()).then(|| (c.to_owned(), k))
            })
            .collect();
        for m in &mut self.maps {
            m.vk = self
                .own
                .iter()
                .find(|(c, _)| *c == m.command)
                .map_or(Some(m.asked), |(_, k)| *k);
        }
    }

    /// The player's keys as a `keymaps.txt`.
    pub fn own_text(&self) -> String {
        let mut s = String::from(
            "# Your keys for servers' commands (RegisterKeyMapping): command = Key, - for none.\n",
        );
        for (c, k) in &self.own {
            let k = k.map_or_else(|| "-".to_owned(), crate::input::key_name);
            s.push_str(&format!("{c} = {k}\n"));
        }
        s
    }

    /// The player's key for `command` (`None`: no key).
    pub fn set_own(&mut self, command: &str, vk: Option<u8>) {
        match self.own.iter_mut().find(|(c, _)| c == command) {
            Some(o) => o.1 = vk,
            None => self.own.push((command.to_owned(), vk)),
        }
        for m in self.maps.iter_mut().filter(|m| m.command == command) {
            m.vk = vk;
        }
    }

    /// The command lines the keys run now: a key going down runs its
    /// command, and a `+name` command runs `-name` when its key comes up.
    /// Keys are read only while `playing` (no page or menu has them); a
    /// held key is let go when that ends.
    pub fn step(&mut self, playing: bool, down: impl Fn(u8) -> bool) -> Vec<String> {
        let mut lines = Vec::new();
        for m in &mut self.maps {
            let now = playing && m.vk.is_some_and(&down);
            if now && !m.held {
                lines.push(m.command.clone());
            } else if !now
                && m.held
                && let Some(rest) = m.command.strip_prefix('+')
            {
                lines.push(format!("-{rest}"));
            }
            m.held = now;
        }
        lines
    }
}

pub static KEY_MAPS: Mutex<KeyMaps> = Mutex::new(KeyMaps {
    maps: Vec::new(),
    own: Vec::new(),
});

/// `SetNuiFocus` of `resource`: on takes them for its page; off gives them
/// back if that page has them.
pub fn set_script_focus(resource: &str, on: bool) {
    if let Ok(mut f) = SCRIPT_FOCUS.lock() {
        if on {
            *f = Some(resource.to_owned());
        } else if f.as_deref() == Some(resource) {
            *f = None;
        }
    }
}

/// Where the menu's background pictures are: `<home>/backgrounds`, filled
/// by the player (nothing ships there). The page picks one at random.
const BACKGROUNDS: &str = "backgrounds";
/// Under our pages' folders (the menu, the built-in loading screen):
/// `bg/list.json` and `bg/<file>`.
const BG_PREFIXES: [&str; 2] = ["menu/bg/", "loading/bg/"];

fn is_picture(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".webp"]
        .iter()
        .any(|e| lower.ends_with(e))
        && !name.contains(['/', '\\', ':'])
        && !name.starts_with('.')
}

/// The pictures in `dir`, sorted.
fn pictures(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_picture(n))
        .collect();
    v.sort();
    v
}

/// A file of the menu's own besides the page: the background list or one
/// background picture, from `home`.
fn background_file(home: &std::path::Path, path: &str) -> Option<Vec<u8>> {
    let rest = BG_PREFIXES.iter().find_map(|p| path.strip_prefix(p))?;
    let dir = home.join(BACKGROUNDS);
    if rest == "list.json" {
        let names: Vec<String> = pictures(&dir).iter().map(|n| json_str(n)).collect();
        return Some(format!("[{}]", names.join(",")).into_bytes());
    }
    is_picture(rest).then(|| std::fs::read(dir.join(rest)).ok())?
}

/// What our pages' resources serve besides the pages (see
/// [`background_file`]).
pub fn menu_file(path: &str) -> Option<Vec<u8>> {
    let home = PathBuf::from(std::env::var_os("AMERICANM_HOME")?);
    background_file(&home, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_keys_run_commands_on_press_and_plus_commands_on_release() {
        let mut k = KeyMaps::default();
        assert!(k.add("chat", "openchat", "Open the chat", "t"));
        assert!(k.add("radio", "+talk", "", "N"));
        assert!(!k.add("x", "y", "", "NotAKey"));
        let t = |v: u8| v == b'T';
        let n = |v: u8| v == b'N';
        assert_eq!(k.step(true, t), ["openchat"]);
        assert!(k.step(true, t).is_empty(), "held: once");
        assert_eq!(k.step(true, n), ["+talk"]);
        assert_eq!(k.step(true, |_| false), ["-talk"]);
        // Typing into a page does not run them.
        assert!(k.step(false, t).is_empty());
        // A command mapped again moves; a stopped resource's keys go.
        assert!(k.add("chat", "openchat", "", "Y"));
        assert!(k.step(true, t).is_empty());
        k.remove_resource("chat");
        assert!(k.step(true, |v| v == b'Y').is_empty());
    }

    #[test]
    fn backgrounds_are_listed_and_served_only_from_their_folder() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(BACKGROUNDS);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("b.JPG"), b"jpg").unwrap();
        std::fs::write(dir.join("a.png"), b"png").unwrap();
        std::fs::write(dir.join("notes.txt"), b"no").unwrap();
        std::fs::write(home.path().join("secret.png"), b"no").unwrap();
        let get = |p: &str| background_file(home.path(), p);
        assert_eq!(get("menu/bg/list.json").unwrap(), br#"["a.png","b.JPG"]"#);
        assert_eq!(get("menu/bg/a.png").unwrap(), b"png");
        assert_eq!(get("loading/bg/a.png").unwrap(), b"png");
        assert_eq!(get("menu/bg/notes.txt"), None);
        assert_eq!(get("menu/bg/../secret.png"), None);
        assert_eq!(get("menu/bg/..\\secret.png"), None);
        assert_eq!(get("menu/bg/missing.png"), None);
        assert_eq!(get("menu/index.html"), None);
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            background_file(empty.path(), "menu/bg/list.json").unwrap(),
            b"[]"
        );
    }

    #[test]
    fn history_favorites_and_name_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("menu.json");
        let mut f = Front::load(path.clone());
        f.page_message(r#"{"op":"name","name":"  Dom  "}"#);
        f.joined("10.0.0.5:30199", "Party");
        f.joined("1.2.3.4:30199", "Race");
        f.joined("10.0.0.5:30199", "Party");
        f.page_message(r#"{"op":"favorite","addr":"1.2.3.4:30199","on":true}"#);
        let f = Front::load(path);
        assert_eq!(f.name_or("Player"), "Dom");
        assert_eq!(f.addresses(), ["1.2.3.4:30199", "10.0.0.5:30199", LOCAL]);
        assert_eq!(f.history[0].name, "Party");
    }

    #[test]
    fn page_requests_are_queued_or_done() {
        let mut f = Front::default();
        f.page_message(r#"{"op":"connect","addr":" 127.0.0.1:30199 "}"#);
        f.page_message(r#"{"op":"connect"}"#);
        f.page_message("not json");
        f.page_message(r#"{"op":"refresh"}"#);
        f.page_message(r#"{"op":"name","name":"x"}"#);
        assert_eq!(f.next_request(), Some(Request::Connect(LOCAL.into())));
        assert_eq!(f.next_request(), Some(Request::Refresh));
        assert_eq!(f.next_request(), None);
        // One letter is too short a name.
        assert_eq!(f.name_or("Player"), "Player");
    }

    #[test]
    fn lan_servers_are_listed_once_and_marked() {
        let mut f = Front {
            changed: false,
            ..Default::default()
        };
        f.found_on_lan(vec!["192.168.1.20:30199".into(), LOCAL.into()]);
        assert!(f.changed);
        assert_eq!(f.addresses(), [LOCAL, "192.168.1.20:30199"]);
        let m = f.message("1");
        assert!(
            m.contains(
                r#""addr":"192.168.1.20:30199","favorite":false,"last":0,"local":false,"lan":true"#
            ),
            "{m}"
        );
        // The same search again changes nothing.
        f.changed = false;
        f.found_on_lan(vec!["192.168.1.20:30199".into(), LOCAL.into()]);
        assert!(!f.changed);
    }

    #[test]
    fn public_servers_are_listed_once_and_marked() {
        let mut f = Front {
            changed: false,
            ..Default::default()
        };
        assert!(f.found_public(vec!["203.0.113.5:30120".into(), LOCAL.into()]));
        assert_eq!(f.addresses(), [LOCAL, "203.0.113.5:30120"]);
        let m = f.message("1");
        assert!(
            m.contains(r#""addr":"203.0.113.5:30120","favorite":false,"last":0,"local":false,"lan":false,"public":true"#),
            "{m}"
        );
        assert!(!f.found_public(vec!["203.0.113.5:30120".into(), LOCAL.into()]));
    }

    #[test]
    fn message_lists_servers_and_popup() {
        let mut f = Front::default();
        f.answered(
            LOCAL,
            Some(Answer {
                name: "Mine \"1\"".into(),
                description: String::new(),
                players: 1,
                max: 32,
                locked: false,
                ping_ms: 3,
                game_type: "Freeroam".into(),
                map_name: String::new(),
            }),
        );
        f.answered("9.9.9.9:1", None);
        f.show(Screen::Menu);
        f.popup("Connection lost", "The server stopped responding.");
        let m = f.message("0.1.0");
        let v: serde_json::Value = serde_json::from_str(&m).unwrap();
        assert_eq!(v["screen"], "menu");
        assert_eq!(v["servers"][0]["name"], "Mine \"1\"");
        assert_eq!(v["servers"][0]["online"], true);
        assert_eq!(v["servers"][0]["gametype"], "Freeroam");
        assert_eq!(v["servers"][0]["mapname"], "");
        assert_eq!(v["popup"]["text"], "The server stopped responding.");
        f.request(Request::DismissPopup);
        let v: serde_json::Value = serde_json::from_str(&f.message("0.1.0")).unwrap();
        assert!(v["popup"].is_null());
    }

    #[test]
    fn popups_say_why() {
        assert!(ended_popup(&End::Left).is_none());
        assert_eq!(
            ended_popup(&End::Lost).unwrap().1,
            "The server stopped responding."
        );
    }
}
