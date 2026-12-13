//! Runs the client side of the server's resources: one sandboxed Lua state
//! per resource (`am-client-script`), fed from the content-addressed
//! resource cache, and turns what scripts ask for into [`Effect`]s the
//! session carries out (UI messages, server events, log lines).
//!
//! Platform-free so it can be tested without the game; the DLL owns the
//! thread, the overlay and the connection.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use am_client_script::SharedStore;
use am_client_script::{ClientScript, GameView, Output};
use am_protocol::{ClientResource, Value};

/// Something the host must do for a script.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// The local player's health, set by a script.
    Health(f32),
    /// A resource's map icon.
    Blip {
        resource: String,
        op: am_client_script::BlipOp,
    },
    /// Bring the local player back at a place.
    Revive {
        pos: [f32; 3],
        heading: f32,
    },
    /// A resource turns the automatic respawn off (false) or back on.
    AutoRespawn {
        resource: String,
        on: bool,
    },
    /// A resource wants the game's own death screen (on) or no longer.
    DeathScreen {
        resource: String,
        on: bool,
    },
    /// `DisplayHud`: a resource turns the HUD off (false) or back on.
    DisplayHud {
        resource: String,
        on: bool,
    },
    /// `DisplayRadar`: a resource turns the minimap off (false) or back on.
    DisplayRadar {
        resource: String,
        on: bool,
    },
    OpenUi {
        resource: String,
        path: String,
    },
    CloseUi {
        resource: String,
    },
    Ui {
        resource: String,
        json: String,
    },
    ServerEvent {
        name: String,
        args: Vec<Value>,
    },
    Log(String),
    /// A resource turned a control (key action) off or back on.
    Control {
        resource: String,
        name: String,
        enabled: bool,
    },
    /// A resource stopped: the controls it turned off come back.
    ControlsReset {
        resource: String,
    },
    /// A script moved the local player.
    Teleport([f32; 3]),
    /// An event for every client resource (`TriggerEvent`), run on the next
    /// tick.
    LocalEvent {
        name: String,
        args: Vec<Value>,
    },
    /// JSON for the loading page (`SendLoadingScreenMessage`).
    LoadingMessage(String),
    /// A script let the loading page close (`ShutdownLoadingScreenNui`).
    LoadingShutdown,
    /// A resource's page takes the keyboard and mouse, or gives them back.
    Focus {
        resource: String,
        on: bool,
    },
    /// The answer to a page's call.
    NuiReply {
        resource: String,
        id: u64,
        json: String,
    },
    /// A console line from a script (`ExecuteCommand`).
    Command(String),
    /// A key that runs a resource's command (`RegisterKeyMapping`).
    KeyMapping {
        resource: String,
        command: String,
        description: String,
        key: String,
    },
    /// A request to voice chat.
    Voice(am_client_script::VoiceRequest),
    /// A resource's settings tab.
    Tab {
        resource: String,
        op: am_client_script::tabs::TabOp,
    },
    /// A resource's pause menu entry.
    PauseEntry {
        resource: String,
        op: am_client_script::pause::EntryOp,
    },
}

/// `(resource, path)` → the file's hash, for every running resource; shared
/// with the overlay, which serves pages from it.
pub type FileIndex = Arc<RwLock<HashMap<(String, String), [u8; 32]>>>;

pub struct Host {
    cache: PathBuf,
    files: FileIndex,
    /// The ConVars and state bags the server sent, read by every resource.
    store: SharedStore,
    running: Vec<(String, ClientScript)>,
    /// Resources whose UI page is open.
    ui: HashSet<String>,
    /// The server's entities as this client sees them, for scripts.
    entities: Option<Arc<dyn am_script_lua::EntityHost>>,
    /// The client resources' `exports`.
    exports: am_script_lua::exports::SharedExports,
    /// The player's picks on this server's settings tabs.
    saved_tabs: am_client_script::tabs::SavedTabs,
}

/// Makes a resource's files readable through the index.
pub fn index(files: &FileIndex, r: &ClientResource) {
    if let Ok(mut index) = files.write() {
        for f in &r.files {
            index.insert((r.name.clone(), f.path.clone()), f.blake3);
        }
    }
}

/// The client's view of resources for scripts: the running ones, and their
/// downloaded files. Clients see no manifest metadata.
struct Files {
    cache: PathBuf,
    files: FileIndex,
}

