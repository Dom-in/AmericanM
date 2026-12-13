//! The client side of resources: sandboxed Lua running inside the game.
//!
//! The sandbox is the server's (`am-script-lua`): one Lua state per
//! resource, no `io`, `os`, `package`, `debug`, `load` or bytecode, a
//! memory cap and a time budget for every resume.
//!
//! Scripts run in *threads* the way FiveM scripts do: `CreateThread(fn)`
//! starts a coroutine and `Wait(ms)` suspends it; the host calls
//! [`ClientScript::tick`] every frame or so and resumes what is due.
//!
//! Scripts never call into the game directly. They read a [`GameView`] the
//! host fills from what AmericanM can actually read in the running game
//! (`am-client-dll`), and they queue [`Output`]s (UI messages, server
//! events, log lines) that the host carries out after the call.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use am_protocol::Value;
pub use am_script_lua::store::SharedStore;
use mlua::{Function, HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Table, VmState};

pub mod pause;
pub mod tabs;

pub const MEMORY_LIMIT: usize = 32 << 20;
/// Longest a single resume (or the top-level chunk) may run.
pub const CALL_BUDGET: Duration = Duration::from_millis(100);
/// Largest UI message, as JSON.
pub const UI_MESSAGE_MAX: usize = 64 * 1024;
pub use am_script_lua::sched::MAX_THREADS;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("lua: {0}")]
    Lua(#[from] mlua::Error),
    #[error("js: {0}")]
    Js(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    Driver,
    Passenger,
    /// Driving an aircraft.
    Pilot,
}

impl Seat {
    pub fn name(self) -> &'static str {
        match self {
            Seat::Driver => "driver",
            Seat::Passenger => "passenger",
            Seat::Pilot => "pilot",
        }
    }
}

/// The camera the game drew its last frame with.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Camera {
    pub pos: [f32; 3],
    /// Its right, forward and up directions in the world (unit length).
    pub axes: [[f32; 3]; 3],
    /// The vertical field of view, degrees.
    pub fov: f32,
    /// The game window's width over its height.
    pub aspect: f32,
}

impl Camera {
    /// Pitch, roll and yaw in degrees, as FiveM gives a camera's rotation:
    /// yaw 0 north, counter-clockwise; pitch up positive.
    pub fn rotation(&self) -> [f32; 3] {
        let [right, fwd, up] = self.axes;
        let pitch = fwd[2].clamp(-1.0, 1.0).asin().to_degrees();
        let roll = (-right[2]).atan2(up[2]).to_degrees();
        let yaw = (-fwd[0]).atan2(fwd[1]).to_degrees();
        [pitch, roll, yaw]
    }

    /// Where a world point is drawn: x right and y down, 0 to 1 across the
    /// window. `None` behind the camera; values past 0..1 are off screen.
    pub fn to_screen(&self, p: [f32; 3]) -> Option<[f32; 2]> {
        let d = [p[0] - self.pos[0], p[1] - self.pos[1], p[2] - self.pos[2]];
        let dot = |a: [f32; 3]| a[0] * d[0] + a[1] * d[1] + a[2] * d[2];
        let [right, fwd, up] = self.axes;
        let depth = dot(fwd);
        if depth < 0.01 || !(1.0..179.0).contains(&self.fov) || self.aspect <= 0.0 {
            return None;
        }
        let t = (self.fov.to_radians() / 2.0).tan();
        let x = dot(right) / (depth * t * self.aspect);
        let y = dot(up) / (depth * t);
        Some([0.5 + x / 2.0, 0.5 - y / 2.0])
    }
}

/// What killed the local player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Killer {
    /// Its own doing: a fall, drowning, its health set to 0.
    Itself,
    /// Another player (server id), and whether it was their car that hit.
    Player { id: u32, in_vehicle: bool },
    /// Something else, or not known.
    Unknown,
}

/// What scripts can know about the game this tick.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameView {
    /// This player's id on the server (0 before joining).
    pub server_id: u32,
    /// The local player's position, once there is a player.
    pub pos: Option<[f32; 3]>,
    /// Radians from +y, counter-clockwise.
    pub heading: f32,
    /// Metres a second, from successive positions.
    pub speed: f32,
    pub seat: Option<Seat>,
    /// The local player's character is dead: from a second after it dies until
    /// the game brings it back.
    pub dead: bool,
    /// What killed it, while [`Self::dead`].
    pub killer: Option<Killer>,
    /// The local player's health as the game keeps it (130 for a player at
    /// full health, 0 dead), once there is a player.
    pub health: Option<f32>,
    /// Pause menu, front end or another full-screen menu is up.
    pub paused: bool,
    /// The game's menu screens up now: `Map`, `Settings`, `Pause` (the
    /// pause menu's list), in that order.
    pub menus: Vec<String>,
    /// Controls (key actions) held at the last pad reading, by name.
    pub pressed: Vec<String>,
    /// This player first, then the players in its scope: server id, name.
    pub players: Vec<(u32, String)>,
    /// The other players in scope: server id, position, heading (radians
    /// from +y, counter-clockwise).
    pub places: Vec<(u32, [f32; 3], f32)>,
    /// Other players' health as their games said (server id first).
    pub vitals: Vec<(u32, am_protocol::Vitals)>,
    pub voice: VoiceView,
    /// Once the world is drawn.
    pub camera: Option<Camera>,
    /// The game clock as players see it: day (1-31), month (0-11), year,
    /// hour, minute, second.
    pub clock: Option<[u32; 6]>,
    /// The weather the server set (`SUNNY`, `RAIN`, ...).
    pub weather: Option<String>,
}

/// Voice chat as scripts see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VoiceView {
    /// Voice runs: on for this client and the server, with a microphone or
    /// speakers to use.
    pub connected: bool,
    /// How far this player is heard, in metres.
    pub proximity: f32,
    /// Server ids of the players talking now, this player included while
    /// it transmits.
    pub talking: Vec<u32>,
}

/// What a script asks of voice chat.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceRequest {
    /// How far this player is heard, in metres (`NetworkSetTalkerProximity`).
    Proximity(f32),
    /// Voice on or off for this client (`NetworkSetVoiceActive`).
    Active(bool),
    /// Another player's volume, 0-1 (`MumbleSetVolumeOverrideByServerId`);
    /// `None` gives it back to the distance.
    Volume { player: u32, volume: Option<f32> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// JSON for the resource's UI page (`SendNUIMessage`).
    Ui(String),
    ServerEvent {
        name: String,
        args: Vec<Value>,
    },
    Log(String),
    /// `SetControlEnabled`: a control (key action) turned off or back on.
    Control {
        name: String,
        enabled: bool,
    },
    /// `SetPlayerCoords`: move the local player there.
    Teleport([f32; 3]),
    /// `TriggerEvent`: an event for every client resource's handlers.
    LocalEvent {
        name: String,
        args: Vec<Value>,
    },
    /// `SendLoadingScreenMessage`: JSON for the loading page.
    LoadingMessage(String),
    /// `ShutdownLoadingScreenNui`: the loading page may close.
    LoadingShutdown,
    /// `SetNuiFocus`: the resource's page takes the keyboard and mouse
    /// (true) or gives them back to the game.
    Focus(bool),
    /// `RegisterKeyMapping`: a key that runs a console command (`+name`
    /// commands also get `-name` when the key comes up).
    KeyMapping {
        command: String,
        /// What the key does, for the player (the settings show it).
        description: String,
        key: String,
    },
    /// `ExecuteCommand`: a console line, run as if typed in F8.
    Command(String),
    /// The answer to the page's call `id` (`RegisterNUICallback`'s `cb`),
    /// as JSON.
    NuiReply {
        id: u64,
        json: String,
    },
    /// A request to voice chat.
    Voice(VoiceRequest),
    /// `SetEntityHealth(PlayerPedId(), h)`: the local player's health.
    Health(f32),
    /// `SetGameDeathScreenEnabled`: the game's own death screen on (true)
    /// or back off for this resource.
    DeathScreen(bool),
    /// `NetworkResurrectLocalPlayer`: bring this player back at a place
    /// (heading in degrees).
    Revive {
        pos: [f32; 3],
        heading: f32,
    },
    /// A map icon (blip) of this resource.
    Blip(BlipOp),
    /// `SetAutoRespawnEnabled`: whether a dead player comes back at the
    /// spawn point by itself; off for this resource (false) or back on.
    AutoRespawn(bool),
    /// `DisplayHud`: the game's HUD off for this resource (false) or back
    /// on. The minimap is not part of it.
    DisplayHud(bool),
    /// `DisplayRadar`: the minimap off for this resource (false) or back on.
    DisplayRadar(bool),
    /// A settings tab of this resource (`AddSettingsTab` and the rest).
    Tab(tabs::TabOp),
    /// A pause menu entry of this resource (`AddPauseMenuEntry`,
    /// `RemovePauseMenuEntry`).
    PauseEntry(pause::EntryOp),
}

/// What a script does with a map icon. Ids are unique on this client.
#[derive(Debug, Clone, PartialEq)]
pub enum BlipOp {
    /// `AddBlipForCoord`: a new icon at a place.
    Add { id: u32, pos: [f32; 3] },
    /// `SetBlipSprite`: the icon's style (a hash of the style's name).
    Sprite { id: u32, style: u32 },
    /// `SetBlipColour`: the icon's colour (red, green, blue).
    Colour { id: u32, rgb: [u8; 3] },
    /// `SetBlipScale`: the icon's size (1.0 as the game draws it).
    Scale { id: u32, scale: f32 },
    /// `SetBlipCoords`, or the entity a blip follows moved.
    Coords { id: u32, pos: [f32; 3] },
    /// `RemoveBlip`.
    Remove { id: u32 },
    /// `EndTextCommandSetBlipName`: the icon's name on the map's list.
    Name { id: u32, name: String },
    /// `SetBlipAsShortRange`: shown on the minimap only when near.
    ShortRange { id: u32, on: bool },
    /// `SetBlipAlpha`: 0 (unseen) to 255.
    Alpha { id: u32, alpha: u8 },
}

/// `SetBlipColour`'s colours by number (as FiveM numbers its common ones).
pub fn blip_colour(n: i64) -> Option<[u8; 3]> {
    Some(match n {
        0 | 4 => [240, 240, 240],
        1 => [224, 50, 50],
        2 => [114, 204, 114],
        3 => [93, 182, 229],
        5 => [240, 200, 80],
        6 => [194, 80, 80],
        7 => [156, 110, 175],
        8 => [255, 133, 255],
        17 => [255, 140, 50],
        25 => [60, 120, 60],
        27 => [130, 60, 200],
        29 => [40, 60, 160],
        40 => [60, 60, 60],
        _ => return None,
    })
}

/// Characters kept of a blip's name.
pub const BLIP_NAME_MAX: usize = 64;

/// The next blip id on this client (shared by every resource).
static NEXT_BLIP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

struct Shared {
    resource: String,
    /// This resource's blips.
    blips: Mutex<HashMap<u32, [f32; 3]>>,
    /// The name being put together for a blip
    /// (`BeginTextCommandSetBlipName` to `EndTextCommandSetBlipName`).
    blip_text: Mutex<Option<String>>,
    out: Mutex<Vec<Output>>,
    view: Mutex<GameView>,
    deadline: Mutex<Instant>,
    started: Instant,
    handlers: Mutex<HashMap<String, Vec<mlua::RegistryKey>>>,
    net_events: Mutex<HashSet<String>>,
    /// `RegisterCommand`: console commands, by lowercase name.
    commands: Mutex<HashMap<String, mlua::RegistryKey>>,
    /// `RegisterNUICallback`: what the resource's page may call, by name.
    nui_callbacks: Mutex<HashMap<String, mlua::RegistryKey>>,
    /// This resource's settings tabs, by id, with their values now.
    tabs: Mutex<HashMap<String, tabs::Tab>>,
    /// The player's saved picks on this server's tabs.
    saved: Mutex<tabs::SavedTabs>,
    /// This resource's pause menu entries, by id, in the order added.
    pause_entries: Mutex<Vec<String>>,
}

impl Shared {
    fn push(&self, o: Output) {
        self.out.lock().unwrap().push(o);
    }
}

pub struct ClientScript {
    lua: Lua,
    /// The resource's JavaScript, made with its first `.js` script.
    js: Option<am_script_js::JsResource>,
    shared: Arc<Shared>,
    threads: am_script_lua::sched::Scheduler,
    state_handlers: mlua::RegistryKey,
}

impl ClientScript {
    /// A resource with a store of its own (tests).
    pub fn new(resource: &str) -> Result<Self> {
        Self::with_store(resource, SharedStore::default())
    }

    /// A resource reading the ConVars and state bags the server sent
    /// (`store`, shared by every resource of this client).
    pub fn with_store(resource: &str, store: SharedStore) -> Result<Self> {
        let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        lua.set_memory_limit(MEMORY_LIMIT)?;
        let shared = Arc::new(Shared {
            resource: resource.to_owned(),
            out: Mutex::new(Vec::new()),
            view: Mutex::new(GameView::default()),
            deadline: Mutex::new(Instant::now() + CALL_BUDGET),
            started: Instant::now(),
            handlers: Mutex::new(HashMap::new()),
            net_events: Mutex::new(HashSet::new()),
            commands: Mutex::new(HashMap::new()),
            nui_callbacks: Mutex::new(HashMap::new()),
            blips: Mutex::new(HashMap::new()),
            blip_text: Mutex::new(None),
            tabs: Mutex::new(HashMap::new()),
            saved: Mutex::new(tabs::SavedTabs::default()),
            pause_entries: Mutex::new(Vec::new()),
        });
        {
            let s = shared.clone();
            lua.set_global_hook(
                HookTriggers::new().every_nth_instruction(10_000),
                move |_, _| {
                    if Instant::now() > *s.deadline.lock().unwrap() {
                        Err(mlua::Error::RuntimeError(
                            "script exceeded its time budget".into(),
                        ))
                    } else {
                        Ok(VmState::Continue)
                    }
                },
            )?;
        }
        let threads = am_script_lua::sched::Scheduler::install(&lua)?;
        let state_handlers = am_script_lua::store::install(&lua, store, false)?;
        let s = Self {
            js: None,
            lua,
            shared,
            threads,
            state_handlers,
        };
        s.install_api()?;
        am_script_lua::compat::install(&s.lua, false)?;
        Ok(s)
    }