impl am_script_lua::ResourceHost for Files {
    fn names(&self) -> Vec<String> {
        let Ok(index) = self.files.read() else {
            return Vec::new();
        };
        let names: std::collections::BTreeSet<_> = index.keys().map(|(r, _)| r.clone()).collect();
        names.into_iter().collect()
    }
    fn started(&self, name: &str) -> Option<bool> {
        let index = self.files.read().ok()?;
        index.keys().any(|(r, _)| r == name).then_some(true)
    }
    fn metadata(&self, _name: &str, _key: &str) -> Vec<String> {
        Vec::new()
    }
    fn read_file(&self, name: &str, path: &str) -> Option<Vec<u8>> {
        Host::read(&self.cache, &self.files, name, path)
    }
}

impl Host {
    pub fn new(cache: PathBuf) -> Self {
        Self::with_files(cache, FileIndex::default())
    }

    /// A host whose file index is shared with others (the loading screen
    /// serves resource pages from it before the scripts start).
    pub fn with_files(cache: PathBuf, files: FileIndex) -> Self {
        Self {
            cache,
            files,
            store: SharedStore::default(),
            running: Vec::new(),
            ui: HashSet::new(),
            entities: None,
            exports: Default::default(),
            saved_tabs: Default::default(),
        }
    }

    /// Resources started from now on keep the player's settings tab picks
    /// in `saved` (read from, and saved to, the server's file).
    pub fn set_saved_tabs(&mut self, saved: am_client_script::tabs::SavedTabs) {
        self.saved_tabs = saved;
    }

    /// The player changed a row of `resource`'s settings tab (`None`: picked
    /// a button).
    pub fn settings_changed(
        &mut self,
        resource: &str,
        tab: &str,
        row: &str,
        value: Option<u32>,
    ) -> Vec<Effect> {
        match self.running.iter_mut().find(|(r, _)| r == resource) {
            Some((res, s)) => map(res, s.settings_changed(tab, row, value)).collect(),
            None => Vec::new(),
        }
    }

    /// The player picked `resource`'s pause menu entry `id`.
    pub fn pause_entry_picked(&mut self, resource: &str, id: &str) -> Vec<Effect> {
        match self.running.iter_mut().find(|(r, _)| r == resource) {
            Some((res, s)) => map(res, s.pause_entry_picked(id)).collect(),
            None => Vec::new(),
        }
    }

    /// Scripts started from now on read entities from `host`.
    pub fn set_entities(&mut self, host: Arc<dyn am_script_lua::EntityHost>) {
        self.entities = Some(host);
    }

    pub fn files(&self) -> FileIndex {
        self.files.clone()
    }

    /// A cached file's bytes, if it is there and still hashes to its name.
    pub fn read(cache: &Path, files: &FileIndex, resource: &str, path: &str) -> Option<Vec<u8>> {
        let hash = *files
            .read()
            .ok()?
            .get(&(resource.to_owned(), path.to_owned()))?;
        let bytes = std::fs::read(am_client_core::cache_path(cache, &hash)).ok()?;
        (blake3::hash(&bytes).as_bytes() == &hash).then_some(bytes)
    }

    /// Starts (or restarts) a resource: runs its scripts' top levels and
    /// opens its UI page.
    pub fn start(&mut self, r: &ClientResource) -> Vec<Effect> {
        let mut fx = self.stop(&r.name);
        index(&self.files, r);
        if let Some(page) = &r.ui_page {
            self.ui.insert(r.name.clone());
            fx.push(Effect::OpenUi {
                resource: r.name.clone(),
                path: page.clone(),
            });
        }
        if r.scripts.is_empty() {
            return fx;
        }
        let mut script = match ClientScript::with_store(&r.name, self.store.clone()) {
            Ok(s) => s,
            Err(e) => {
                fx.push(Effect::Log(format!("[{}] could not start: {e}", r.name)));
                return fx;
            }
        };
        if let Some(h) = &self.entities
            && let Err(e) = script.install_entities(h.clone())
        {
            fx.push(Effect::Log(format!("[{}] entity functions: {e}", r.name)));
        }
        let files = Arc::new(Files {
            cache: self.cache.clone(),
            files: self.files.clone(),
        });
        if let Err(e) = script.install_resources(files) {
            fx.push(Effect::Log(format!("[{}] resource functions: {e}", r.name)));
        }
        if let Err(e) = script.install_exports(self.exports.clone()) {
            fx.push(Effect::Log(format!("[{}] exports: {e}", r.name)));
        }
        script.set_saved_tabs(self.saved_tabs.clone());
        for path in &r.scripts {
            let Some(bytes) = Self::read(&self.cache, &self.files, &r.name, path) else {
                fx.push(Effect::Log(format!(
                    "[{}] {path} is not in the cache",
                    r.name
                )));
                continue;
            };
            let source = String::from_utf8_lossy(&bytes);
            match script.exec(path, &source) {
                Ok(out) => fx.extend(map(&r.name, out)),
                Err(e) => fx.push(Effect::Log(format!("[{}] {path}: {e}", r.name))),
            }
        }
        fx.push(Effect::Log(format!(
            "[{}] started ({} threads)",
            r.name,
            script.threads()
        )));
        self.running.push((r.name.clone(), script));
        fx
    }

    pub fn stop(&mut self, name: &str) -> Vec<Effect> {
        let had_ui = self.ui.remove(name);
        if let Ok(mut index) = self.files.write() {
            index.retain(|(res, _), _| res != name);
        }
        self.running.retain(|(n, _)| n != name);
        self.exports.remove(name);
        let mut fx = vec![Effect::ControlsReset {
            resource: name.to_owned(),
        }];
        if had_ui {
            fx.push(Effect::CloseUi {
                resource: name.to_owned(),
            });
        }
        fx
    }

    pub fn event(&mut self, name: &str, args: &[Value]) -> Vec<Effect> {
        let mut fx = Vec::new();
        for (res, s) in &mut self.running {
            fx.extend(map(res, s.server_event(name, args)));
        }
        fx
    }

    /// The running client resources, one a line: threads and memory.
    pub fn describe(&self) -> String {
        let mut text = format!("{} client resource(s) running", self.running.len());
        for (name, s) in &self.running {
            text.push_str(&format!(
                "\n  {name}: {} thread(s), {} KB",
                s.threads(),
                s.memory_used().div_ceil(1024)
            ));
        }
        text
    }

    /// A console line for the client resource that registered its command
    /// (the first started); `None` when none did (it is the server's).
    pub fn command(&mut self, line: &str) -> Option<Vec<Effect>> {
        let mut words = line.split_whitespace();
        let name = words.next()?;
        if name.eq_ignore_ascii_case("resources") {
            return Some(vec![Effect::Log(self.describe())]);
        }
        let args: Vec<String> = words.map(str::to_owned).collect();
        let (res, s) = self.running.iter_mut().find(|(_, s)| s.has_command(name))?;
        Some(map(res, s.command(name, &args, line)).collect())
    }

    /// A call from `resource`'s page (`fetch("https://<resource>/<name>")`);
    /// a page of a resource not running is answered with null.
    pub fn nui_callback(&mut self, resource: &str, name: &str, data: &str, id: u64) -> Vec<Effect> {
        match self.running.iter_mut().find(|(r, _)| r == resource) {
            Some((res, s)) => map(res, s.nui_callback(name, data, id)).collect(),
            None => vec![Effect::NuiReply {
                resource: resource.to_owned(),
                id,
                json: "null".into(),
            }],
        }
    }

    /// An event from a client script (`TriggerEvent`), for every resource.
    pub fn local_event(&mut self, name: &str, args: &[Value]) -> Vec<Effect> {
        let mut fx = Vec::new();
        for (res, s) in &mut self.running {
            fx.extend(map(res, s.local_event(name, args)));
        }
        fx
    }

    /// The replicated ConVars the server sent (all of them).
    pub fn convars(&mut self, list: &[(String, String)]) {
        self.store.lock().unwrap().replace_convars(list);
    }

    /// A state bag key the server set (nil: removed); runs the change
    /// handlers.
    pub fn state(&mut self, bag: &str, key: &str, value: Value) -> Vec<Effect> {
        {
            let mut st = self.store.lock().unwrap();
            if let Err(e) = st.set(bag, key, value.clone()) {
                return vec![Effect::Log(format!("state {bag}.{key}: {e}"))];
            }
            st.take_changes();
        }
        let mut fx = Vec::new();
        for (res, s) in &mut self.running {
            fx.extend(map(res, s.state_changed(bag, key, &value)));
        }
        fx
    }