    fn install_api(&self) -> Result<()> {
        let lua = &self.lua;
        let g = lua.globals();
        for name in ["dofile", "loadfile", "load", "loadstring", "collectgarbage"] {
            g.set(name, mlua::Value::Nil)?;
        }
        if let Ok(string) = g.get::<Table>("string") {
            string.set("dump", mlua::Value::Nil)?;
        }

        let name = self.shared.resource.clone();
        g.set(
            "GetCurrentResourceName",
            lua.create_function(move |_, ()| Ok(name.clone()))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "print",
            lua.create_function(move |_, args: MultiValue| {
                let text: Vec<String> = args.iter().map(display).collect();
                s.push(Output::Log(format!("[{}] {}", s.resource, text.join("\t"))));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetGameTimer",
            lua.create_function(move |_, ()| Ok(s.started.elapsed().as_millis() as i64))?,
        )?;

        // Game reads.
        let view = |s: &Arc<Shared>| s.view.lock().unwrap().clone();
        let s = self.shared.clone();
        // Players as FiveM's client sees them: `PlayerId()` is 0, the others
        // are known by their server ids; only those in scope are active.
        let player = |v: &GameView, index: Option<i64>| -> Option<(u32, String)> {
            let me = v.players.first().filter(|(id, _)| *id == v.server_id);
            match index {
                None | Some(0) | Some(-1) => me
                    .cloned()
                    .or_else(|| Some((v.server_id, String::new())).filter(|(id, _)| *id != 0)),
                Some(i) => v
                    .players
                    .iter()
                    .find(|(id, _)| i64::from(*id) == i && *id != v.server_id)
                    .cloned(),
            }
        };
        g.set(
            "GetPlayerServerId",
            lua.create_function(move |_, index: Option<i64>| {
                Ok(player(&view(&s), index).map_or(0, |(id, _)| id))
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerName",
            lua.create_function(move |_, index: Option<i64>| {
                Ok(player(&view(&s), index).map_or_else(|| "**Invalid**".into(), |(_, n)| n))
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "NetworkIsPlayerActive",
            lua.create_function(move |_, index: Option<i64>| {
                Ok(player(&view(&s), index).is_some())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetActivePlayers",
            lua.create_function(move |_, ()| {
                let v = view(&s);
                Ok(v.players
                    .iter()
                    .map(|(id, _)| {
                        if *id == v.server_id {
                            0
                        } else {
                            i64::from(*id)
                        }
                    })
                    .collect::<Vec<i64>>())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerFromServerId",
            lua.create_function(move |_, server_id: i64| {
                let v = view(&s);
                Ok(if server_id == i64::from(v.server_id) && server_id != 0 {
                    0
                } else if v.players.iter().any(|(id, _)| i64::from(*id) == server_id) {
                    server_id
                } else {
                    -1
                })
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerCoords",
            lua.create_function(move |_, ()| {
                Ok(match view(&s).pos {
                    Some(p) => (Some(p[0]), Some(p[1]), Some(p[2])),
                    None => (None, None, None),
                })
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerHeading",
            lua.create_function(move |_, ()| Ok(view(&s).heading))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerSpeed",
            lua.create_function(move |_, ()| Ok(view(&s).speed))?,
        )?;
        for name in ["GetGameplayCamCoord", "GetFinalRenderedCamCoord"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| {
                    Ok(match view(&s).camera {
                        Some(c) => (Some(c.pos[0]), Some(c.pos[1]), Some(c.pos[2])),
                        None => (None, None, None),
                    })
                })?,
            )?;
        }
        for name in ["GetGameplayCamRot", "GetFinalRenderedCamRot"] {
            let s = self.shared.clone();
            g.set(
                name,
                // The rotation order argument is ignored.
                lua.create_function(move |_, _order: mlua::Value| {
                    Ok(match view(&s).camera.map(|c| c.rotation()) {
                        Some([p, r, y]) => (Some(p), Some(r), Some(y)),
                        None => (None, None, None),
                    })
                })?,
            )?;
        }
        for name in ["GetGameplayCamFov", "GetFinalRenderedCamFov"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| Ok(view(&s).camera.map_or(0.0, |c| c.fov)))?,
            )?;
        }
        for name in ["GetScreenCoordFromWorldCoord", "World3dToScreen2d"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, args: mlua::MultiValue| {
                    let p = point(&args)?;
                    let at = view(&s).camera.and_then(|c| c.to_screen(p));
                    Ok(match at {
                        Some([x, y]) if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) => {
                            (true, x, y)
                        }
                        _ => (false, -1.0, -1.0),
                    })
                })?,
            )?;
        }
        let s = self.shared.clone();
        g.set(
            "IsPlayerInVehicle",
            lua.create_function(move |_, ()| Ok(view(&s).seat.is_some()))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerHealth",
            // This player only, as `IsPlayerDead`; nil before there is one.
            lua.create_function(move |_, player: Option<i64>| {
                Ok(matches!(player, None | Some(0 | -1))
                    .then(|| view(&s).health.map(|h| h.round() as i64))
                    .flatten())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetPlayerHealth",
            lua.create_function(move |_, health: f64| {
                if !health.is_finite() || !(0.0..=10_000.0).contains(&health) {
                    return Err(mlua::Error::runtime("health is 0 to 10000"));
                }
                s.push(Output::Health(health as f32));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "IsPlayerDead",
            // This player only (`PlayerId()`, -1 or no argument): other
            // players' deaths are not known on this client.
            lua.create_function(move |_, player: Option<i64>| {
                Ok(matches!(player, None | Some(0 | -1)) && view(&s).dead)
            })?,
        )?;
        // The game clock as players see it (FiveM's names; 0 before the
        // world is up). The month counts from 0, as FiveM's does.
        for (name, field) in [
            ("GetClockDayOfMonth", 0),
            ("GetClockMonth", 1),
            ("GetClockYear", 2),
            ("GetClockHours", 3),
            ("GetClockMinutes", 4),
            ("GetClockSeconds", 5),
        ] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| {
                    Ok(s.view.lock().unwrap().clock.map_or(0, |c| c[field]))
                })?,
            )?;
        }
        let s = self.shared.clone();
        g.set(
            "GetClockDayOfWeek",
            // 0 is Sunday.
            lua.create_function(move |_, ()| {
                Ok(s.view.lock().unwrap().clock.map_or(0, |c| {
                    weekday(i64::from(c[2]), i64::from(c[1]) + 1, i64::from(c[0]))
                }))
            })?,
        )?;
        // The weather the server set, as `GetHashKey` gives its name; the
        // shared weather does not change gradually, so both are the same.
        for name in ["GetPrevWeatherTypeHashName", "GetNextWeatherTypeHashName"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| {
                    Ok(s.view
                        .lock()
                        .unwrap()
                        .weather
                        .as_deref()
                        .map_or(0, |w| am_protocol::joaat(w) as i32))
                })?,
            )?;
        }
        let s = self.shared.clone();
        g.set(
            "GetPlayerVehicleSeat",
            lua.create_function(move |_, ()| Ok(view(&s).seat.map(Seat::name)))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetControlEnabled",
            lua.create_function(move |_, (name, enabled): (String, bool)| {
                if name.len() > 64 {
                    return Err(mlua::Error::runtime("control name too long"));
                }
                s.push(Output::Control { name, enabled });
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetGamePhoneEnabled",
            lua.create_function(move |_, enabled: bool| {
                // The phone's controls (am-client-dll `input::PHONE`): off
                // by default, on while a resource wants them.
                for name in ["phone", "phone_select", "phone_back"] {
                    s.push(Output::Control {
                        name: name.to_owned(),
                        enabled,
                    });
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "NetworkResurrectLocalPlayer",
            // FiveM's further arguments (invincibility, time) are ignored.
            lua.create_function(
                move |_, (x, y, z, heading, _rest): (f64, f64, f64, Option<f64>, mlua::MultiValue)| {
                    let heading = heading.unwrap_or(0.0);
                    if ![x, y, z, heading].iter().all(|v| v.is_finite()) {
                        return Err(mlua::Error::runtime("the place must be numbers"));
                    }
                    s.push(Output::Revive {
                        pos: [x as f32, y as f32, z as f32],
                        heading: heading as f32,
                    });
                    Ok(())
                },
            )?,
        )?;
        let s = self.shared.clone();
        g.set(
            "AddBlipForCoord",
            lua.create_function(move |_, (x, y, z): (f64, f64, f64)| {
                if ![x, y, z].iter().all(|v| v.is_finite()) {
                    return Err(mlua::Error::runtime("the place must be numbers"));
                }
                let id = NEXT_BLIP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                s.blips
                    .lock()
                    .unwrap()
                    .insert(id, [x as f32, y as f32, z as f32]);
                s.push(Output::Blip(BlipOp::Add {
                    id,
                    pos: [x as f32, y as f32, z as f32],
                }));
                Ok(id)
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetBlipSprite",
            // A style's name or its hash (`GetHashKey(name)`).
            lua.create_function(move |_, (id, sprite): (u32, mlua::Value)| {
                let style = match sprite {
                    mlua::Value::String(n) => am_protocol::joaat(&n.to_str()?),
                    mlua::Value::Integer(h) => h as u32,
                    mlua::Value::Number(h) if h.fract() == 0.0 => h as i64 as u32,
                    _ => return Err(mlua::Error::runtime("a sprite is a style name or hash")),
                };
                if s.blips.lock().unwrap().contains_key(&id) {
                    s.push(Output::Blip(BlipOp::Sprite { id, style }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetBlipColour",
            lua.create_function(move |_, (id, colour): (u32, i64)| {
                let rgb = blip_colour(colour)
                    .ok_or_else(|| mlua::Error::runtime(format!("no blip colour {colour}")))?;
                if s.blips.lock().unwrap().contains_key(&id) {
                    s.push(Output::Blip(BlipOp::Colour { id, rgb }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetBlipScale",
            lua.create_function(move |_, (id, scale): (u32, f64)| {
                if !(0.1..=10.0).contains(&scale) {
                    return Err(mlua::Error::runtime("a blip's scale is 0.1 to 10"));
                }
                if s.blips.lock().unwrap().contains_key(&id) {
                    s.push(Output::Blip(BlipOp::Scale {
                        id,
                        scale: scale as f32,
                    }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "RemoveBlip",
            lua.create_function(move |_, id: u32| {
                if s.blips.lock().unwrap().remove(&id).is_some() {
                    s.push(Output::Blip(BlipOp::Remove { id }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "DoesBlipExist",
            lua.create_function(move |_, id: u32| Ok(s.blips.lock().unwrap().contains_key(&id)))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetBlipCoords",
            lua.create_function(move |_, (id, args): (u32, mlua::MultiValue)| {
                let pos = point(&args)?;
                let mut blips = s.blips.lock().unwrap();
                if let Some(at) = blips.get_mut(&id)
                    && *at != pos
                {
                    *at = pos;
                    drop(blips);
                    s.push(Output::Blip(BlipOp::Coords { id, pos }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetBlipCoords",
            lua.create_function(move |_, id: u32| {
                let p = s.blips.lock().unwrap().get(&id).copied();
                Ok((p.map(|p| p[0]), p.map(|p| p[1]), p.map(|p| p[2])))
            })?,
        )?;
        // Names, as FiveM sets them: a text command put together in parts.
        let s = self.shared.clone();
        g.set(
            "BeginTextCommandSetBlipName",
            lua.create_function(move |_, _kind: Option<String>| {
                *s.blip_text.lock().unwrap() = Some(String::new());
                Ok(())
            })?,
        )?;
        for name in [
            "AddTextComponentString",
            "AddTextComponentSubstringPlayerName",
            "AddTextComponentSubstringPlainText",
        ] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, text: mlua::Value| {
                    let text = match text {
                        mlua::Value::String(t) => t.to_string_lossy(),
                        mlua::Value::Integer(n) => n.to_string(),
                        mlua::Value::Number(n) => n.to_string(),
                        _ => String::new(),
                    };
                    if let Some(t) = s.blip_text.lock().unwrap().as_mut() {
                        t.push_str(&text);
                    }
                    Ok(())
                })?,
            )?;
        }
        let s = self.shared.clone();
        g.set(
            "EndTextCommandSetBlipName",
            lua.create_function(move |_, id: u32| {
                let Some(text) = s.blip_text.lock().unwrap().take() else {
                    return Ok(());
                };
                if s.blips.lock().unwrap().contains_key(&id) {
                    let name: String = text
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(BLIP_NAME_MAX)
                        .collect();
                    s.push(Output::Blip(BlipOp::Name { id, name }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetBlipAsShortRange",
            lua.create_function(move |_, (id, on): (u32, bool)| {
                if s.blips.lock().unwrap().contains_key(&id) {
                    s.push(Output::Blip(BlipOp::ShortRange { id, on }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetBlipAlpha",
            lua.create_function(move |_, (id, alpha): (u32, i64)| {
                if s.blips.lock().unwrap().contains_key(&id) {
                    let alpha = alpha.clamp(0, 255) as u8;
                    s.push(Output::Blip(BlipOp::Alpha { id, alpha }));
                }
                Ok(())
            })?,
        )?;
        // Taken so ported resources run; they change nothing yet.
        for name in [
            "SetBlipDisplay",
            "SetBlipCategory",
            "SetBlipHighDetail",
            "SetBlipPriority",
            "SetBlipFlashes",
            "SetBlipRotation",
            "SetBlipRoute",
            "SetBlipRouteColour",
            "ShowHeadingIndicatorOnBlip",
        ] {
            g.set(name, lua.create_function(|_, _: mlua::MultiValue| Ok(()))?)?;
        }
        lua.load(ENTITY_BLIPS_LUA).set_name("=entityblips").exec()?;
        let s = self.shared.clone();
        g.set(
            "SetAutoRespawnEnabled",
            lua.create_function(move |_, enabled: bool| {
                s.push(Output::AutoRespawn(enabled));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetGameDeathScreenEnabled",
            lua.create_function(move |_, enabled: bool| {
                s.push(Output::DeathScreen(enabled));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "DisplayHud",
            lua.create_function(move |_, on: bool| {
                s.push(Output::DisplayHud(on));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "DisplayRadar",
            lua.create_function(move |_, on: bool| {
                s.push(Output::DisplayRadar(on));
                Ok(())
            })?,
        )?;
        self.install_tabs()?;
        self.install_pause_entries()?;
        let s = self.shared.clone();
        g.set(
            "RegisterKeyMapping",
            lua.create_function(
                move |_, (command, description, mapper, key): (String, String, String, String)| {
                    if command.is_empty()
                        || command.len() > 64
                        || command.contains(char::is_whitespace)
                    {
                        return Err(mlua::Error::runtime(
                            "command names are 1-64 bytes, no spaces",
                        ));
                    }
                    // Only the keyboard: pads have their own buttons in the game.
                    if mapper.eq_ignore_ascii_case("keyboard") && key.len() <= 32 {
                        let description: String = description.chars().take(64).collect();
                        s.push(Output::KeyMapping {
                            command,
                            description,
                            key,
                        });
                    }
                    Ok(())
                },
            )?,
        )?;
        let s = self.shared.clone();
        g.set(
            "ExecuteCommand",
            lua.create_function(move |_, line: String| {
                let line = line.trim();
                if line.is_empty() || line.len() > 256 {
                    return Err(mlua::Error::runtime("command lines are 1-256 bytes"));
                }
                s.push(Output::Command(line.to_owned()));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetPlayerCoords",
            lua.create_function(move |_, (x, y, z): (f32, f32, f32)| {
                if !on_the_map([x, y, z]) {
                    return Err(mlua::Error::runtime("coordinates off the map"));
                }
                s.push(Output::Teleport([x, y, z]));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "IsControlPressed",
            lua.create_function(move |_, name: String| Ok(view(&s).pressed.contains(&name)))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "IsPauseMenuActive",
            lua.create_function(move |_, ()| Ok(view(&s).paused))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "IsPauseMenuOpen",
            // Any menu (the pause menu, the map, the settings), or one by
            // name ("Map", "Settings", "Pause"; any case).
            lua.create_function(move |_, which: Option<String>| {
                let v = view(&s);
                Ok(match which {
                    None => v.paused || !v.menus.is_empty(),
                    Some(name) => v.menus.iter().any(|m| m.eq_ignore_ascii_case(&name)),
                })
            })?,
        )?;
        // `LocalPlayer.state`: this player's bag (nil before joining).
        lua.load(
            r#"
            local GetPlayerServerId, Player = GetPlayerServerId, Player
            LocalPlayer = setmetatable({}, {
                __index = function(_, key)
                    if key == "state" then
                        local id = GetPlayerServerId()
                        if id and id > 0 then
                            return Player(id).state
                        end
                    end
                end,
            })
            "#,
        )
        .set_name("=localplayer")
        .exec()?;
        self.install_local_ped()?;
        self.install_voice()?;

        // UI.
        let s = self.shared.clone();
        g.set(
            "SendNUIMessage",
            lua.create_function(move |_, v: mlua::Value| {
                let json = to_json(&v, 0)?.to_string();
                if json.len() > UI_MESSAGE_MAX {
                    return Err(mlua::Error::RuntimeError("UI message too large".into()));
                }
                s.push(Output::Ui(json));
                Ok(())
            })?,
        )?;
        // The loading screen (FiveM's names): a JSON string or a table for
        // the loading page, and the end of a manual-shutdown page.
        let s = self.shared.clone();
        g.set(
            "SendLoadingScreenMessage",
            lua.create_function(move |_, v: mlua::Value| {
                let json = match &v {
                    mlua::Value::String(t) => {
                        let t = t.to_str()?;
                        serde_json::from_str::<serde_json::Value>(&t)
                            .map_err(|e| mlua::Error::runtime(format!("not JSON: {e}")))?;
                        t.to_string()
                    }
                    _ => to_json(&v, 0)?.to_string(),
                };
                if json.len() > UI_MESSAGE_MAX {
                    return Err(mlua::Error::RuntimeError(
                        "loading screen message too large".into(),
                    ));
                }
                s.push(Output::LoadingMessage(json));
                Ok(true)
            })?,
        )?;
        // The resource's own page (`ui_page`): keyboard and mouse, and the
        // calls it makes back (`fetch("https://<resource>/<name>", …)`).
        let s = self.shared.clone();
        g.set(
            "SetNuiFocus",
            lua.create_function(move |_, (focus, _cursor): (bool, Option<bool>)| {
                s.push(Output::Focus(focus));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "RegisterNUICallback",
            lua.create_function(move |lua, (name, f): (String, Function)| {
                if name.is_empty() || name.len() > 64 {
                    return Err(mlua::Error::runtime("callback names are 1-64 bytes"));
                }
                let key = lua.create_registry_value(f)?;
                s.nui_callbacks.lock().unwrap().insert(name, key);
                Ok(())
            })?,
        )?;
        let res = self.shared.resource.clone();
        g.set(
            "GetParentResourceName",
            lua.create_function(move |_, ()| Ok(res.clone()))?,
        )?;
        for name in ["ShutdownLoadingScreen", "ShutdownLoadingScreenNui"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| {
                    s.push(Output::LoadingShutdown);
                    Ok(())
                })?,
            )?;
        }

        // Console commands (F8).
        let s = self.shared.clone();
        g.set(
            "RegisterCommand",
            lua.create_function(move |lua, (name, f): (String, Function)| {
                if name.is_empty() || name.len() > 64 || name.contains(char::is_whitespace) {
                    return Err(mlua::Error::runtime("bad command name"));
                }
                let key = lua.create_registry_value(f)?;
                s.commands
                    .lock()
                    .unwrap()
                    .insert(name.to_ascii_lowercase(), key);
                Ok(())
            })?,
        )?;

        // Events.
        let s = self.shared.clone();
        g.set(
            "TriggerEvent",
            lua.create_function(move |_, (name, args): (String, MultiValue)| {
                let args = args
                    .iter()
                    .map(|v| am_script_lua::to_value(v, 0))
                    .collect::<mlua::Result<Vec<_>>>()?;
                s.push(Output::LocalEvent { name, args });
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "TriggerServerEvent",
            lua.create_function(move |_, (name, args): (String, MultiValue)| {
                let args = args
                    .iter()
                    .map(|v| am_script_lua::to_value(v, 0))
                    .collect::<mlua::Result<Vec<_>>>()?;
                s.push(Output::ServerEvent { name, args });
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "AddEventHandler",
            lua.create_function(move |lua, (name, f): (String, Function)| {
                let key = lua.create_registry_value(f)?;
                s.handlers
                    .lock()
                    .unwrap()
                    .entry(name)
                    .or_default()
                    .push(key);
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "RegisterNetEvent",
            lua.create_function(move |lua, (name, f): (String, Option<Function>)| {
                s.net_events.lock().unwrap().insert(name.clone());
                if let Some(f) = f {
                    let key = lua.create_registry_value(f)?;
                    s.handlers
                        .lock()
                        .unwrap()
                        .entry(name)
                        .or_default()
                        .push(key);
                }
                Ok(())
            })?,
        )?;
        Ok(())
    }

    /// The settings tab functions (`tabs`): `AddSettingsTab`,
    /// `RemoveSettingsTab`, `GetSettingsValue`, `SetSettingsValue`.
    fn install_tabs(&self) -> Result<()> {
        let lua = &self.lua;
        let g = lua.globals();
        let s = self.shared.clone();
        g.set(
            "AddSettingsTab",
            lua.create_function(move |_, (id, label, sections): (String, String, Table)| {
                let mut tab = tabs::tab_from_lua(&id, &label, &sections)?;
                let mut all = s.tabs.lock().unwrap();
                if !all.contains_key(&id) && all.len() >= tabs::TABS_MAX {
                    return Err(mlua::Error::runtime(format!(
                        "a resource has at most {} settings tabs",
                        tabs::TABS_MAX
                    )));
                }
                // What the player picked before, on this server.
                {
                    let saved = s.saved.lock().unwrap().clone();
                    let saved = saved.lock().unwrap();
                    let rows: Vec<String> = tab
                        .sections
                        .iter()
                        .flat_map(|sec| &sec.rows)
                        .map(|r| r.id.clone())
                        .collect();
                    for row in rows {
                        if let Some(v) = saved.get(&s.resource, &id, &row) {
                            tab.set(&row, v);
                        }
                    }
                }
                all.insert(id, tab.clone());
                drop(all);
                s.push(Output::Tab(tabs::TabOp::Set(tab)));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "RemoveSettingsTab",
            lua.create_function(move |_, id: String| {
                if s.tabs.lock().unwrap().remove(&id).is_some() {
                    s.push(Output::Tab(tabs::TabOp::Remove { tab: id }));
                }
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetSettingsValue",
            lua.create_function(move |_, (tab, row): (String, String)| {
                Ok(s.tabs
                    .lock()
                    .unwrap()
                    .get(&tab)
                    .and_then(|t| t.row(&row))
                    .map_or(mlua::Value::Nil, |r| tabs::value_to_lua(&r.kind, r.value)))
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "SetSettingsValue",
            lua.create_function(move |_, (tab, row, v): (String, String, mlua::Value)| {
                let mut all = s.tabs.lock().unwrap();
                let t = all
                    .get_mut(&tab)
                    .ok_or_else(|| mlua::Error::runtime(format!("no settings tab {tab:?}")))?;
                let kind = t
                    .row(&row)
                    .ok_or_else(|| mlua::Error::runtime(format!("no row {row:?} in {tab:?}")))?
                    .kind
                    .clone();
                let value = tabs::value_from_lua(&kind, &v)?;
                if t.set(&row, value) {
                    drop(all);
                    s.push(Output::Tab(tabs::TabOp::Value { tab, row, value }));
                }
                Ok(())
            })?,
        )?;
        Ok(())
    }

    /// The pause menu functions (`pause`): `AddPauseMenuEntry`,
    /// `RemovePauseMenuEntry`.
    fn install_pause_entries(&self) -> Result<()> {
        let lua = &self.lua;
        let g = lua.globals();
        let s = self.shared.clone();
        g.set(
            "AddPauseMenuEntry",
            lua.create_function(move |_, (id, label): (String, String)| {
                tabs::check_id(&id).map_err(mlua::Error::runtime)?;
                let label = pause::label(&label).map_err(mlua::Error::runtime)?;
                let mut all = s.pause_entries.lock().unwrap();
                if !all.contains(&id) {
                    if all.len() >= pause::ENTRIES_MAX {
                        return Err(mlua::Error::runtime(format!(
                            "a resource has at most {} pause menu entries",
                            pause::ENTRIES_MAX
                        )));
                    }
                    all.push(id.clone());
                }
                drop(all);
                s.push(Output::PauseEntry(pause::EntryOp::Set { id, label }));
                Ok(())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "RemovePauseMenuEntry",
            lua.create_function(move |_, id: String| {
                let mut all = s.pause_entries.lock().unwrap();
                if let Some(i) = all.iter().position(|e| *e == id) {
                    all.remove(i);
                    drop(all);
                    s.push(Output::PauseEntry(pause::EntryOp::Remove { id }));
                }
                Ok(())
            })?,
        )?;
        Ok(())
    }

    /// The player picked this resource's pause menu entry `id`: the
    /// resource hears `americanm:pauseMenuEntry(id)`. Nothing for an id it
    /// no longer has.
    pub fn pause_entry_picked(&mut self, id: &str) -> Vec<Output> {
        if !self
            .shared
            .pause_entries
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == id)
        {
            return Vec::new();
        }
        self.local_event(pause::PICKED_EVENT, &[Value::Str(id.to_owned())])
    }

    /// Where the player's picks on settings tabs are kept (one store for
    /// the server's session); set before the scripts run.
    pub fn set_saved_tabs(&self, saved: tabs::SavedTabs) {
        *self.shared.saved.lock().unwrap() = saved;
    }

    /// The player changed a row of one of this resource's tabs (`value`;
    /// `None`: picked a button): the value is kept and saved, and the
    /// resource hears `americanm:settingChanged(tab, row, value)`.
    pub fn settings_changed(&mut self, tab: &str, row: &str, value: Option<u32>) -> Vec<Output> {
        let kind = {
            let mut all = self.shared.tabs.lock().unwrap();
            let Some(t) = all.get_mut(tab) else {
                return Vec::new();
            };
            let Some(kind) = t.row(row).map(|r| r.kind.clone()) else {
                return Vec::new();
            };
            match (value, &kind) {
                (None, tabs::RowKind::Button) => {}
                (Some(v), k) if !matches!(k, tabs::RowKind::Button) => {
                    if !t.set(row, v) {
                        // Out of range, or what it already was.
                        return Vec::new();
                    }
                    let saved = self.shared.saved.lock().unwrap().clone();
                    saved
                        .lock()
                        .unwrap()
                        .set(&self.shared.resource, tab, row, v);
                }
                _ => return Vec::new(),
            }
            kind
        };
        let args = [
            Value::Str(tab.to_owned()),
            Value::Str(row.to_owned()),
            tabs::value_to_arg(&kind, value),
        ];
        self.local_event(tabs::CHANGED_EVENT, &args)
    }

    fn arm(&self) {
        *self.shared.deadline.lock().unwrap() = Instant::now() + CALL_BUDGET;
    }

    fn take(&self) -> Vec<Output> {
        std::mem::take(&mut *self.shared.out.lock().unwrap())
    }

    /// Runs one script file's top level (it typically starts threads):
    /// Lua, or JavaScript for `.js` files.
    pub fn exec(&mut self, chunk_name: &str, source: &str) -> Result<Vec<Output>> {
        self.arm();
        let ext = chunk_name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "js" || ext == "mjs" {
            if self.js.is_none() {
                self.js =
                    Some(am_script_js::JsResource::new(&self.lua).map_err(|e| Error::Js(e.0))?);
            }
            if let Some(js) = &self.js {
                js.exec(chunk_name, source).map_err(|e| Error::Js(e.0))?;
            }
            return Ok(self.take());
        }
        self.lua
            .load(source)
            .set_name(format!("@{}/{chunk_name}", self.shared.resource))
            .set_mode(mlua::ChunkMode::Text)
            .exec()?;
        Ok(self.take())
    }

    /// Resumes every thread that is due, with `view` as the game state.
    pub fn tick(&mut self, now: Instant, view: &GameView) -> Vec<Output> {
        *self.shared.view.lock().unwrap() = view.clone();
        let shared = self.shared.clone();
        self.threads.resume_due(
            &self.lua,
            now,
            || *shared.deadline.lock().unwrap() = Instant::now() + CALL_BUDGET,
            |e| {
                shared.push(Output::Log(format!(
                    "[{}] thread stopped: {e}",
                    shared.resource
                )))
            },
        );
        self.take()
    }

    /// An event from the server (only those the script registered with
    /// `RegisterNetEvent` are delivered).
    pub fn server_event(&mut self, name: &str, args: &[Value]) -> Vec<Output> {
        if !self.shared.net_events.lock().unwrap().contains(name) {
            return Vec::new();
        }
        self.local_event(name, args)
    }

    /// Whether this resource registered the console command `name`.
    pub fn has_command(&self, name: &str) -> bool {
        self.shared
            .commands
            .lock()
            .unwrap()
            .contains_key(&name.to_ascii_lowercase())
    }

    /// Runs a console command this resource registered, as FiveM calls it:
    /// `(source, args, raw)` with source 0.
    pub fn command(&mut self, name: &str, args: &[String], raw: &str) -> Vec<Output> {
        let f: Option<Function> = self
            .shared
            .commands
            .lock()
            .unwrap()
            .get(&name.to_ascii_lowercase())
            .and_then(|k| self.lua.registry_value(k).ok());
        if let Some(f) = f {
            self.arm();
            if let Err(e) = f.call::<()>((0, args.to_vec(), raw)) {
                self.shared.push(Output::Log(format!(
                    "[{}] command {name}: {e}",
                    self.shared.resource
                )));
            }
        }
        self.take()
    }

    /// The resource's page called `name` with `data` (JSON): runs its
    /// `RegisterNUICallback` handler as `fn(data, cb)`; `cb(result)` answers
    /// call `id`. With no such handler, or a handler that fails, the page
    /// gets `null` so its call does not hang.
    pub fn nui_callback(&mut self, name: &str, data: &str, id: u64) -> Vec<Output> {
        let f: Option<Function> = self
            .shared
            .nui_callbacks
            .lock()
            .unwrap()
            .get(name)
            .and_then(|k| self.lua.registry_value(k).ok());
        let answered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Some(f) = f {
            self.arm();
            let run = || -> mlua::Result<()> {
                let json: serde_json::Value =
                    serde_json::from_str(data).unwrap_or(serde_json::Value::Null);
                let arg = from_json(&self.lua, &json, 0)?;
                let (s, done) = (self.shared.clone(), answered.clone());
                let cb = self.lua.create_function(move |_, v: mlua::Value| {
                    if !done.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        let json = to_json(&v, 0)?.to_string();
                        if json.len() > UI_MESSAGE_MAX {
                            return Err(mlua::Error::runtime("callback result too large"));
                        }
                        s.push(Output::NuiReply { id, json });
                    }
                    Ok(())
                })?;
                f.call::<()>((arg, cb))
            };
            if let Err(e) = run() {
                self.shared.push(Output::Log(format!(
                    "[{}] NUI callback {name}: {e}",
                    self.shared.resource
                )));
            }
        }
        // A handler may answer later (from a thread); none at all answers
        // now.
        if !self.shared.nui_callbacks.lock().unwrap().contains_key(name)
            && !answered.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            self.shared.push(Output::NuiReply {
                id,
                json: "null".into(),
            });
        }
        self.take()
    }

    /// Runs the handlers of an event from this client (`TriggerEvent`, in
    /// this resource or another).
    pub fn local_event(&mut self, name: &str, args: &[Value]) -> Vec<Output> {
        let fns: Vec<Function> = self
            .shared
            .handlers
            .lock()
            .unwrap()
            .get(name)
            .map(|v| {
                v.iter()
                    .filter_map(|k| self.lua.registry_value(k).ok())
                    .collect()
            })
            .unwrap_or_default();
        for f in fns {
            self.arm();
            let call = args
                .iter()
                .map(|v| am_script_lua::from_value(&self.lua, v))
                .collect::<mlua::Result<Vec<_>>>()
                .and_then(|a| f.call::<()>(MultiValue::from_vec(a)));
            if let Err(e) = call {
                self.shared.push(Output::Log(format!(
                    "[{}] event {name}: {e}",
                    self.shared.resource
                )));
            }
        }
        self.take()
    }

    /// Runs the state bag change handlers for one change the server sent
    /// (already in the store).
    pub fn state_changed(&mut self, bag: &str, key: &str, value: &Value) -> Vec<Output> {
        self.arm();
        if let Err(e) =
            am_script_lua::store::notify(&self.lua, &self.state_handlers, bag, key, value)
        {
            self.shared.push(Output::Log(format!(
                "[{}] state bag handler: {e}",
                self.shared.resource
            )));
        }
        self.take()
    }

    /// `exports`, shared with this client's other resources.
    /// The resource functions (`GetResourceState`, `LoadResourceFile`, ...),
    /// backed by `host`.
    pub fn install_resources(&self, host: Arc<dyn am_script_lua::ResourceHost>) -> Result<()> {
        Ok(am_script_lua::install_resource_api(&self.lua, host)?)
    }

    pub fn install_exports(&self, exports: am_script_lua::exports::SharedExports) -> Result<()> {
        let shared = self.shared.clone();
        let arm = std::sync::Arc::new(move || {
            *shared.deadline.lock().unwrap() = Instant::now() + CALL_BUDGET
        });
        Ok(am_script_lua::exports::install(
            &self.lua,
            &self.shared.resource,
            exports,
            arm,
        )?)
    }

    /// The entity functions (`GetAllVehicles`, `GetEntityCoords`, ...) over
    /// this client's copy of the server's entities.
    pub fn install_entities(
        &self,
        host: std::sync::Arc<dyn am_script_lua::EntityHost>,
    ) -> Result<()> {
        am_script_lua::install_entity_api(&self.lua, host)?;
        // The entity functions were replaced: the local ped goes on top again.
        self.install_local_ped()
    }

    /// FiveM's names for the local player's character: `PlayerPedId()` is a
    /// handle above every server entity id (those are 16-bit), and the
    /// entity functions answer for it from the game view.
    fn install_local_ped(&self) -> Result<()> {
        // What killed this player while it is dead: "self", or "player" with
        // the server id and whether their car hit; else nothing.
        let s = self.shared.clone();
        let killer = self.lua.create_function(move |_, ()| {
            let v = s.view.lock().unwrap().clone();
            Ok(match v.killer.filter(|_| v.dead) {
                Some(Killer::Itself) => (Some("self"), None, false),
                Some(Killer::Player { id, in_vehicle }) => (Some("player"), Some(id), in_vehicle),
                _ => (None, None, false),
            })
        })?;
        // Where another player in scope is: x, y, z, heading, or nothing.
        let s = self.shared.clone();
        let place = self.lua.create_function(move |_, id: i64| {
            let v = s.view.lock().unwrap();
            let at = v.places.iter().find(|p| i64::from(p.0) == id);
            Ok((
                at.map(|a| a.1[0]),
                at.map(|a| a.1[1]),
                at.map(|a| a.1[2]),
                at.map(|a| a.2),
            ))
        })?;
        // Another player's health, armour and death, once their game said.
        let s = self.shared.clone();
        let vitals = self.lua.create_function(move |_, id: i64| {
            let v = s.view.lock().unwrap();
            let at = v.vitals.iter().find(|p| i64::from(p.0) == id).map(|p| p.1);
            Ok((
                at.map(|a| a.health),
                at.map(|a| a.armour),
                at.map(|a| a.dead),
            ))
        })?;
        self.lua
            .load(LOCAL_PED_LUA)
            .set_name("=localped")
            .call::<()>((killer, place, vitals))?;
        am_script_lua::compat::coords_as_vectors(
            &self.lua,
            &[
                "GetEntityCoords",
                "GetGameplayCamCoord",
                "GetFinalRenderedCamCoord",
                "GetGameplayCamRot",
                "GetFinalRenderedCamRot",
                "GetBlipCoords",
                "GetBlipInfoIdCoord",
            ],
        )?;
        Ok(())
    }

    /// Voice chat (FiveM's names where they mean the same). Players are
    /// given as elsewhere: 0 (or nothing) is this player, others by their
    /// server id.
    fn install_voice(&self) -> Result<()> {
        let lua = &self.lua;
        let g = lua.globals();
        let who = |v: &GameView, index: Option<i64>| -> u32 {
            match index {
                None | Some(0) | Some(-1) => v.server_id,
                Some(i) => u32::try_from(i).unwrap_or(u32::MAX),
            }
        };
        for name in ["NetworkIsPlayerTalking", "MumbleIsPlayerTalking"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, index: Option<i64>| {
                    let v = s.view.lock().unwrap();
                    let id = who(&v, index);
                    Ok(id != 0 && v.voice.talking.contains(&id))
                })?,
            )?;
        }
        for name in [
            "NetworkSetTalkerProximity",
            "MumbleSetTalkerProximity",
            "MumbleSetAudioInputDistance",
        ] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, distance: f32| {
                    if !distance.is_finite() || distance < 0.0 {
                        return Err(mlua::Error::runtime("distance must be 0 or more"));
                    }
                    let d = distance.min(am_protocol::limits::VOICE_RANGE_MAX);
                    s.view.lock().unwrap().voice.proximity = d;
                    s.push(Output::Voice(VoiceRequest::Proximity(d)));
                    Ok(())
                })?,
            )?;
        }
        for name in [
            "NetworkGetTalkerProximity",
            "MumbleGetTalkerProximity",
            "MumbleGetAudioInputDistance",
        ] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| Ok(s.view.lock().unwrap().voice.proximity))?,
            )?;
        }
        let s = self.shared.clone();
        g.set(
            "NetworkSetVoiceActive",
            lua.create_function(move |_, on: bool| {
                s.push(Output::Voice(VoiceRequest::Active(on)));
                Ok(())
            })?,
        )?;
        for name in ["MumbleIsConnected", "NetworkIsVoiceActive"] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| Ok(s.view.lock().unwrap().voice.connected))?,
            )?;
        }
        for name in [
            "MumbleSetVolumeOverride",
            "MumbleSetVolumeOverrideByServerId",
        ] {
            let s = self.shared.clone();
            g.set(
                name,
                lua.create_function(move |_, (index, volume): (i64, f32)| {
                    let player = {
                        let v = s.view.lock().unwrap();
                        who(&v, Some(index))
                    };
                    let volume = (volume.is_finite() && volume >= 0.0).then(|| volume.min(1.0));
                    s.push(Output::Voice(VoiceRequest::Volume { player, volume }));
                    Ok(())
                })?,
            )?;
        }
        Ok(())
    }

    pub fn threads(&self) -> usize {
        self.threads.count()
    }

    pub fn memory_used(&self) -> usize {
        self.lua.used_memory()
    }
}

/// See [`ClientScript::install_local_ped`]. Ids other than the local ped's
/// go to the entity functions underneath (nil/false/0 without them).
const LOCAL_PED_LUA: &str = r#"
local PED = 65536
local coords, heading, speed = GetPlayerCoords, GetPlayerHeading, GetPlayerSpeed
local in_vehicle, set_coords = IsPlayerInVehicle, SetPlayerCoords
local dead = IsPlayerDead
local health, set_health = GetPlayerHealth, SetPlayerHealth
local function over(name, mine, none)
    local other = rawget(_G, name)
    _G[name] = function(id, ...)
        if id == PED then
            return mine(...)
        elseif other then
            return other(id, ...)
        end
        return none
    end
end
-- Other players' characters: OTHERS + their server id, while in scope.
local OTHERS = 131072
local killer, place, vitals_of = ...
function PlayerPedId() return PED end
-- The local player: as in `GetPlayerServerId(PlayerId())`.
function PlayerId() return 0 end
function GetPlayerPed(player)
    if player == -1 or player == 0 then return PED end
    if math.type(player) == "integer" and player > 0 and NetworkIsPlayerActive(player) then
        return OTHERS + player
    end
    return 0
end
function NetworkGetPlayerIndexFromPed(ped)
    if ped == PED then return 0 end
    if math.type(ped) == "integer" and ped > OTHERS and NetworkIsPlayerActive(ped - OTHERS) then
        return ped - OTHERS
    end
    return -1
end
function IsPedAPlayer(ped) return NetworkGetPlayerIndexFromPed(ped) ~= -1 end
-- Only the local player's own death is known: its own ped after a fall or
-- the like, the ped of the player who killed it, else 0.
function GetPedSourceOfDeath(ped)
    if ped ~= PED then return 0 end
    local kind, id = killer()
    if kind == "self" then return PED end
    if kind == "player" then return OTHERS + id end
    return 0
end
over("DoesEntityExist", function() return (coords()) ~= nil end, false)
over("GetEntityCoords", coords)
-- Degrees, 0 north, counter-clockwise, as FiveM's.
over("GetEntityHeading", function() return math.deg(heading()) % 360 end)
over("GetEntitySpeed", speed, 0.0)
over("GetEntityType", function() return 1 end, 0)
over("IsPedInAnyVehicle", in_vehicle, false)
-- Of other players, only the one who killed this player is known: whether
-- it was their car that hit.
local ped_in_vehicle = IsPedInAnyVehicle
function IsPedInAnyVehicle(ped, ...)
    local kind, id, car = killer()
    if kind == "player" and ped == OTHERS + id then return car end
    return ped_in_vehicle(ped, ...)
end
over("IsEntityDead", function() return dead() end, false)
over("IsPedDeadOrDying", function() return dead() end, false)
over("GetEntityHealth", function() return health() or 0 end, 0)
function SetEntityHealth(id, h)
    if id ~= PED then error("a client can only set its own ped's health (PlayerPedId())", 2) end
    set_health(h)
end
function SetEntityCoords(id, x, y, z)
    if id ~= PED then error("a client can only move its own ped (PlayerPedId())", 2) end
    set_coords(x, y, z)
end
-- Other players' characters while in scope: where their client last said
-- they were.
local function others(name, f)
    local under = rawget(_G, name)
    _G[name] = function(id, ...)
        if math.type(id) == "integer" and id > OTHERS then
            local x, y, z, h = place(id - OTHERS)
            if x then return f(x, y, z, h) end
        end
        if under then return under(id, ...) end
    end
end
others("DoesEntityExist", function() return true end)
others("GetEntityCoords", function(x, y, z) return x, y, z end)
others("GetEntityHeading", function(_, _, _, h) return math.deg(h) % 360 end)
others("GetEntityType", function() return 1 end)
-- Their health, as their game said.
local function other_vitals(name, f)
    local under = rawget(_G, name)
    _G[name] = function(id, ...)
        if math.type(id) == "integer" and id > OTHERS then
            local h, a, d = vitals_of(id - OTHERS)
            if h then return f(h, a, d) end
        end
        if under then return under(id, ...) end
    end
end
other_vitals("GetEntityHealth", function(h) return h end)
other_vitals("GetPedArmour", function(_, a) return a end)
other_vitals("IsEntityDead", function(_, _, d) return d end)
other_vitals("IsPedDeadOrDying", function(_, _, d) return d end)
"#;

/// Blips that follow an entity (FiveM's names): a blip at the entity's
/// place, moved after it a few times a second and removed when the entity
/// is gone from this client (deleted, or out of scope).
const ENTITY_BLIPS_LUA: &str = r#"
local followed = {}
local running = false
local add, remove, exists, move = AddBlipForCoord, RemoveBlip, DoesBlipExist, SetBlipCoords
local function follow()
    while next(followed) do
        for blip, entity in pairs(followed) do
            if not exists(blip) then
                followed[blip] = nil
            elseif not DoesEntityExist(entity) then
                followed[blip] = nil
                remove(blip)
            else
                local c = GetEntityCoords(entity)
                if c then move(blip, c) end
            end
        end
        Wait(200)
    end
    running = false
end
function AddBlipForEntity(entity)
    if not DoesEntityExist(entity) then return 0 end
    local c = GetEntityCoords(entity)
    if not c then return 0 end
    local blip = add(c.x, c.y, c.z)
    followed[blip] = entity
    if not running then
        running = true
        CreateThread(follow)
    end
    return blip
end
function GetBlipFromEntity(entity)
    for blip, e in pairs(followed) do
        if e == entity and exists(blip) then return blip end
    end
    return 0
end
function GetBlipInfoIdEntityIndex(blip) return followed[blip] or 0 end
GetBlipInfoIdCoord = GetBlipCoords
"#;

/// The day of the week of a date (0 is Sunday).
fn weekday(year: i64, month: i64, day: i64) -> u32 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    // 1970-01-01 was a Thursday.
    (days + 4).rem_euclid(7) as u32
}

/// A point given as x, y, z or as a vector.
fn point(args: &mlua::MultiValue) -> mlua::Result<[f32; 3]> {
    let num = |v: Option<&mlua::Value>| -> Option<f32> {
        match v? {
            mlua::Value::Integer(i) => Some(*i as f32),
            mlua::Value::Number(n) => Some(*n as f32),
            _ => None,
        }
    };
    let p = match args.front() {
        Some(mlua::Value::Table(t)) => [
            t.raw_get::<f32>("x").ok(),
            t.raw_get::<f32>("y").ok(),
            t.raw_get::<f32>("z").ok(),
        ],
        _ => [num(args.front()), num(args.get(1)), num(args.get(2))],
    };
    match p {
        [Some(x), Some(y), Some(z)] if x.is_finite() && y.is_finite() && z.is_finite() => {
            Ok([x, y, z])
        }
        _ => Err(mlua::Error::runtime("expected x, y, z or a vector3")),
    }
}

fn display(v: &mlua::Value) -> String {
    match v {
        mlua::Value::Nil => "nil".into(),
        mlua::Value::Boolean(b) => b.to_string(),
        mlua::Value::Integer(i) => i.to_string(),
        mlua::Value::Number(n) => n.to_string(),
        mlua::Value::String(s) => s.to_string_lossy(),
        // A vector (or anything else that says how it is written).
        mlua::Value::Table(t) => t
            .metatable()
            .and_then(|m| m.get::<mlua::Function>("__tostring").ok())
            .and_then(|f| f.call::<String>(t.clone()).ok())
            .unwrap_or_else(|| "<table>".into()),
        other => format!("<{}>", other.type_name()),
    }
}

/// JSON from a page to Lua: arrays become lists (1..n), objects tables.
pub fn from_json(lua: &Lua, v: &serde_json::Value, depth: usize) -> mlua::Result<mlua::Value> {
    use serde_json::Value as J;
    if depth > 16 {
        return Err(mlua::Error::runtime("page data nested too deep"));
    }
    Ok(match v {
        J::Null => mlua::Value::Nil,
        J::Bool(b) => mlua::Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => mlua::Value::Integer(i),
            None => mlua::Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => mlua::Value::String(lua.create_string(s)?),
        J::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, from_json(lua, x, depth + 1)?)?;
            }
            mlua::Value::Table(t)
        }
        J::Object(o) => {
            let t = lua.create_table_with_capacity(0, o.len())?;
            for (k, x) in o {
                t.raw_set(k.as_str(), from_json(lua, x, depth + 1)?)?;
            }
            mlua::Value::Table(t)
        }
    })
}

/// Lua to JSON for UI messages: a table with keys exactly 1..n is an array,
/// any other table an object (keys as strings); functions cannot cross.
pub fn to_json(v: &mlua::Value, depth: usize) -> mlua::Result<serde_json::Value> {
    use serde_json::Value as J;
    if depth > 16 {
        return Err(mlua::Error::RuntimeError(
            "UI message nested too deep".into(),
        ));
    }
    Ok(match v {
        mlua::Value::Nil => J::Null,
        mlua::Value::Boolean(b) => J::Bool(*b),
        mlua::Value::Integer(i) => J::from(*i),
        mlua::Value::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        mlua::Value::String(s) => J::String(s.to_string_lossy()),
        mlua::Value::Table(t) => {
            let n = t.raw_len();
            let pairs: Vec<(mlua::Value, mlua::Value)> =
                t.clone().pairs().collect::<mlua::Result<_>>()?;
            if n > 0 && pairs.len() == n {
                let mut arr = Vec::with_capacity(n);
                for i in 1..=n {
                    arr.push(to_json(&t.raw_get(i)?, depth + 1)?);
                }
                J::Array(arr)
            } else {
                let mut obj = serde_json::Map::new();
                for (k, val) in pairs {
                    let key = match k {
                        mlua::Value::String(s) => s.to_string_lossy(),
                        mlua::Value::Integer(i) => i.to_string(),
                        mlua::Value::Number(n) => n.to_string(),
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "UI message keys must be strings or numbers, not {}",
                                other.type_name()
                            )));
                        }
                    };
                    obj.insert(key, to_json(&val, depth + 1)?);
                }
                J::Object(obj)
            }
        }
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "a {} cannot be sent to the UI",
                other.type_name()
            )));
        }
    })
}

/// Finite and inside the game's world (with room to spare).
fn on_the_map(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
        && p[0].abs() < 20_000.0
        && p[1].abs() < 20_000.0
        && (-500.0..5_000.0).contains(&p[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driving() -> GameView {
        GameView {
            server_id: 3,
            pos: Some([10.0, 20.0, 3.0]),
            heading: 0.5,
            speed: 25.0,
            seat: Some(Seat::Driver),
            dead: false,
            killer: None,
            health: Some(130.0),
            paused: false,
            menus: Vec::new(),
            pressed: vec!["horn".into()],
            players: vec![(3, "Me".into())],
            places: Vec::new(),
            vitals: Vec::new(),
            voice: VoiceView::default(),
            camera: None,
            clock: None,
            weather: None,
        }
    }

    /// As read in the game: behind the player, looking north and 8 degrees
    /// down, in a 926 x 540 window.
    fn camera() -> Camera {
        Camera {
            pos: [-1820.1, -2006.7, 5.59],
            axes: [
                [1.0, 0.0, 0.0],
                [0.0, 0.9903, -0.1392],
                [0.0, 0.1392, 0.9903],
            ],
            fov: 49.55,
            aspect: 926.0 / 540.0,
        }
    }

    #[test]
    fn the_camera_projects_like_the_game_draws() {
        let c = camera();
        // The player's root, drawn at her hips (375, 367 of 926 x 540 then).
        let [x, y] = c.to_screen([-1820.5, -2004.5, 4.9]).unwrap();
        assert!((x * 926.0 - 361.0).abs() < 8.0, "{x}");
        assert!((y * 540.0 - 367.0).abs() < 8.0, "{y}");
        // Straight ahead is the middle; behind is nowhere.
        let ahead = [c.pos[0], c.pos[1] + 9.903, c.pos[2] - 1.392];
        let [x, y] = c.to_screen(ahead).unwrap();
        assert!((x - 0.5).abs() < 1e-4 && (y - 0.5).abs() < 1e-4);
        assert_eq!(c.to_screen([c.pos[0], c.pos[1] - 5.0, c.pos[2]]), None);
        let [pitch, roll, yaw] = c.rotation();
        assert!((pitch + 8.0).abs() < 0.1 && roll.abs() < 0.01 && yaw.abs() < 0.01);
        let west = Camera {
            axes: [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            ..c
        };
        assert!((west.rotation()[2] - 90.0).abs() < 0.01);
    }

    #[test]
    fn scripts_read_the_camera_and_project_points() {
        let mut s = ClientScript::new("cam").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                local at = GetGameplayCamCoord()
                local rot = GetFinalRenderedCamRot(2)
                local on, x, y = World3dToScreen2d(-1820.1, -1996.797, 4.198)
                local on2, x2 = GetScreenCoordFromWorldCoord(vector3(-1820.1, -2016.7, 5.59))
                print(type(at), math.floor(at.y), math.floor(rot.x), math.floor(GetGameplayCamFov()),
                      on, math.floor(x * 100 + 0.5), math.floor(y * 100 + 0.5), on2, x2)
                print(pcall(World3dToScreen2d, "a"))
            end)
            "#,
        )
        .unwrap();
        let view = GameView {
            camera: Some(camera()),
            ..driving()
        };
        let out = s.tick(Instant::now(), &view);
        let log = |i: usize| match &out[i] {
            Output::Log(t) => t.clone(),
            o => panic!("{o:?}"),
        };
        assert_eq!(log(0), "[cam] vector3	-2007	-9	49	true	50	50	false	-1");
        assert!(log(1).starts_with("[cam] false"), "{}", log(1));
        let mut none = ClientScript::new("nocam").unwrap();
        none.exec(
            "b.lua",
            "CreateThread(function() print(GetGameplayCamCoord(), World3dToScreen2d(1, 2, 3)) end)",
        )
        .unwrap();
        let out = none.tick(Instant::now(), &driving());
        assert_eq!(
            out[0],
            Output::Log("[nocam] vector3(0.0, 0.0, 0.0)	false	-1	-1".into())
        );
    }

    #[test]
    fn javascript_client_scripts_use_the_same_api() {
        let mut s = ClientScript::new("jshud").unwrap();
        s.exec(
            "client.js",
            r#"
            onNet("hud:show", (kmh) => SendNUIMessage({ kmh: kmh * 2 }));
            setTick(() => { if (IsPlayerInVehicle()) emitNet("hud:driving", GetPlayerVehicleSeat()); });
            "#,
        )
        .unwrap();
        let out = s.server_event("hud:show", &[Value::Int(45)]);
        let Some(Output::Ui(json)) = out.first() else {
            panic!("{out:?}")
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(json).unwrap()["kmh"],
            90
        );
        let t0 = Instant::now();
        let mut sent = s.tick(t0, &driving());
        sent.extend(s.tick(t0 + Duration::from_millis(20), &driving()));
        assert!(
            sent.iter()
                .any(|o| matches!(o, Output::ServerEvent { name, args }
                if name == "hud:driving" && args == &[Value::Str("driver".into())])),
            "{sent:?}"
        );
    }

    #[test]
    fn threads_wait_and_send_ui_messages() {
        let mut s = ClientScript::new("carhud").unwrap();
        s.exec(
            "client.lua",
            r#"
            CreateThread(function()
                while true do
                    if IsPlayerInVehicle() then
                        SendNUIMessage({ show = true, kmh = math.floor(GetPlayerSpeed() * 3.6),
                                         seat = GetPlayerVehicleSeat() })
                    end
                    Wait(100)
                end
            end)
            "#,
        )
        .unwrap();
        let t0 = Instant::now();
        let out = s.tick(t0, &driving());
        assert_eq!(out.len(), 1, "{out:?}");
        let Output::Ui(json) = &out[0] else {
            panic!("{out:?}")
        };
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v["kmh"], 90);
        assert_eq!(v["seat"], "driver");
        assert_eq!(v["show"], true);
        // Not due again until 100 ms have passed.
        assert!(
            s.tick(t0 + Duration::from_millis(50), &driving())
                .is_empty()
        );
        assert_eq!(s.tick(t0 + Duration::from_millis(101), &driving()).len(), 1);
        assert_eq!(s.threads(), 1);
    }

    #[test]
    fn fivem_local_ped_names_answer_from_the_game_view() {
        let mut s = ClientScript::new("compat").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                local ped = PlayerPedId()
                local at = GetEntityCoords(ped)
                print(ped == GetPlayerPed(-1), GetPlayerServerId(PlayerId()), at.x, at.z,
                      math.floor(GetEntityHeading(ped) + 0.5), GetEntitySpeed(ped),
                      IsPedInAnyVehicle(ped, false), GetEntityType(ped), DoesEntityExist(ped),
                      GetEntityCoords(5), DoesEntityExist(5), GetEntityType(5))
                SetEntityCoords(ped, 1, 2, 3)
                print(pcall(SetEntityCoords, 5, 1, 2, 3))
            end)
            "#,
        )
        .unwrap();
        let out = s.tick(Instant::now(), &driving());
        let log = |i: usize| match &out[i] {
            Output::Log(t) => t.clone(),
            o => panic!("{o:?}"),
        };
        assert_eq!(
            log(0),
            "[compat] true	3	10	3	29	25	true	1	true	vector3(0.0, 0.0, 0.0)	false	0"
        );
        assert_eq!(out[1], Output::Teleport([1.0, 2.0, 3.0]));
        assert!(log(2).contains("false") && log(2).contains("own ped"));
    }

    #[test]
    fn death_answers_for_the_local_ped_only() {
        let mut s = ClientScript::new("deaths").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                while true do
                    local ped = PlayerPedId()
                    print(IsEntityDead(ped), IsPedDeadOrDying(ped, true), IsPlayerDead(PlayerId()),
                          IsPlayerDead(), IsPlayerDead(4), IsEntityDead(5), IsPedDeadOrDying(5, true))
                    Wait(0)
                end
            end)
            "#,
        )
        .unwrap();
        let t0 = Instant::now();
        let alive = s.tick(t0, &GameView::default());
        assert_eq!(
            alive,
            [Output::Log(
                "[deaths] false	false	false	false	false	false	false".into()
            )]
        );
        let view = GameView {
            dead: true,
            ..Default::default()
        };
        let dead = s.tick(t0 + Duration::from_millis(20), &view);
        assert_eq!(
            dead,
            [Output::Log(
                "[deaths] true	true	true	true	false	false	false".into()
            )]
        );
    }

    #[test]
    fn example_baseevents_tells_each_death_once() {
        let mut s = ClientScript::new("baseevents").unwrap();
        s.exec(
            "client.lua",
            include_str!("../../../examples/resources/baseevents/client.lua"),
        )
        .unwrap();
        let alive = GameView {
            pos: Some([1.0, 2.0, 3.0]),
            ..Default::default()
        };
        let dead = GameView {
            dead: true,
            ..alive.clone()
        };
        let deaths = |out: Vec<Output>| -> Vec<(bool, String, Vec<Value>)> {
            out.into_iter()
                .filter_map(|o| match o {
                    Output::ServerEvent { name, args } => Some((true, name, args)),
                    Output::LocalEvent { name, args } => Some((false, name, args)),
                    _ => None,
                })
                .collect()
        };
        let mut t = Instant::now();
        assert!(deaths(s.tick(t, &alive)).is_empty());
        let mut step = |v: &GameView| {
            t += Duration::from_millis(110);
            deaths(s.tick(t, v))
        };
        let at = Value::List(vec![
            Value::Float(1.0),
            Value::Float(2.0),
            Value::Float(3.0),
        ]);
        let died = vec![
            (
                false,
                "baseevents:onPlayerDied".to_owned(),
                vec![Value::Int(-1), at.clone()],
            ),
            (
                true,
                "baseevents:onPlayerDied".to_owned(),
                vec![Value::Int(-1), at.clone()],
            ),
            (
                false,
                "baseevents:onPlayerWasted".to_owned(),
                vec![at.clone()],
            ),
            (
                true,
                "baseevents:onPlayerWasted".to_owned(),
                vec![at.clone()],
            ),
        ];
        assert_eq!(step(&dead), died);
        // Still dead: nothing more; alive again, then the next death.
        assert!(step(&dead).is_empty());
        assert!(step(&alive).is_empty());
        assert_eq!(step(&dead), died);
        // A fall: the player's own doing.
        assert!(step(&alive).is_empty());
        let fell = GameView {
            killer: Some(Killer::Itself),
            ..dead.clone()
        };
        assert_eq!(step(&fell), died);
        // Run over by player 7's car.
        assert!(step(&alive).is_empty());
        let run_over = GameView {
            server_id: 3,
            players: vec![(3, "Me".into()), (7, "Ann".into())],
            killer: Some(Killer::Player {
                id: 7,
                in_vehicle: true,
            }),
            ..dead.clone()
        };
        let data = Value::Map(vec![
            (Value::Str("deathCoords".into()), at.clone()),
            (Value::Str("killerinveh".into()), Value::Bool(true)),
        ]);
        let killed = step(&run_over);
        let names: Vec<&str> = killed.iter().map(|(_, n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "baseevents:onPlayerKilled",
                "baseevents:onPlayerKilled",
                "baseevents:onPlayerWasted",
                "baseevents:onPlayerWasted"
            ]
        );
        let (_, _, args) = &killed[1];
        assert_eq!(args[0], Value::Int(7));
        let Value::Map(got) = &args[1] else {
            panic!("{args:?}")
        };
        let mut got = got.clone();
        got.sort_by_key(|(k, _)| format!("{k:?}"));
        assert_eq!(Value::Map(got), data);
    }

    #[test]
    fn the_clock_and_weather_as_players_see_them() {
        let mut s = ClientScript::new("c").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                print(GetClockHours(), GetClockMinutes(), GetClockSeconds(), GetClockDayOfMonth(),
                      GetClockMonth(), GetClockYear(), GetClockDayOfWeek(),
                      GetPrevWeatherTypeHashName() == GetHashKey("RAIN"),
                      GetNextWeatherTypeHashName() == GetHashKey("rain"))
            end)
            "#,
        )
        .unwrap();
        // Thursday 10 December 2026, 14:05:09.
        let view = GameView {
            clock: Some([10, 11, 2026, 14, 5, 9]),
            weather: Some("RAIN".into()),
            ..Default::default()
        };
        let out = s.tick(Instant::now(), &view);
        assert_eq!(
            out,
            [Output::Log(
                "[c] 14\t5\t9\t10\t11\t2026\t4\ttrue\ttrue".into()
            )]
        );
        assert_eq!(weekday(1970, 1, 1), 4);
        assert_eq!(weekday(2000, 2, 29), 2);
    }

    #[test]
    fn players_peds_and_the_killer_as_fivem_has_them() {
        let mut s = ClientScript::new("k").unwrap();
        // The game installs it again over its entity functions.
        s.install_local_ped().unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                local me, ann = PlayerPedId(), GetPlayerPed(7)
                print(GetPlayerPed(9), ann - 131072, NetworkGetPlayerIndexFromPed(me),
                      NetworkGetPlayerIndexFromPed(ann), NetworkGetPlayerIndexFromPed(5),
                      IsPedAPlayer(ann), IsPedAPlayer(5),
                      GetPedSourceOfDeath(me) == ann, GetPedSourceOfDeath(ann),
                      IsPedInAnyVehicle(ann, false))
            end)
            "#,
        )
        .unwrap();
        let view = GameView {
            server_id: 3,
            players: vec![(3, "Me".into()), (7, "Ann".into())],
            dead: true,
            killer: Some(Killer::Player {
                id: 7,
                in_vehicle: false,
            }),
            ..Default::default()
        };
        let out = s.tick(Instant::now(), &view);
        assert_eq!(
            out,
            [Output::Log(
                "[k] 0\t7\t0\t7\t-1\ttrue\tfalse\ttrue\t0\tfalse".into()
            )]
        );
    }

    #[test]
    fn other_players_health_as_their_games_said() {
        let mut s = ClientScript::new("h").unwrap();
        s.install_local_ped().unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                local ann, bob = GetPlayerPed(7), GetPlayerPed(8)
                print(GetEntityHealth(ann), GetPedArmour(ann), IsEntityDead(ann),
                      IsPedDeadOrDying(ann, true), GetEntityHealth(bob))
            end)
            "#,
        )
        .unwrap();
        let view = GameView {
            server_id: 3,
            players: vec![(3, "Me".into()), (7, "Ann".into()), (8, "Bob".into())],
            places: vec![(7, [1.0; 3], 0.0), (8, [2.0; 3], 0.0)],
            vitals: vec![(
                7,
                am_protocol::Vitals {
                    health: 0,
                    armour: 40,
                    dead: true,
                    killer: Some(3),
                },
            )],
            ..Default::default()
        };
        let out = s.tick(Instant::now(), &view);
        // Bob's game has not said: nothing known.
        assert_eq!(out, [Output::Log("[h] 0\t40\ttrue\ttrue\t0".into())]);
    }

    #[test]
    fn blips_follow_other_players() {
        let mut s = ClientScript::new("b").unwrap();
        s.install_local_ped().unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                local ann = GetPlayerPed(7)
                local at = GetEntityCoords(ann)
                print(DoesEntityExist(ann), at.x, at.y, at.z, math.floor(GetEntityHeading(ann) + 0.5))
                local blip = AddBlipForEntity(ann)
                print(GetBlipFromEntity(ann) == blip, GetBlipInfoIdEntityIndex(blip) == ann,
                      GetBlipCoords(blip).y, AddBlipForEntity(GetPlayerPed(9)))
                SetBlipCoords(blip, vector3(1, 2, 3))
                print(GetBlipCoords(blip))
            end)
            "#,
        )
        .unwrap();
        let mut view = GameView {
            server_id: 3,
            players: vec![(3, "Me".into()), (7, "Ann".into())],
            places: vec![(7, [10.0, 20.0, 30.0], std::f32::consts::FRAC_PI_2)],
            ..Default::default()
        };
        let t0 = Instant::now();
        let out = s.tick(t0, &view);
        let Some(Output::Blip(BlipOp::Add { id, pos })) = out.get(1).cloned() else {
            panic!("{out:?}")
        };
        assert_eq!(pos, [10.0, 20.0, 30.0]);
        assert_eq!(
            out,
            [
                Output::Log("[b] true\t10\t20\t30\t90".into()),
                Output::Blip(BlipOp::Add { id, pos }),
                Output::Log("[b] true\ttrue\t20\t0".into()),
                Output::Blip(BlipOp::Coords {
                    id,
                    pos: [1.0, 2.0, 3.0]
                }),
                Output::Log("[b] vector3(1.0, 2.0, 3.0)".into()),
            ]
        );
        // The follower puts it back on Ann, then after her.
        let out = s.tick(t0 + Duration::from_millis(10), &view);
        assert_eq!(
            out,
            [Output::Blip(BlipOp::Coords {
                id,
                pos: [10.0, 20.0, 30.0]
            })]
        );
        view.places[0].1 = [11.0, 20.0, 30.0];
        assert!(s.tick(t0 + Duration::from_millis(100), &view).is_empty());
        assert_eq!(
            s.tick(t0 + Duration::from_millis(400), &view),
            [Output::Blip(BlipOp::Coords {
                id,
                pos: [11.0, 20.0, 30.0]
            })]
        );
        // Out of scope: gone, as FiveM's blip on a deleted entity.
        view.places.clear();
        view.players.truncate(1);
        assert_eq!(
            s.tick(t0 + Duration::from_millis(800), &view),
            [Output::Blip(BlipOp::Remove { id })]
        );
    }

    #[test]
    fn menus_are_asked_for_by_name() {
        let mut s = ClientScript::new("m").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                print(IsPauseMenuOpen(), IsPauseMenuOpen("Map"), IsPauseMenuOpen("map"),
                      IsPauseMenuOpen("Settings"), IsPauseMenuActive())
            end)
            "#,
        )
        .unwrap();
        let view = GameView {
            paused: true,
            menus: vec!["Map".into()],
            ..Default::default()
        };
        assert_eq!(
            s.tick(Instant::now(), &view),
            [Output::Log("[m] true\ttrue\ttrue\tfalse\ttrue".into())]
        );
        let mut s = ClientScript::new("n").unwrap();
        s.exec(
            "b.lua",
            "CreateThread(function() print(IsPauseMenuOpen(), IsPauseMenuOpen('Pause')) end)",
        )
        .unwrap();
        assert_eq!(
            s.tick(Instant::now(), &GameView::default()),
            [Output::Log("[n] false\tfalse".into())]
        );
    }

    #[test]
    fn players_in_scope_as_fivem_numbers_them() {
        let mut s = ClientScript::new("board").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                local names = {}
                for _, p in ipairs(GetActivePlayers()) do
                    names[#names + 1] = p .. "=" .. GetPlayerServerId(p) .. ":" .. GetPlayerName(p)
                end
                print(table.concat(names, " "), GetPlayerFromServerId(3), GetPlayerFromServerId(7),
                      GetPlayerFromServerId(9), NetworkIsPlayerActive(9), GetPlayerName(9))
            end)
            "#,
        )
        .unwrap();
        let view = GameView {
            server_id: 3,
            players: vec![(3, "Me".into()), (7, "Ann".into())],
            ..Default::default()
        };
        let out = s.tick(Instant::now(), &view);
        assert_eq!(
            out,
            [Output::Log(
                "[board] 0=3:Me 7=7:Ann\t0\t7\t-1\tfalse\t**Invalid**".into()
            )]
        );
    }

    #[test]
    fn nui_callbacks_answer_the_page_and_focus_is_asked_for() {
        let mut s = ClientScript::new("chat").unwrap();
        let out = s
            .exec(
                "a.lua",
                r#"
                RegisterNUICallback("send", function(data, cb)
                    print(data.text, #data.tags, data.tags[2])
                    cb({ ok = true, n = 2 })
                    cb("twice is ignored")
                end)
                RegisterNUICallback("later", function(data, cb)
                    CreateThread(function() Wait(0) cb(data) end)
                end)
                SetNuiFocus(true, true)
                print(GetParentResourceName())
                "#,
            )
            .unwrap();
        assert_eq!(out[0], Output::Focus(true));
        assert_eq!(out[1], Output::Log("[chat] chat".into()));
        let out = s.nui_callback("send", r#"{"text":"hi","tags":["a","b"]}"#, 7);
        assert_eq!(out[0], Output::Log("[chat] hi\t2\tb".into()));
        let Output::NuiReply { id: 7, json } = &out[1] else {
            panic!("{out:?}")
        };
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v, serde_json::json!({ "ok": true, "n": 2 }));
        assert_eq!(out.len(), 2);
        // No handler: the page still gets an answer.
        assert_eq!(
            s.nui_callback("nope", "{}", 8),
            [Output::NuiReply {
                id: 8,
                json: "null".into()
            }]
        );
        // An answer from a thread comes on a later tick.
        assert!(s.nui_callback("later", "5", 9).is_empty());
        let mut out = s.tick(Instant::now(), &GameView::default());
        out.extend(s.tick(
            Instant::now() + Duration::from_millis(50),
            &GameView::default(),
        ));
        assert_eq!(
            out,
            [Output::NuiReply {
                id: 9,
                json: "5".into()
            }]
        );
    }

    #[test]
    fn loading_screen_messages_and_shutdown() {
        let mut s = ClientScript::new("ls").unwrap();
        let out = s
            .exec(
                "a.lua",
                r#"
                print(SendLoadingScreenMessage('{"eventName":"x"}'))
                SendLoadingScreenMessage({ n = 2 })
                print(pcall(SendLoadingScreenMessage, "not json"))
                ShutdownLoadingScreenNui()
                ShutdownLoadingScreen()
                "#,
            )
            .unwrap();
        assert_eq!(
            out[0],
            Output::LoadingMessage(r#"{"eventName":"x"}"#.into())
        );
        assert_eq!(out[1], Output::Log("[ls] true".into()));
        assert_eq!(out[2], Output::LoadingMessage(r#"{"n":2}"#.into()));
        assert!(
            matches!(&out[3], Output::Log(t) if t.contains("false")),
            "{:?}",
            out[3]
        );
        assert_eq!(out[4..], [Output::LoadingShutdown, Output::LoadingShutdown]);
    }

    #[test]
    fn console_commands_get_source_args_and_the_raw_line() {
        let mut s = ClientScript::new("cmds").unwrap();
        s.exec(
            "a.lua",
            r#"RegisterCommand("Hello", function(source, args, raw)
                print(source, #args, args[2], raw)
            end)"#,
        )
        .unwrap();
        assert!(s.has_command("hello") && s.has_command("HELLO") && !s.has_command("bye"));
        let out = s.command("hello", &["a".into(), "b".into()], "hello a b");
        assert_eq!(out, [Output::Log("[cmds] 0\t2\tb\thello a b".into())]);
        assert!(
            s.exec("b.lua", r#"RegisterCommand("two words", function() end)"#)
                .is_err()
        );
    }

    #[test]
    fn local_events_reach_handlers_without_registering_them_for_the_net() {
        let mut s = ClientScript::new("events").unwrap();
        let out = s
            .exec(
                "a.lua",
                r#"
                AddEventHandler("playerSpawned", function(at) print("spawned", at.x) end)
                TriggerEvent("playerSpawned", { x = 5 })
                "#,
            )
            .unwrap();
        let [Output::LocalEvent { name, args }] = &out[..] else {
            panic!("{out:?}")
        };
        assert_eq!(name, "playerSpawned");
        let out = s.local_event(name, args);
        assert_eq!(out, [Output::Log("[events] spawned\t5".into())]);
        // From the server, only events registered with RegisterNetEvent.
        assert!(s.server_event("playerSpawned", args).is_empty());
    }

    #[test]
    fn set_player_coords_asks_for_a_teleport_on_the_map_only() {
        let mut s = ClientScript::new("spawn").unwrap();
        let out = s
            .exec("a.lua", "SetPlayerCoords(-1820.5, -2004.5, 4.9)")
            .unwrap();
        assert_eq!(out, [Output::Teleport([-1820.5, -2004.5, 4.9])]);
        assert!(s.exec("b.lua", "SetPlayerCoords(1e9, 0, 0)").is_err());
        assert!(s.exec("c.lua", "SetPlayerCoords(0, 0, 0/0)").is_err());
    }

    #[test]
    fn wait_outside_a_thread_and_runaway_loops_are_refused() {
        let mut s = ClientScript::new("bad").unwrap();
        assert!(s.exec("a.lua", "Wait(10)").is_err());
        s.exec("b.lua", "CreateThread(function() while true do end end)")
            .unwrap();
        let out = s.tick(Instant::now(), &GameView::default());
        assert!(
            matches!(&out[0], Output::Log(t) if t.contains("time budget")),
            "{out:?}"
        );
        assert_eq!(s.threads(), 0);
        // The sandbox: no files, no loading code.
        assert!(s.exec("c.lua", "io.open('x')").is_err());
        assert!(s.exec("d.lua", "load('return 1')").is_err());
        assert!(s.exec("e.lua", "os.exit()").is_err());
    }

    #[test]
    fn json_arrays_objects_and_limits() {
        let mut s = ClientScript::new("j").unwrap();
        let out = s
            .exec(
                "a.lua",
                "SendNUIMessage({ list = {1, 2, 3}, obj = { a = 'x' }, empty = {} })",
            )
            .unwrap();
        let Output::Ui(json) = &out[0] else { panic!() };
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v["list"], serde_json::json!([1, 2, 3]));
        assert_eq!(v["obj"]["a"], "x");
        assert_eq!(v["empty"], serde_json::json!({}));
        assert!(s.exec("b.lua", "SendNUIMessage({ f = print })").is_err());
        assert!(
            s.exec("c.lua", "SendNUIMessage({ s = string.rep('x', 70000) })")
                .is_err()
        );
    }

    #[test]
    fn server_events_reach_registered_handlers_only() {
        let mut s = ClientScript::new("ev").unwrap();
        s.exec(
            "a.lua",
            r#"
            RegisterNetEvent("hud:color", function(c) SendNUIMessage({ color = c }) end)
            AddEventHandler("local:only", function() SendNUIMessage({ bad = true }) end)
            TriggerServerEvent("hud:ready", 1, "two")
            "#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let out = s.server_event("hud:color", &[Value::Str("red".into())]);
        assert_eq!(out, vec![Output::Ui(r#"{"color":"red"}"#.into())]);
        assert!(s.server_event("local:only", &[]).is_empty());
    }

    #[test]
    fn state_bags_are_read_only_and_handlers_run() {
        let store = SharedStore::default();
        {
            let mut st = store.lock().unwrap();
            st.replace_convars(&[("game_mode".into(), "race".into())]);
            st.set("player:5", "job", Value::Str("taxi".into()))
                .unwrap();
        }
        let mut s = ClientScript::with_store("hud", store.clone()).unwrap();
        s.exec(
            "c.lua",
            r#"assert(GetConvar("game_mode", "") == "race")
               assert(LocalPlayer.state == nil)
               ok = pcall(function() GlobalState.x = 1 end)
               assert(not ok)
               AddStateBagChangeHandler(nil, "global", function(bag, key, value)
                   print(bag, key, value)
               end)"#,
        )
        .unwrap();
        let mut view = driving();
        view.server_id = 5;
        s.tick(Instant::now(), &view);
        let out = s.exec("d.lua", r#"print(LocalPlayer.state.job)"#).unwrap();
        assert_eq!(out, [Output::Log("[hud] taxi".into())]);
        store
            .lock()
            .unwrap()
            .set("global", "round", Value::Int(2))
            .unwrap();
        let out = s.state_changed("global", "round", &Value::Int(2));
        assert_eq!(out, [Output::Log("[hud] global\tround\t2".into())]);
        assert!(s.state_changed("player:5", "job", &Value::Nil).is_empty());
    }

    #[test]
    fn trigger_server_event_queues_values() {
        let mut s = ClientScript::new("ev").unwrap();
        let out = s
            .exec("a.lua", r#"TriggerServerEvent("hud:ready", 1, "two")"#)
            .unwrap();
        assert_eq!(
            out,
            vec![Output::ServerEvent {
                name: "hud:ready".into(),
                args: vec![Value::Int(1), Value::Str("two".into())]
            }]
        );
    }

    #[test]
    fn key_mappings_are_asked_for_keyboard_only() {
        let mut s = ClientScript::new("chat").unwrap();
        let out = s
            .exec(
                "a.lua",
                r#"RegisterKeyMapping("openchat", "Open the chat", "keyboard", "t")
                   RegisterKeyMapping("pad", "Pad only", "PAD_DIGITALBUTTON", "LUP_INDEX")"#,
            )
            .unwrap();
        assert_eq!(
            out,
            vec![Output::KeyMapping {
                command: "openchat".into(),
                description: "Open the chat".into(),
                key: "t".into()
            }]
        );
        assert!(
            s.exec(
                "b.lua",
                r#"RegisterKeyMapping("two words", "", "keyboard", "t")"#
            )
            .is_err()
        );
    }

    const HUD_TAB: &str = r#"
        AddSettingsTab("main", "HUD", {
            { title = "Display", rows = {
                { id = "speed", type = "switch", label = "Speedometer", value = true },
                { id = "units", type = "list", label = "Units", options = { "km/h", "mph" }, value = "mph" },
                { id = "size", type = "slider", label = "Size", min = 1, max = 10, value = 5 },
                { id = "reset", type = "button", label = "Reset" },
            } },
        })
        AddEventHandler("americanm:settingChanged", function(tab, row, value)
            print("changed", tab, row, value)
        end)
    "#;

    #[test]
    fn a_resource_adds_pause_menu_entries_and_hears_picks() {
        use pause::EntryOp;
        let mut s = ClientScript::new("garage").unwrap();
        let out = s
            .exec(
                "a.lua",
                r#"AddPauseMenuEntry("garage", " Garage\n")
                   AddPauseMenuEntry("garage", "My garage")
                   AddEventHandler("americanm:pauseMenuEntry", function(id) print("picked", id) end)"#,
            )
            .unwrap();
        assert_eq!(
            out,
            vec![
                Output::PauseEntry(EntryOp::Set {
                    id: "garage".into(),
                    label: "Garage".into()
                }),
                Output::PauseEntry(EntryOp::Set {
                    id: "garage".into(),
                    label: "My garage".into()
                }),
            ]
        );
        assert_eq!(
            s.pause_entry_picked("garage"),
            vec![Output::Log("[garage] picked\tgarage".into())]
        );
        assert!(s.pause_entry_picked("other").is_empty());
        // Bad ids and labels, and a fifth entry.
        for bad in [
            r#"AddPauseMenuEntry("a b", "X")"#,
            r#"AddPauseMenuEntry("x", "  ")"#,
            r#"for i = 1, 4 do AddPauseMenuEntry("e" .. i, "E") end"#,
        ] {
            assert!(s.exec("b.lua", bad).is_err(), "{bad}");
        }
        // The three that fit before the error.
        assert_eq!(s.take().len(), 3);
        let out = s
            .exec(
                "c.lua",
                r#"RemovePauseMenuEntry("garage") RemovePauseMenuEntry("garage")"#,
            )
            .unwrap();
        assert_eq!(
            out,
            vec![Output::PauseEntry(EntryOp::Remove {
                id: "garage".into()
            })]
        );
        assert!(s.pause_entry_picked("garage").is_empty());
    }

    fn tab_of(out: &[Output]) -> &tabs::Tab {
        out.iter()
            .find_map(|o| match o {
                Output::Tab(tabs::TabOp::Set(t)) => Some(t),
                _ => None,
            })
            .expect("a tab")
    }

    #[test]
    fn a_resource_adds_a_settings_tab_and_reads_its_values() {
        let mut s = ClientScript::new("hud").unwrap();
        let out = s.exec("a.lua", HUD_TAB).unwrap();
        let t = tab_of(&out);
        assert_eq!((t.id.as_str(), t.label.as_str()), ("main", "HUD"));
        let v = |id: &str| t.row(id).unwrap().value;
        assert_eq!(
            (v("speed"), v("units"), v("size"), v("reset")),
            (1, 1, 5, 0)
        );
        assert_eq!(
            t.row("units").unwrap().kind,
            tabs::RowKind::List(vec!["km/h".into(), "mph".into()])
        );
        let out = s
            .exec(
                "b.lua",
                r#"print(GetSettingsValue("main", "speed"), GetSettingsValue("main", "units"),
                         GetSettingsValue("main", "size"), GetSettingsValue("main", "reset"),
                         GetSettingsValue("main", "nope"))"#,
            )
            .unwrap();
        assert_eq!(out, vec![Output::Log("[hud] true\t2\t5\tnil\tnil".into())]);
    }

    #[test]
    fn the_players_change_is_heard_and_saved() {
        let mut s = ClientScript::new("hud").unwrap();
        let saved = tabs::SavedTabs::default();
        s.set_saved_tabs(saved.clone());
        s.exec("a.lua", HUD_TAB).unwrap();
        let out = s.settings_changed("main", "size", Some(8));
        assert_eq!(
            out,
            vec![Output::Log("[hud] changed\tmain\tsize\t8".into())]
        );
        let out = s.settings_changed("main", "speed", Some(0));
        assert_eq!(
            out,
            vec![Output::Log("[hud] changed\tmain\tspeed\tfalse".into())]
        );
        let out = s.settings_changed("main", "reset", None);
        assert_eq!(
            out,
            vec![Output::Log("[hud] changed\tmain\treset\ttrue".into())]
        );
        // Out of range, unknown, or no change: nothing.
        assert!(s.settings_changed("main", "size", Some(11)).is_empty());
        assert!(s.settings_changed("main", "size", Some(8)).is_empty());
        assert!(s.settings_changed("other", "size", Some(2)).is_empty());
        assert!(s.settings_changed("main", "reset", Some(1)).is_empty());
        {
            let mut g = saved.lock().unwrap();
            assert_eq!(g.get("hud", "main", "size"), Some(8));
            assert_eq!(g.get("hud", "main", "speed"), Some(0));
            assert_eq!(g.get("hud", "main", "reset"), None);
            assert!(g.take_dirty());
        }
        // The next time (a restart, or the next visit) it starts as picked.
        let mut again = ClientScript::new("hud").unwrap();
        again.set_saved_tabs(saved.clone());
        let out = again.exec("a.lua", HUD_TAB).unwrap();
        let t = tab_of(&out);
        assert_eq!(t.row("size").unwrap().value, 8);
        assert_eq!(t.row("speed").unwrap().value, 0);
        // Another resource's tab of the same id is its own.
        let mut other = ClientScript::new("other").unwrap();
        other.set_saved_tabs(saved);
        let out = other.exec("a.lua", HUD_TAB).unwrap();
        assert_eq!(tab_of(&out).row("size").unwrap().value, 5);
    }

    #[test]
    fn a_script_sets_and_removes_its_tab() {
        let mut s = ClientScript::new("hud").unwrap();
        s.exec("a.lua", HUD_TAB).unwrap();
        let out = s
            .exec(
                "b.lua",
                r#"SetSettingsValue("main", "units", 1)
                   SetSettingsValue("main", "units", "km/h")
                   SetSettingsValue("main", "speed", false)
                   print(GetSettingsValue("main", "units"))
                   RemoveSettingsTab("main")
                   RemoveSettingsTab("main")
                   print(GetSettingsValue("main", "units"))"#,
            )
            .unwrap();
        assert_eq!(
            out,
            vec![
                Output::Tab(tabs::TabOp::Value {
                    tab: "main".into(),
                    row: "units".into(),
                    value: 0
                }),
                Output::Tab(tabs::TabOp::Value {
                    tab: "main".into(),
                    row: "speed".into(),
                    value: 0
                }),
                Output::Log("[hud] 1".into()),
                Output::Tab(tabs::TabOp::Remove { tab: "main".into() }),
                Output::Log("[hud] nil".into()),
            ]
        );
        // A script's own change is not heard as the player's.
        assert!(s.settings_changed("main", "units", Some(1)).is_empty());
    }

    #[test]
    fn bad_tabs_are_refused() {
        let mut s = ClientScript::new("hud").unwrap();
        for bad in [
            r#"AddSettingsTab("has space", "T", { { rows = { { id = "a", type = "button" } } } })"#,
            r#"AddSettingsTab("t", "", { { rows = { { id = "a", type = "button" } } } })"#,
            r#"AddSettingsTab("t", "T", {})"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "dial" } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "button" }, { id = "a", type = "button" } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "list", options = {} } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "slider", min = 5, max = 5 } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "slider", max = 5000 } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "slider", max = 5, value = 6 } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "switch", value = 1 } } } })"#,
            r#"AddSettingsTab("t", "T", { { rows = { { id = "a", type = "list", options = { "x" }, value = "y" } } } })"#,
            r#"SetSettingsValue("none", "a", true)"#,
        ] {
            assert!(s.exec("bad.lua", bad).is_err(), "{bad}");
        }
        let five = r#"for i = 1, 5 do
            AddSettingsTab("t" .. i, "T", { { rows = { { id = "a", type = "button" } } } })
        end"#;
        assert!(s.exec("many.lua", five).is_err(), "at most four tabs");
        // Adding one again replaces it, and does not count twice.
        let again =
            r#"AddSettingsTab("t1", "T", { { rows = { { id = "a", type = "button" } } } })"#;
        assert!(s.exec("again.lua", again).is_ok());
    }

    #[test]
    fn the_local_ped_has_health() {
        let mut s = ClientScript::new("hp").unwrap();
        s.exec(
            "a.lua",
            r#"
            CreateThread(function()
                print(GetEntityHealth(PlayerPedId()), GetEntityHealth(5))
                SetEntityHealth(PlayerPedId(), 50)
            end)
            "#,
        )
        .unwrap();
        let view = GameView {
            health: Some(129.6),
            ..Default::default()
        };
        let out = s.tick(Instant::now(), &view);
        assert_eq!(
            out,
            [Output::Log("[hp] 130	0".into()), Output::Health(50.0)]
        );
        assert!(s.exec("b.lua", "SetEntityHealth(5, 50)").is_err());
        assert!(
            s.exec("c.lua", "SetEntityHealth(PlayerPedId(), -1)")
                .is_err()
        );
    }

    #[test]
    fn blips_belong_to_their_resource() {
        let mut a = ClientScript::new("a").unwrap();
        let mut b = ClientScript::new("b").unwrap();
        let out = a
            .exec(
                "a.lua",
                r#"local blip = AddBlipForCoord(1, 2, 3)
                SetBlipSprite(blip, "blip_waypoint")
                SetBlipSprite(blip, 7)
                SetBlipColour(blip, 1)
                SetBlipScale(blip, 1.5)
                print(DoesBlipExist(blip))
                RemoveBlip(blip)
                print(DoesBlipExist(blip))
                RemoveBlip(blip)"#,
            )
            .unwrap();
        let Output::Blip(BlipOp::Add { id, pos }) = out[0] else {
            panic!("{out:?}")
        };
        assert_eq!(pos, [1.0, 2.0, 3.0]);
        assert_eq!(
            out[1..],
            [
                Output::Blip(BlipOp::Sprite {
                    id,
                    style: 0x9d9c_bba2
                }),
                Output::Blip(BlipOp::Sprite { id, style: 7 }),
                Output::Blip(BlipOp::Colour {
                    id,
                    rgb: [224, 50, 50]
                }),
                Output::Blip(BlipOp::Scale { id, scale: 1.5 }),
                Output::Log("[a] true".into()),
                Output::Blip(BlipOp::Remove { id }),
                Output::Log("[a] false".into()),
            ]
        );
        // Another resource's blip is not this one's to change.
        let out = a.exec("b.lua", "AddBlipForCoord(0, 0, 0)").unwrap();
        let Output::Blip(BlipOp::Add { id, .. }) = out[0] else {
            panic!()
        };
        let out = b
            .exec(
                "c.lua",
                &format!("RemoveBlip({id}) print(DoesBlipExist({id}))"),
            )
            .unwrap();
        assert_eq!(out, [Output::Log("[b] false".into())]);
        assert!(
            a.exec("d.lua", &format!("SetBlipColour({id}, 999)"))
                .is_err()
        );
        assert!(a.exec("e.lua", &format!("SetBlipScale({id}, 0)")).is_err());
    }

    #[test]
    fn blips_get_names_as_in_fivem() {
        let mut a = ClientScript::new("a").unwrap();
        let out = a.exec("a.lua", "return AddBlipForCoord(0, 0, 0)").unwrap();
        let Output::Blip(BlipOp::Add { id, .. }) = out[0] else {
            panic!("{out:?}")
        };
        let out = a
            .exec(
                "b.lua",
                &format!(
                    r#"
                    SetBlipAsShortRange({id}, true)
                    SetBlipDisplay({id}, 4)
                    SetBlipAlpha({id}, 999)
                    BeginTextCommandSetBlipName("STRING")
                    AddTextComponentString("Gas ")
                    AddTextComponentSubstringPlayerName("station\n")
                    AddTextComponentSubstringPlainText(7)
                    EndTextCommandSetBlipName({id})
                    -- Without a begun command, or for no blip: nothing.
                    EndTextCommandSetBlipName({id})
                    BeginTextCommandSetBlipName("STRING")
                    AddTextComponentString("x")
                    EndTextCommandSetBlipName(424242)"#
                ),
            )
            .unwrap();
        assert_eq!(
            out,
            [
                Output::Blip(BlipOp::ShortRange { id, on: true }),
                Output::Blip(BlipOp::Alpha { id, alpha: 255 }),
                Output::Blip(BlipOp::Name {
                    id,
                    name: "Gas station7".into()
                }),
            ]
        );
        let long = "x".repeat(200);
        let out = a
            .exec(
                "c.lua",
                &format!(
                    "BeginTextCommandSetBlipName('STRING') AddTextComponentString('{long}') EndTextCommandSetBlipName({id})"
                ),
            )
            .unwrap();
        let [Output::Blip(BlipOp::Name { name, .. })] = &out[..] else {
            panic!("{out:?}")
        };
        assert_eq!(name.len(), BLIP_NAME_MAX);
    }

    #[test]
    fn the_player_is_brought_back() {
        let mut s = ClientScript::new("spawn").unwrap();
        let out = s
            .exec(
                "a.lua",
                "SetAutoRespawnEnabled(false) NetworkResurrectLocalPlayer(1, 2, 3, 90, true, false)",
            )
            .unwrap();
        assert_eq!(
            out,
            [
                Output::AutoRespawn(false),
                Output::Revive {
                    pos: [1.0, 2.0, 3.0],
                    heading: 90.0
                }
            ]
        );
        assert!(
            s.exec("b.lua", "NetworkResurrectLocalPlayer(0/0, 2, 3)")
                .is_err()
        );
    }

    #[test]
    fn the_death_screen_is_asked_for() {
        let mut s = ClientScript::new("wasted").unwrap();
        let out = s.exec("a.lua", "SetGameDeathScreenEnabled(true)").unwrap();
        assert_eq!(out, [Output::DeathScreen(true)]);
    }

    #[test]
    fn the_hud_and_radar_are_switched() {
        let mut s = ClientScript::new("hud").unwrap();
        let out = s
            .exec(
                "a.lua",
                "DisplayHud(false) DisplayRadar(false) DisplayHud(true)",
            )
            .unwrap();
        assert_eq!(
            out,
            [
                Output::DisplayHud(false),
                Output::DisplayRadar(false),
                Output::DisplayHud(true)
            ]
        );
    }

    #[test]
    fn the_game_phone_is_turned_on_as_its_controls() {
        let mut s = ClientScript::new("phone").unwrap();
        let out = s.exec("a.lua", "SetGamePhoneEnabled(true)").unwrap();
        let names: Vec<_> = out
            .iter()
            .map(|o| match o {
                Output::Control {
                    name,
                    enabled: true,
                } => name.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(names, ["phone", "phone_select", "phone_back"]);
    }

    #[test]
    fn controls_turn_off_and_read_pressed() {
        let mut s = ClientScript::new("keys").unwrap();
        let out = s
            .exec("a.lua", r#"SetControlEnabled("horn", false)"#)
            .unwrap();
        assert_eq!(
            out,
            vec![Output::Control {
                name: "horn".into(),
                enabled: false
            }]
        );
        s.exec(
            "b.lua",
            r#"CreateThread(function() Wait(0) honk = IsControlPressed("horn") jump = IsControlPressed("jump") end)"#,
        )
        .unwrap();
        s.tick(Instant::now(), &driving());
        s.tick(Instant::now() + Duration::from_millis(5), &driving());
        let r: (bool, bool) = s.lua.load("return honk, jump").eval().unwrap();
        assert_eq!(r, (true, false));
    }

    #[test]
    fn voice_talking_proximity_and_volume() {
        let mut s = ClientScript::new("voice").unwrap();
        let out = s
            .exec(
                "a.lua",
                r#"NetworkSetTalkerProximity(8.0)
                   near = NetworkGetTalkerProximity()
                   MumbleSetVolumeOverrideByServerId(5, 0.5)
                   MumbleSetVolumeOverride(5, -1.0)
                   NetworkSetVoiceActive(false)"#,
            )
            .unwrap();
        assert_eq!(
            out,
            vec![
                Output::Voice(VoiceRequest::Proximity(8.0)),
                Output::Voice(VoiceRequest::Volume {
                    player: 5,
                    volume: Some(0.5)
                }),
                Output::Voice(VoiceRequest::Volume {
                    player: 5,
                    volume: None
                }),
                Output::Voice(VoiceRequest::Active(false)),
            ]
        );
        let near: f32 = s.lua.load("return near").eval().unwrap();
        assert_eq!(near, 8.0);
        assert!(s.exec("b.lua", "NetworkSetTalkerProximity(-1)").is_err());
        s.exec(
            "c.lua",
            r#"CreateThread(function() Wait(0)
                   me = NetworkIsPlayerTalking(PlayerId())
                   other = MumbleIsPlayerTalking(5)
                   quiet = NetworkIsPlayerTalking(6)
                   on = MumbleIsConnected()
               end)"#,
        )
        .unwrap();
        let mut v = driving();
        v.voice = VoiceView {
            connected: true,
            proximity: 8.0,
            talking: vec![3, 5],
        };
        s.tick(Instant::now(), &v);
        s.tick(Instant::now() + Duration::from_millis(5), &v);
        let r: (bool, bool, bool, bool) = s.lua.load("return me, other, quiet, on").eval().unwrap();
        assert_eq!(r, (true, true, false, true));
    }
}