    /// A player left: their bag goes.
    pub fn player_left(&mut self, id: am_protocol::PlayerId) {
        self.store.lock().unwrap().drop_bag(&format!("player:{id}"));
    }

    pub fn tick(&mut self, now: Instant, view: &GameView) -> Vec<Effect> {
        let mut fx = Vec::new();
        for (res, s) in &mut self.running {
            fx.extend(map(res, s.tick(now, view)));
        }
        fx
    }

    /// Stops every resource (the session ended).
    pub fn stop_all(&mut self) -> Vec<Effect> {
        let names: Vec<String> = self
            .running
            .iter()
            .map(|(n, _)| n.clone())
            .chain(self.ui.iter().cloned())
            .collect();
        names.iter().flat_map(|n| self.stop(n)).collect()
    }

    pub fn running(&self) -> impl Iterator<Item = &str> {
        self.running.iter().map(|(n, _)| n.as_str())
    }
}

fn map(resource: &str, out: Vec<Output>) -> impl Iterator<Item = Effect> + '_ {
    out.into_iter().map(move |o| match o {
        Output::Ui(json) => Effect::Ui {
            resource: resource.to_owned(),
            json,
        },
        Output::ServerEvent { name, args } => Effect::ServerEvent { name, args },
        Output::Log(text) => Effect::Log(text),
        Output::Control { name, enabled } => Effect::Control {
            resource: resource.to_owned(),
            name,
            enabled,
        },
        Output::Teleport(p) => Effect::Teleport(p),
        Output::LocalEvent { name, args } => Effect::LocalEvent { name, args },
        Output::LoadingMessage(json) => Effect::LoadingMessage(json),
        Output::LoadingShutdown => Effect::LoadingShutdown,
        Output::Focus(on) => Effect::Focus {
            resource: resource.to_owned(),
            on,
        },
        Output::NuiReply { id, json } => Effect::NuiReply {
            resource: resource.to_owned(),
            id,
            json,
        },
        Output::Command(line) => Effect::Command(line),
        Output::KeyMapping {
            command,
            description,
            key,
        } => Effect::KeyMapping {
            resource: resource.to_owned(),
            command,
            description,
            key,
        },
        Output::Voice(req) => Effect::Voice(req),
        Output::Health(h) => Effect::Health(h),
        Output::Revive { pos, heading } => Effect::Revive { pos, heading },
        Output::Blip(op) => Effect::Blip {
            resource: resource.to_owned(),
            op,
        },
        Output::AutoRespawn(on) => Effect::AutoRespawn {
            resource: resource.to_owned(),
            on,
        },
        Output::DeathScreen(on) => Effect::DeathScreen {
            resource: resource.to_owned(),
            on,
        },
        Output::DisplayHud(on) => Effect::DisplayHud {
            resource: resource.to_owned(),
            on,
        },
        Output::DisplayRadar(on) => Effect::DisplayRadar {
            resource: resource.to_owned(),
            on,
        },
        Output::Tab(op) => Effect::Tab {
            resource: resource.to_owned(),
            op,
        },
        Output::PauseEntry(op) => Effect::PauseEntry {
            resource: resource.to_owned(),
            op,
        },
    })
}

/// The client's copy of the server's entities, shared between the session
/// (which fills it) and the scripts (which read it).
pub type SharedMirror = Arc<std::sync::Mutex<am_client_core::entities::EntityMirror>>;

/// Scripts' read-only view of [`SharedMirror`]: entities are made and
/// deleted on the server.
pub struct MirrorHost(pub SharedMirror);

impl am_script_lua::EntityHost for MirrorHost {
    fn create(
        &self,
        _: am_protocol::EntityKind,
        _: u32,
        _: [f32; 3],
        _: f32,
    ) -> Option<am_protocol::EntityId> {
        None
    }
    fn delete(&self, _: am_protocol::EntityId) -> bool {
        false
    }
    fn get(
        &self,
        id: am_protocol::EntityId,
    ) -> Option<(
        am_protocol::EntityKind,
        u32,
        am_protocol::EntityState,
        Option<am_protocol::PlayerId>,
    )> {
        let m = self.0.lock().ok()?;
        m.get(id).map(|e| (e.kind, e.model, e.state, e.owner))
    }
    fn all(&self, kind: Option<am_protocol::EntityKind>) -> Vec<am_protocol::EntityId> {
        self.0.lock().map(|m| m.all(kind)).unwrap_or_default()
    }
    // Buckets are the server's business; a client only sees its own.
    fn entity_bucket(&self, _: am_protocol::EntityId) -> Option<u32> {
        None
    }
    fn set_entity_bucket(&self, _: am_protocol::EntityId, _: u32) -> bool {
        false
    }
    fn player_bucket(&self, _: am_protocol::PlayerId) -> Option<u32> {
        None
    }
    fn set_player_bucket(&self, _: am_protocol::PlayerId, _: u32) -> bool {
        false
    }
    fn writable(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_protocol::ResourceFile;
    use std::time::Duration;

    fn put(cache: &Path, path: &str, text: &str) -> ResourceFile {
        let hash = *blake3::hash(text.as_bytes()).as_bytes();
        std::fs::write(am_client_core::cache_path(cache, &hash), text).unwrap();
        ResourceFile {
            path: path.into(),
            blake3: hash,
            size: text.len() as u64,
        }
    }

    fn hud(cache: &Path) -> ClientResource {
        ClientResource {
            name: "hud".into(),
            version: "1".into(),
            files: vec![
                put(
                    cache,
                    "client.lua",
                    r#"
                    RegisterNetEvent("hud:units")
                    AddEventHandler("hud:units", function(u) SendNUIMessage({ units = u }) end)
                    CreateThread(function()
                        while true do
                            SendNUIMessage({ seat = GetPlayerVehicleSeat() })
                            TriggerServerEvent("hud:seen", 1)
                            Wait(1000)
                        end
                    end)
                    "#,
                ),
                put(cache, "ui/index.html", "<p>hi</p>"),
            ],
            scripts: vec!["client.lua".into()],
            ui_page: Some("ui/index.html".into()),
            loadscreen: None,
            loadscreen_manual_shutdown: false,
        }
    }

    #[test]
    fn client_resources_share_exports_until_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::new(dir.path().into());
        let res = |name: &str, code: &str| ClientResource {
            name: name.into(),
            version: "1".into(),
            files: vec![put(dir.path(), &format!("{name}.lua"), code)],
            scripts: vec![format!("{name}.lua")],
            ui_page: None,
            loadscreen: None,
            loadscreen_manual_shutdown: false,
        };
        host.start(&res(
            "notify",
            r#"exports("show", function(text) print("note: " .. text) return #text end)"#,
        ));
        host.start(&res(
            "job",
            r#"RegisterCommand("work", function()
                   print(pcall(function() return exports.notify:show("hired") end))
               end)"#,
        ));
        let fx = host.command("work").unwrap();
        assert_eq!(fx, [Effect::Log("[job] true\t5".into())]);
        // The callee's print is its own output, taken on the next tick.
        let fx = host.tick(Instant::now(), &GameView::default());
        assert!(
            fx.contains(&Effect::Log("[notify] note: hired".into())),
            "{fx:?}"
        );
        host.stop("notify");
        let fx = host.command("work").unwrap();
        let [Effect::Log(line)] = fx.as_slice() else {
            panic!("{fx:?}")
        };
        assert!(
            line.starts_with("[job] false") && line.contains("no export show"),
            "{line}"
        );
    }

    #[test]
    fn client_scripts_read_their_resource_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::new(dir.path().into());
        let fx = host.start(&ClientResource {
            name: "hud".into(),
            version: "1".into(),
            files: vec![
                put(
                    dir.path(),
                    "client.lua",
                    r#"print(LoadResourceFile("hud", "data.json"), LoadResourceFile("hud", "nope"),
                             GetResourceState("hud"), GetResourceState("other"))"#,
                ),
                put(dir.path(), "data.json", "{\"a\":1}"),
            ],
            scripts: vec!["client.lua".into()],
            ui_page: None,
            loadscreen: None,
            loadscreen_manual_shutdown: false,
        });
        assert!(
            fx.contains(&Effect::Log("[hud] {\"a\":1}	nil	started	missing".into())),
            "{fx:?}"
        );
    }

    #[test]
    fn console_lines_run_client_commands_or_are_left_for_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::new(dir.path().into());
        host.start(&ClientResource {
            name: "tools".into(),
            version: "1".into(),
            files: vec![put(
                dir.path(),
                "client.lua",
                r#"RegisterCommand("where", function(_, args) print("here", args[1]) end)"#,
            )],
            scripts: vec!["client.lua".into()],
            ui_page: None,
            loadscreen: None,
            loadscreen_manual_shutdown: false,
        });
        assert_eq!(
            host.command("WHERE now"),
            Some(vec![Effect::Log("[tools] here\tnow".into())])
        );
        assert_eq!(host.command("kick 3"), None);
        let list = host.command("resources");
        let Some([Effect::Log(list)]) = list.as_deref() else {
            panic!("{list:?}")
        };
        assert!(
            list.starts_with("1 client resource(s) running\n  tools: 0 thread(s), "),
            "{list}"
        );
        assert_eq!(host.command("   "), None);
    }

    #[test]
    fn scripts_read_the_entity_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let mirror = SharedMirror::default();
        mirror.lock().unwrap().created(am_protocol::EntityInfo {
            id: 3,
            kind: am_protocol::EntityKind::Vehicle,
            model: 42,
            state: am_protocol::EntityState {
                pos: [5.0, 6.0, 7.0],
                ..Default::default()
            },
            owner: Some(1),
        });
        let mut host = Host::new(dir.path().into());
        host.set_entities(Arc::new(MirrorHost(mirror)));
        let fx = host.start(&ClientResource {
            name: "cars".into(),
            version: "1".into(),
            files: vec![put(
                dir.path(),
                "client.lua",
                r#"local v = GetAllVehicles()
                local x = GetEntityCoords(v[1]).x
                print(#v, x, GetEntityModel(v[1]), NetworkGetEntityOwner(v[1]), CreateVehicle == nil)"#,
            )],
            scripts: vec!["client.lua".into()],
            ui_page: None,
            loadscreen: None,
            loadscreen_manual_shutdown: false,
        });
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::Log(t) if t.ends_with("1\t5\t42\t1\ttrue"))),
            "{fx:?}"
        );
    }

    #[test]
    fn starts_ticks_delivers_events_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::new(dir.path().into());
        let fx = host.start(&hud(dir.path()));
        assert!(fx.contains(&Effect::OpenUi {
            resource: "hud".into(),
            path: "ui/index.html".into()
        }));
        assert_eq!(
            Host::read(dir.path(), &host.files(), "hud", "ui/index.html").as_deref(),
            Some(&b"<p>hi</p>"[..])
        );

        let view = GameView {
            seat: Some(am_client_script::Seat::Driver),
            ..Default::default()
        };
        let now = Instant::now();
        let fx = host.tick(now, &view);
        assert!(
            fx.contains(&Effect::Ui {
                resource: "hud".into(),
                json: r#"{"seat":"driver"}"#.into()
            }),
            "{fx:?}"
        );
        assert!(fx.contains(&Effect::ServerEvent {
            name: "hud:seen".into(),
            args: vec![Value::Int(1)]
        }));
        // Waiting: nothing until a second has passed.
        assert!(
            host.tick(now + Duration::from_millis(500), &view)
                .is_empty()
        );

        let fx = host.event("hud:units", &[Value::Str("mph".into())]);
        assert_eq!(
            fx,
            vec![Effect::Ui {
                resource: "hud".into(),
                json: r#"{"units":"mph"}"#.into()
            }]
        );

        assert_eq!(
            host.stop("hud"),
            vec![
                Effect::ControlsReset {
                    resource: "hud".into()
                },
                Effect::CloseUi {
                    resource: "hud".into()
                }
            ]
        );
        assert_eq!(host.running().count(), 0);
        assert!(Host::read(dir.path(), &host.files(), "hud", "ui/index.html").is_none());
    }

    #[test]
    fn script_errors_are_logged_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::new(dir.path().into());
        let mut r = hud(dir.path());
        r.files.push(put(dir.path(), "bad.lua", "this is not lua"));
        r.scripts.insert(0, "bad.lua".into());
        r.scripts.push("missing.lua".into());
        let fx = host.start(&r);
        let logs: Vec<_> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::Log(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(logs.iter().any(|t| t.contains("bad.lua")), "{logs:?}");
        assert!(logs.iter().any(|t| t.contains("missing.lua")), "{logs:?}");
        assert_eq!(host.running().collect::<Vec<_>>(), ["hud"]);
    }
}
