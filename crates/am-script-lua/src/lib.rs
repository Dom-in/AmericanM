//! Lua resources.
//!
//! Each resource gets its own Lua state (isolation: one resource cannot
//! read another's globals) holding only the safe parts of the standard
//! library: no `io`, `package`/`require`, `debug`, `load`, `dofile` or
//! `loadfile`, and of `os` only the time functions, so a script cannot
//! touch files (other than through the resource file functions), start
//! programs, load native code or bytecode. Memory is capped per state and every call in
//! has an instruction-count time budget.
//!
//! Scripts do not call into the server. API functions read a [`World`]
//! snapshot and queue [`Action`]s; the host applies the actions after the
//! call returns. A script therefore cannot re-enter the host or hold one of
//! its locks.
//!
//! The API is the subset whose data AmericanM actually has today (players
//! and what their clients report, events, commands, chat). Nothing here
//! pretends to reach into the game.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub mod compat;
pub mod exports;
mod http;
pub mod kvp;
mod mysql;
mod ostime;
pub mod sched;
pub mod store;

use am_protocol::{EntityId, EntityKind, EntityState, PlayerId, Value, limits};
use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, MultiValue, RegistryKey, StdLib, Table,
    VmState,
};

pub const MEMORY_LIMIT: usize = 64 << 20;
pub const CALL_BUDGET: Duration = Duration::from_millis(250);
/// What `GetGameName` answers: the game AmericanM runs.
pub const GAME_NAME: &str = "gta6";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Lua(#[from] mlua::Error),
    #[error("{0}")]
    Value(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Who an event or chat line goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    All,
    Player(PlayerId),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Log {
        resource: String,
        text: String,
    },
    /// `TriggerEvent`: to every resource on this side, after this call.
    Local {
        name: String,
        args: Vec<Value>,
    },
    Client {
        target: Target,
        name: String,
        args: Vec<Value>,
    },
    Chat {
        target: Target,
        text: String,
    },
    Drop {
        player: PlayerId,
        reason: String,
    },
    /// `SetEntityCoords` on a player's ped: move their character.
    Teleport {
        player: PlayerId,
        pos: [f32; 3],
    },
    /// `ExecuteCommand`: a line for the server console.
    Command(String),
    /// What a `playerConnecting` handler decided for a joining player.
    Connecting {
        player: PlayerId,
        op: ConnectOp,
    },
    /// `SetGameType`: the game type server lists show.
    GameType(String),
    /// `SetMapName`: the map name server lists show.
    MapName(String),
}

/// Longest game type or map name, in characters.
pub const GAME_INFO_MAX: usize = 64;

/// `SetGameType`/`SetMapName` text as kept: control characters become
/// spaces, outer spaces go, and it is cut to [`GAME_INFO_MAX`] characters.
pub fn game_info_text(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    clean.trim().chars().take(GAME_INFO_MAX).collect()
}

/// FiveM's `playerConnecting` decisions: `deferrals.defer/update/done` and
/// `CancelEvent` (with `setKickReason`).
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectOp {
    /// The join waits until `done`.
    Defer,
    /// A message for the joining player while they wait.
    Update(String),
    /// `done()`: let them in; `done(reason)`: refuse.
    Done(Option<String>),
    /// `CancelEvent()`: refused, with the kick reason if one was set.
    Refuse(String),
}

#[derive(Debug, Clone, Default)]
pub struct PlayerView {
    pub id: PlayerId,
    pub name: String,
    pub principal: String,
    /// The last position its client reported, if any.
    pub position: Option<[f32; 3]>,
    /// With it: radians from +y, counter-clockwise, and metres a second.
    pub heading: Option<f32>,
    pub velocity: Option<[f32; 3]>,
    /// Health as their game last reported it (`GetEntityHealth`,
    /// `GetPedArmour` on their ped).
    pub vitals: Option<am_protocol::Vitals>,
    /// Round-trip time in ms, live.
    pub ping: Arc<std::sync::atomic::AtomicU32>,
}

#[derive(Debug, Clone, Default)]
pub struct World {
    pub players: Vec<PlayerView>,
    /// Players still joining (`playerConnecting`): their names and
    /// identifiers can be read, but they are not in `GetPlayers()`.
    pub connecting: Vec<PlayerView>,
}

struct Shared {
    resource: String,
    actions: Mutex<Vec<Action>>,
    world: Mutex<Arc<World>>,
    commands: Mutex<HashMap<String, (RegistryKey, bool)>>,
    handlers: Mutex<HashMap<String, Vec<RegistryKey>>>,
    net_events: Mutex<HashSet<String>>,
    deadline: Mutex<Instant>,
    /// The `playerConnecting` call in progress: the player and the kick
    /// reason set so far.
    connecting: Mutex<Option<(PlayerId, Option<String>)>>,
    /// During an event `CancelEvent` can cancel (`onResourceStarting`):
    /// whether a handler did.
    cancel: Mutex<Option<bool>>,
}

pub struct LuaResource {
    lua: Lua,
    shared: Arc<Shared>,
    threads: Mutex<sched::Scheduler>,
    /// The resource's saved keys and values.
    kvp: Arc<Mutex<kvp::Kvp>>,
    /// The state bag change handlers' entry point.
    state_handlers: RegistryKey,
}

/// A command a resource registered: name and whether it is restricted
/// (needs `command.<name>` permission).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: String,
    pub restricted: bool,
}

impl LuaResource {
    /// A resource with a store of its own (tests, tools).
    pub fn new(resource: &str) -> Result<Self> {
        Self::with_store(resource, store::SharedStore::default())
    }

    /// A resource sharing the server's ConVars and state bags.
    pub fn with_store(resource: &str, store: store::SharedStore) -> Result<Self> {
        let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        lua.set_memory_limit(MEMORY_LIMIT)?;
        let shared = Arc::new(Shared {
            resource: resource.to_owned(),
            actions: Mutex::new(Vec::new()),
            world: Mutex::new(Arc::new(World::default())),
            commands: Mutex::new(HashMap::new()),
            handlers: Mutex::new(HashMap::new()),
            net_events: Mutex::new(HashSet::new()),
            deadline: Mutex::new(Instant::now() + CALL_BUDGET),
            connecting: Mutex::new(None),
            cancel: Mutex::new(None),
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
        let threads = Mutex::new(sched::Scheduler::install(&lua)?);
        let state_handlers = store::install(&lua, store, true)?;
        let kvp: Arc<Mutex<kvp::Kvp>> = Arc::default();
        install_kvp(&lua, &kvp)?;
        let r = Self {
            lua,
            shared,
            threads,
            kvp,
            state_handlers,
        };
        r.install_api()?;
        compat::install(&r.lua, true)?;
        http::install(&r.lua)?;
        mysql::install(&r.lua)?;
        ostime::install(&r.lua)?;
        Ok(r)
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
        let res_name = self.shared.resource.clone();
        g.set(
            "GetCurrentResourceName",
            lua.create_function(move |_, ()| Ok(res_name.clone()))?,
        )?;
        // AmericanM runs one game; scripts written for several can tell.
        g.set("GetGameName", lua.create_function(|_, ()| Ok(GAME_NAME))?)?;

        let s = self.shared.clone();
        g.set(
            "print",
            lua.create_function(move |_, args: MultiValue| {
                let text: Vec<String> = args.iter().map(display).collect();
                s.push(Action::Log {
                    resource: s.resource.clone(),
                    text: text.join("\t"),
                });
                Ok(())
            })?,
        )?;

        let s = self.shared.clone();
        g.set(
            "RegisterCommand",
            lua.create_function(
                move |lua, (name, f, restricted): (String, Function, Option<bool>)| {
                    if name.is_empty()
                        || name.len() > 32
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    {
                        return Err(mlua::Error::RuntimeError(format!(
                            "bad command name {name:?}"
                        )));
                    }
                    let key = lua.create_registry_value(f)?;
                    s.commands.lock().unwrap().insert(
                        name.to_ascii_lowercase(),
                        (key, restricted.unwrap_or(false)),
                    );
                    Ok(())
                },
            )?,
        )?;

        let s = self.shared.clone();
        g.set(
            "AddEventHandler",
            lua.create_function(move |lua, (name, f): (String, Function)| {
                am_protocol::valid_event_name(&name)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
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

        // Clients may only trigger events a resource declared with
        // RegisterNetEvent; anything else they send is dropped.
        let s = self.shared.clone();
        g.set(
            "RegisterNetEvent",
            lua.create_function(move |lua, (name, f): (String, Option<Function>)| {
                am_protocol::valid_event_name(&name)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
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

        let s = self.shared.clone();
        g.set(
            "TriggerEvent",
            lua.create_function(move |_, (name, args): (String, MultiValue)| {
                am_protocol::valid_event_name(&name)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                let args = to_values(&args)?;
                s.push(Action::Local { name, args });
                Ok(())
            })?,
        )?;

        let s = self.shared.clone();
        g.set(
            "TriggerClientEvent",
            lua.create_function(move |_, (name, target, args): (String, i64, MultiValue)| {
                am_protocol::valid_event_name(&name)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                let args = to_values(&args)?;
                if am_protocol::value::encode_list(&args).len() > limits::EVENT_ARGS_MAX {
                    return Err(mlua::Error::RuntimeError(
                        "event arguments too large".into(),
                    ));
                }
                s.push(Action::Client {
                    target: target_of(target)?,
                    name,
                    args,
                });
                Ok(())
            })?,
        )?;

        let s = self.shared.clone();
        g.set(
            "SendChatMessage",
            lua.create_function(move |_, (target, text): (i64, String)| {
                am_protocol::valid_text(&text, limits::CHAT_MAX)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                s.push(Action::Chat {
                    target: target_of(target)?,
                    text,
                });
                Ok(())
            })?,
        )?;

        let s = self.shared.clone();
        g.set(
            "DropPlayer",
            lua.create_function(move |_, (id, reason): (PlayerId, Option<String>)| {
                s.push(Action::Drop {
                    player: id,
                    reason: reason.unwrap_or_else(|| "dropped".into()),
                });
                Ok(())
            })?,
        )?;

        // In `playerConnecting`: refuse the joining player. In
        // `onResourceStarting`: keep the resource from starting.
        let s = self.shared.clone();
        g.set(
            "CancelEvent",
            lua.create_function(move |_, ()| {
                if let Some(c) = s.cancel.lock().unwrap().as_mut() {
                    *c = true;
                    return Ok(());
                }
                let Some((player, reason)) = s.connecting.lock().unwrap().clone() else {
                    return Err(mlua::Error::runtime(
                        "CancelEvent: only playerConnecting and onResourceStarting can be cancelled",
                    ));
                };
                s.push(Action::Connecting {
                    player,
                    op: ConnectOp::Refuse(reason.unwrap_or_else(|| "Connection refused".into())),
                });
                Ok(())
            })?,
        )?;

        let s = self.shared.clone();
        g.set(
            "GetPlayers",
            lua.create_function(move |_, ()| {
                Ok(s.world().players.iter().map(|p| p.id).collect::<Vec<_>>())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetNumPlayerIndices",
            lua.create_function(move |_, ()| Ok(s.world().players.len()))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerFromIndex",
            lua.create_function(move |_, i: i64| {
                Ok(usize::try_from(i)
                    .ok()
                    .and_then(|i| s.world().players.get(i).map(|p| p.id)))
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerName",
            lua.create_function(move |_, id: PlayerId| Ok(s.player(id).map(|p| p.name)))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerPing",
            lua.create_function(move |_, id: PlayerId| {
                Ok(s.player(id)
                    .map_or(0, |p| p.ping.load(std::sync::atomic::Ordering::Relaxed)))
            })?,
        )?;
        // Each player has one identifier, their `key:` principal. FiveM's
        // indexed form and its by-type lookup both work.
        let s = self.shared.clone();
        g.set(
            "GetPlayerIdentifier",
            lua.create_function(move |_, (id, i): (PlayerId, Option<i64>)| {
                Ok(s.player(id)
                    .filter(|_| i.unwrap_or(0) == 0)
                    .map(|p| p.principal))
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetNumPlayerIdentifiers",
            lua.create_function(move |_, id: PlayerId| Ok(usize::from(s.player(id).is_some())))?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerIdentifiers",
            lua.create_function(move |_, id: PlayerId| {
                Ok(s.player(id)
                    .map(|p| p.principal)
                    .into_iter()
                    .collect::<Vec<_>>())
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "GetPlayerIdentifierByType",
            lua.create_function(move |_, (id, kind): (PlayerId, String)| {
                let prefix = format!("{}:", kind.trim_end_matches(':'));
                Ok(s.player(id)
                    .map(|p| p.principal)
                    .filter(|p| p.starts_with(&prefix)))
            })?,
        )?;
        let s = self.shared.clone();
        g.set(
            "ExecuteCommand",
            lua.create_function(move |_, line: String| {
                s.push(Action::Command(line));
                Ok(())
            })?,
        )?;
        // Run as console lines after the current call, like FiveM's (which
        // also start a resource's dependencies first).
        for (f, cmd) in [("StartResource", "ensure"), ("StopResource", "stop")] {
            let s = self.shared.clone();
            g.set(
                f,
                lua.create_function(move |_, name: String| {
                    let ok = !name.is_empty()
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
                    if ok {
                        s.push(Action::Command(format!("{cmd} {name}")));
                    }
                    Ok(ok)
                })?,
            )?;
        }
        // What the server runs, for server lists: FiveM's gametype and
        // mapname. One line of at most GAME_INFO_MAX characters.
        for (f, map) in [("SetGameType", false), ("SetMapName", true)] {
            let s = self.shared.clone();
            g.set(
                f,
                lua.create_function(move |_, text: String| {
                    let text = game_info_text(&text);
                    s.push(if map {
                        Action::MapName(text)
                    } else {
                        Action::GameType(text)
                    });
                    Ok(())
                })?,
            )?;
        }
        // Experimental: the position the player's client last reported. The
        // in-game client cannot read the game's position yet, so for real
        // players this is nil until that exists.
        let s = self.shared.clone();
        g.set(
            "GetPlayerPosition",
            lua.create_function(move |_, id: PlayerId| {
                Ok(match s.player(id).and_then(|p| p.position) {
                    Some([x, y, z]) => (Some(x), Some(y), Some(z)),
                    None => (None, None, None),
                })
            })?,
        )?;
        Ok(())
    }

    /// Runs a script file's text (`name` shows in error messages).
    pub fn exec(&self, name: &str, source: &str) -> Result<Vec<Action>> {
        self.arm();
        let r = self
            .lua
            .load(source)
            .set_name(format!("@{}/{name}", self.shared.resource))
            .set_mode(ChunkMode::Text)
            .exec();
        let actions = self.take_actions();
        r?;
        Ok(actions)
    }

    pub fn set_world(&self, world: Arc<World>) {
        *self.shared.world.lock().unwrap() = world;
    }

    pub fn commands(&self) -> Vec<CommandInfo> {
        let mut v: Vec<_> = self
            .shared
            .commands
            .lock()
            .unwrap()
            .iter()
            .map(|(n, (_, r))| CommandInfo {
                name: n.clone(),
                restricted: *r,
            })
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    pub fn accepts_net_event(&self, name: &str) -> bool {
        self.shared.net_events.lock().unwrap().contains(name)
    }

    pub fn has_handlers(&self, name: &str) -> bool {
        self.shared.handlers.lock().unwrap().contains_key(name)
    }

    /// Calls every handler of `name`. `source`: the player who sent it
    /// (the `source` global inside the handler), `None` for the server.
    /// A failing handler does not stop the others; its error is returned
    /// with the actions all of them queued.
    pub fn dispatch(
        &self,
        name: &str,
        source: Option<PlayerId>,
        args: &[Value],
    ) -> (Vec<Action>, Vec<Error>) {
        let funcs: Vec<Function> = {
            let h = self.shared.handlers.lock().unwrap();
            h.get(name)
                .map(|keys| {
                    keys.iter()
                        .filter_map(|k| self.lua.registry_value(k).ok())
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut errors = Vec::new();
        if funcs.is_empty() {
            return (self.take_actions(), errors);
        }
        // FiveM's `playerConnecting(name, setKickReason, deferrals)`.
        let connecting = match (name, source) {
            ("playerConnecting", Some(id)) => match self.connecting_args(id) {
                Ok(extra) => {
                    *self.shared.connecting.lock().unwrap() = Some((id, None));
                    Some(extra)
                }
                Err(e) => {
                    errors.push(e.into());
                    return (self.take_actions(), errors);
                }
            },
            _ => None,
        };
        for f in funcs {
            if let Err(e) = self.call(&f, source, |lua| {
                let mut v = args
                    .iter()
                    .map(|v| from_value(lua, v))
                    .collect::<mlua::Result<Vec<_>>>()?;
                if let Some(extra) = &connecting {
                    v.truncate(1);
                    v.extend(extra.iter().cloned());
                }
                Ok(MultiValue::from_vec(v))
            }) {
                errors.push(e);
            }
        }
        if connecting.is_some() {
            *self.shared.connecting.lock().unwrap() = None;
        }
        (self.take_actions(), errors)
    }

    /// [`dispatch`](Self::dispatch) for an event `CancelEvent` may cancel
    /// (`onResourceStarting`); the last value says whether a handler did.
    pub fn dispatch_cancellable(
        &self,
        name: &str,
        args: &[Value],
    ) -> (Vec<Action>, Vec<Error>, bool) {
        *self.shared.cancel.lock().unwrap() = Some(false);
        let (actions, errors) = self.dispatch(name, None, args);
        let cancelled = self.shared.cancel.lock().unwrap().take() == Some(true);
        (actions, errors, cancelled)
    }

    /// `setKickReason` and `deferrals` for a `playerConnecting` call about
    /// `player`. The deferrals keep working after the call (from a thread).
    fn connecting_args(&self, player: PlayerId) -> mlua::Result<[mlua::Value; 2]> {
        let lua = &self.lua;
        let s = self.shared.clone();
        let set_reason = lua.create_function(move |_, reason: String| {
            if let Some((id, r)) = s.connecting.lock().unwrap().as_mut()
                && *id == player
            {
                *r = Some(reason);
            }
            Ok(())
        })?;
        let op = |op: fn(Option<String>) -> ConnectOp| {
            let s = self.shared.clone();
            lua.create_function(move |_, args: MultiValue| {
                // Called as `deferrals.update(msg)` or `deferrals:update(msg)`.
                let text = match args.iter().find(|v| !v.is_table()) {
                    Some(mlua::Value::String(t)) => Some(t.to_str()?.chars().take(512).collect()),
                    _ => None,
                };
                s.push(Action::Connecting {
                    player,
                    op: op(text),
                });
                Ok(())
            })
        };
        let deferrals = lua.create_table()?;
        deferrals.set("defer", op(|_| ConnectOp::Defer)?)?;
        deferrals.set("update", op(|t| ConnectOp::Update(t.unwrap_or_default()))?)?;
        deferrals.set("done", op(ConnectOp::Done)?)?;
        Ok([
            mlua::Value::Function(set_reason),
            mlua::Value::Table(deferrals),
        ])
    }

    /// Runs a command: `(source, args, raw)` as in FiveM, source 0 for the
    /// server console. `None` if this resource has no such command.
    pub fn run_command(
        &self,
        name: &str,
        source: Option<PlayerId>,
        args: &[String],
        raw: &str,
    ) -> Option<(Vec<Action>, Option<Error>)> {
        let f: Function = {
            let c = self.shared.commands.lock().unwrap();
            let (k, _) = c.get(&name.to_ascii_lowercase())?;
            self.lua.registry_value(k).ok()?
        };
        let err = self
            .call(&f, source, |lua| {
                let t = lua.create_sequence_from(args.iter().cloned())?;
                Ok(MultiValue::from_vec(vec![
                    mlua::Value::Integer(source.map_or(0, i64::from)),
                    mlua::Value::Table(t),
                    mlua::Value::String(lua.create_string(raw)?),
                ]))
            })
            .err();
        Some((self.take_actions(), err))
    }

    fn call(
        &self,
        f: &Function,
        source: Option<PlayerId>,
        args: impl FnOnce(&Lua) -> mlua::Result<MultiValue>,
    ) -> Result<()> {
        self.arm();
        let g = self.lua.globals();
        g.set(
            "source",
            source.map_or(mlua::Value::Nil, |s| mlua::Value::Integer(s.into())),
        )?;
        let r = args(&self.lua).and_then(|a| f.call::<()>(a));
        g.set("source", mlua::Value::Nil)?;
        Ok(r?)
    }

    fn arm(&self) {
        *self.shared.deadline.lock().unwrap() = Instant::now() + CALL_BUDGET;
    }

    fn take_actions(&self) -> Vec<Action> {
        std::mem::take(&mut *self.shared.actions.lock().unwrap())
    }

    /// Resumes the threads and timers due at `now` (every server tick).
    /// A failing thread stops; its error is returned with the actions.
    pub fn tick(&self, now: Instant) -> (Vec<Action>, Vec<Error>) {
        let mut errors = Vec::new();
        self.threads.lock().unwrap().resume_due(
            &self.lua,
            now,
            || self.arm(),
            |e| errors.push(Error::Lua(e)),
        );
        (self.take_actions(), errors)
    }

    /// Backs the resource's KVP with `path` (loading what is there).
    pub fn open_kvp(&self, path: std::path::PathBuf) -> Result<()> {
        *self.kvp.lock().unwrap() = kvp::Kvp::open(path).map_err(Error::Value)?;
        Ok(())
    }

    /// Saves the resource's KVP if it changed.
    pub fn flush_kvp(&self) -> Result<()> {
        self.kvp.lock().unwrap().flush().map_err(Error::Value)
    }

    /// Runs this resource's state bag change handlers for one change.
    pub fn state_changed(
        &self,
        bag: &str,
        key: &str,
        value: &Value,
    ) -> (Vec<Action>, Option<Error>) {
        self.arm();
        let err = store::notify(&self.lua, &self.state_handlers, bag, key, value)
            .err()
            .map(Error::Lua);
        (self.take_actions(), err)
    }

    /// Threads running or about to start.
    pub fn threads(&self) -> usize {
        self.threads.lock().unwrap().count()
    }

    pub fn memory_used(&self) -> usize {
        self.lua.used_memory()
    }
}

impl Shared {
    fn push(&self, a: Action) {
        self.actions.lock().unwrap().push(a);
    }
    fn world(&self) -> Arc<World> {
        self.world.lock().unwrap().clone()
    }
    fn player(&self, id: PlayerId) -> Option<PlayerView> {
        let w = self.world();
        w.players
            .iter()
            .chain(&w.connecting)
            .find(|p| p.id == id)
            .cloned()
    }
}

/// `SetResourceKvp(Int|Float)`, `GetResourceKvp(String|Int|Float)`,
/// `DeleteResourceKvp`, `GetResourceKvpKeys(prefix)` and FiveM's
/// `StartFindKvp` / `FindKvp` / `EndFindKvp`.
fn install_kvp(lua: &Lua, store: &Arc<Mutex<kvp::Kvp>>) -> mlua::Result<()> {
    use kvp::KvpValue;
    let g = lua.globals();
    let err = mlua::Error::RuntimeError;
    let k = store.clone();
    g.set(
        "SetResourceKvp",
        lua.create_function(move |_, (key, v): (String, String)| {
            k.lock().unwrap().set(&key, KvpValue::Str(v)).map_err(err)
        })?,
    )?;
    let k = store.clone();
    g.set(
        "SetResourceKvpInt",
        lua.create_function(move |_, (key, v): (String, i64)| {
            k.lock().unwrap().set(&key, KvpValue::Int(v)).map_err(err)
        })?,
    )?;
    let k = store.clone();
    g.set(
        "SetResourceKvpFloat",
        lua.create_function(move |_, (key, v): (String, f64)| {
            k.lock().unwrap().set(&key, KvpValue::Float(v)).map_err(err)
        })?,
    )?;
    let k = store.clone();
    g.set(
        "GetResourceKvpString",
        lua.create_function(move |_, key: String| {
            Ok(match k.lock().unwrap().get(&key) {
                Some(KvpValue::Str(s)) => Some(s.clone()),
                Some(KvpValue::Int(i)) => Some(i.to_string()),
                Some(KvpValue::Float(f)) => Some(f.to_string()),
                None => None,
            })
        })?,
    )?;
    let k = store.clone();
    g.set(
        "GetResourceKvpInt",
        lua.create_function(move |_, key: String| {
            Ok(match k.lock().unwrap().get(&key) {
                Some(KvpValue::Int(i)) => *i,
                Some(KvpValue::Float(f)) => *f as i64,
                Some(KvpValue::Str(s)) => s.trim().parse().unwrap_or(0),
                None => 0,
            })
        })?,
    )?;
    let k = store.clone();
    g.set(
        "GetResourceKvpFloat",
        lua.create_function(move |_, key: String| {
            Ok(match k.lock().unwrap().get(&key) {
                Some(KvpValue::Float(f)) => *f,
                Some(KvpValue::Int(i)) => *i as f64,
                Some(KvpValue::Str(s)) => s.trim().parse().unwrap_or(0.0),
                None => 0.0,
            })
        })?,
    )?;
    let k = store.clone();
    g.set(
        "DeleteResourceKvp",
        lua.create_function(move |_, key: String| {
            k.lock().unwrap().delete(&key);
            Ok(())
        })?,
    )?;
    let k = store.clone();
    g.set(
        "GetResourceKvpKeys",
        lua.create_function(move |_, prefix: Option<String>| {
            Ok(k.lock().unwrap().keys(prefix.as_deref().unwrap_or("")))
        })?,
    )?;
    lua.load(
        r#"
        local keys, handles, last = GetResourceKvpKeys, {}, 0
        function StartFindKvp(prefix)
            last = last + 1
            handles[last] = { list = keys(prefix), at = 0 }
            return last
        end
        function FindKvp(handle)
            local h = handles[handle]
            if not h then return nil end
            h.at = h.at + 1
            return h.list[h.at]
        end
        function EndFindKvp(handle)
            handles[handle] = nil
        end
        "#,
    )
    .set_name("=kvp")
    .exec()
}

/// The server's networked entities and routing buckets, as scripts reach
/// them (the server's registry implements it).
pub trait EntityHost: Send + Sync {
    /// A new entity, owned by a player in range once one is; `None` when
    /// the server is full.
    fn create(&self, kind: EntityKind, model: u32, pos: [f32; 3], heading: f32)
    -> Option<EntityId>;
    fn delete(&self, id: EntityId) -> bool;
    /// (kind, model, state, owner) of an entity.
    fn get(&self, id: EntityId) -> Option<(EntityKind, u32, EntityState, Option<PlayerId>)>;
    /// Every entity of a kind (all kinds: `None`).
    fn all(&self, kind: Option<EntityKind>) -> Vec<EntityId>;
    fn entity_bucket(&self, id: EntityId) -> Option<u32>;
    fn set_entity_bucket(&self, id: EntityId, bucket: u32) -> bool;
    fn player_bucket(&self, player: PlayerId) -> Option<u32>;
    fn set_player_bucket(&self, player: PlayerId, bucket: u32) -> bool;
    /// An entity's orphan mode, in FiveM's numbers: 0 deleted when nobody
    /// can own it, 1 deleted when its owner leaves, 2 kept. Only writable
    /// hosts (the server) know it.
    fn orphan_mode(&self, _id: EntityId) -> Option<u8> {
        None
    }
    /// Sets the mode (0..=2); false when there is no such entity.
    fn set_orphan_mode(&self, _id: EntityId, _mode: u8) -> bool {
        false
    }
    /// An entity's own scope and ownership range in metres (`None`: the
    /// default); false when there is no such entity.
    fn set_culling_radius(&self, _id: EntityId, _radius: Option<f32>) -> bool {
        false
    }
    /// Puts an entity at `pos` (`SetEntityCoords`); false when there is no
    /// such entity.
    fn set_coords(&self, _id: EntityId, _pos: [f32; 3]) -> bool {
        false
    }
    /// Turns an entity to `rot`, pitch, roll and yaw in degrees
    /// (`SetEntityRotation`, `SetEntityHeading`); false when there is no
    /// such entity.
    fn set_rotation(&self, _id: EntityId, _rot: [f32; 3]) -> bool {
        false
    }
    /// Whether scripts may create, delete and move entities here (the
    /// server); a client only reads its copy.
    fn writable(&self) -> bool {
        true
    }
}

/// What scripts may know about the server's resources (FiveM's resource
/// functions).
pub trait ResourceHost: Send + Sync {
    /// Every resource the server knows, in a stable order.
    fn names(&self) -> Vec<String>;
    /// Whether `name` is running; `None` when there is no such resource.
    fn started(&self, name: &str) -> Option<bool>;
    /// The values of a resource's metadata key (empty when absent).
    fn metadata(&self, name: &str, key: &str) -> Vec<String>;
    /// A file of a resource (`LoadResourceFile`), if it can be read.
    fn read_file(&self, _name: &str, _path: &str) -> Option<Vec<u8>> {
        None
    }
    /// The folder of a resource (`GetResourcePath`).
    fn path(&self, _name: &str) -> Option<String> {
        None
    }
    /// Writes a file of a resource (`SaveResourceFile`); the reason when
    /// it cannot.
    fn write_file(
        &self,
        _name: &str,
        _path: &str,
        _data: &[u8],
    ) -> std::result::Result<(), String> {
        Err("resource files cannot be written here".into())
    }
}

/// Who may do what (FiveM's ACE checks), backed by the server's
/// permissions.
pub trait PermissionHost: Send + Sync {
    /// Whether `principal` (`key:...` for a player, `resource.<name>` for
    /// a resource) holds `permission`.
    fn allowed(&self, principal: &str, permission: &str) -> bool;
}

impl LuaResource {
    /// The resource functions, backed by `host` (see [`install_resource_api`]).
    pub fn install_resources(&self, host: Arc<dyn ResourceHost>) -> Result<()> {
        install_resource_api(&self.lua, host.clone())?;
        let g = self.lua.globals();
        let h = host.clone();
        g.set(
            "GetResourcePath",
            self.lua
                .create_function(move |_, name: String| Ok(h.path(&name)))?,
        )?;
        // Only into the calling resource's own folder. False, and the
        // reason in the log, when the file cannot be written.
        let (h, s) = (host, self.shared.clone());
        g.set(
            "SaveResourceFile",
            self.lua.create_function(
                move |_, (name, path, data, len): (String, String, mlua::String, Option<i64>)| {
                    let data = data.as_bytes();
                    let n = match len {
                        Some(n) if n >= 0 => (n as usize).min(data.len()),
                        _ => data.len(),
                    };
                    let r = if name == s.resource {
                        h.write_file(&name, &path, &data[..n])
                    } else {
                        Err(format!("only {}'s own files can be written", s.resource))
                    };
                    if let Err(e) = &r {
                        s.push(Action::Log {
                            resource: s.resource.clone(),
                            text: format!("SaveResourceFile({name:?}, {path:?}): {e}"),
                        });
                    }
                    Ok(r.is_ok())
                },
            )?,
        )?;
        Ok(())
    }

    /// `IsPlayerAceAllowed` and `IsAceAllowed`, backed by `host`.
    pub fn install_permissions(&self, host: Arc<dyn PermissionHost>) -> Result<()> {
        let g = self.lua.globals();
        let (h, s) = (host.clone(), self.shared.clone());
        g.set(
            "IsPlayerAceAllowed",
            self.lua
                .create_function(move |_, (id, perm): (PlayerId, String)| {
                    Ok(s.player(id).is_some_and(|p| h.allowed(&p.principal, &perm)))
                })?,
        )?;
        let principal = format!("resource.{}", self.shared.resource);
        g.set(
            "IsAceAllowed",
            self.lua
                .create_function(move |_, perm: String| Ok(host.allowed(&principal, &perm)))?,
        )?;
        Ok(())
    }

    /// `exports`, shared with the other server resources.
    pub fn install_exports(&self, exports: exports::SharedExports) -> Result<()> {
        let shared = self.shared.clone();
        let arm = Arc::new(move || *shared.deadline.lock().unwrap() = Instant::now() + CALL_BUDGET);
        Ok(exports::install(
            &self.lua,
            &self.shared.resource,
            exports,
            arm,
        )?)
    }

    /// The resource's Lua state (the JavaScript bridge runs over it).
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// What the resource's calls queued outside its own events and threads
    /// (another resource called its exports).
    pub fn take_pending(&self) -> Vec<Action> {
        self.take_actions()
    }
}

/// `GetNumResources`, `GetResourceByFindIndex` (from 0),
/// `GetResourceState` ("started", "stopped" or "missing"),
/// `GetNumResourceMetadata` and `GetResourceMetadata` (index from 0).
pub fn install_resource_api(lua: &Lua, host: Arc<dyn ResourceHost>) -> mlua::Result<()> {
    let g = lua.globals();
    let h = host.clone();
    g.set(
        "GetNumResources",
        lua.create_function(move |_, ()| Ok(h.names().len()))?,
    )?;
    let h = host.clone();
    g.set(
        "GetResourceByFindIndex",
        lua.create_function(move |_, i: i64| {
            Ok(usize::try_from(i)
                .ok()
                .and_then(|i| h.names().into_iter().nth(i)))
        })?,
    )?;
    let h = host.clone();
    g.set(
        "GetResourceState",
        lua.create_function(move |_, name: String| {
            Ok(match h.started(&name) {
                Some(true) => "started",
                Some(false) => "stopped",
                None => "missing",
            })
        })?,
    )?;
    let h = host.clone();
    g.set(
        "GetNumResourceMetadata",
        lua.create_function(move |_, (name, key): (String, String)| {
            Ok(h.metadata(&name, &key).len())
        })?,
    )?;
    let h = host.clone();
    g.set(
        "LoadResourceFile",
        lua.create_function(move |lua, (name, path): (String, String)| {
            h.read_file(&name, &path)
                .map(|b| lua.create_string(b))
                .transpose()
        })?,
    )?;
    let h = host;
    g.set(
        "GetResourceMetadata",
        lua.create_function(move |_, (name, key, i): (String, String, Option<i64>)| {
            let i = i.unwrap_or(0);
            Ok(usize::try_from(i)
                .ok()
                .and_then(|i| h.metadata(&name, &key).into_iter().nth(i)))
        })?,
    )?;
    Ok(())
}

/// A model given by name (its model key), by model key, or by a hash
/// `GetHashKey` gave for its name (see [`compat::model_hash`]).
fn model_of(lua: &Lua, v: mlua::Value) -> mlua::Result<u32> {
    match v {
        mlua::Value::String(s) => Ok(am_protocol::model_key(&s.to_str()?)),
        mlua::Value::Integer(i) => Ok(compat::model_hash(lua, i as u32)),
        mlua::Value::Number(n) if n.fract() == 0.0 => Ok(compat::model_hash(lua, n as i64 as u32)),
        other => Err(mlua::Error::RuntimeError(format!(
            "bad model {} (a name or a hash)",
            other.type_name()
        ))),
    }
}

fn entity_id(id: i64) -> Option<EntityId> {
    EntityId::try_from(id).ok().filter(|i| *i != 0)
}

impl LuaResource {
    /// The entity and routing bucket functions, backed by `host` (see
    /// [`install_entity_api`]).
    pub fn install_entities(&self, host: Arc<dyn EntityHost>) -> Result<()> {
        install_entity_api(&self.lua, host)?;
        // A joined player's state: exists, x, y, z, heading (degrees),
        // velocity x, y, z; nothing the client has not reported yet.
        let s = self.shared.clone();
        let state = self.lua.create_function(move |_, id: Option<i64>| {
            let w = s.world();
            let Some(p) = id
                .and_then(|i| PlayerId::try_from(i).ok())
                .and_then(|i| w.players.iter().find(|p| p.id == i))
            else {
                return Ok(mlua::MultiValue::new());
            };
            let n =
                |v: Option<f32>| v.map_or(mlua::Value::Nil, |x| mlua::Value::Number(f64::from(x)));
            let pos = p.position.map_or([None; 3], |v| v.map(Some));
            let vel = p.velocity.map_or([None; 3], |v| v.map(Some));
            let deg = p.heading.map(|h| h.to_degrees().rem_euclid(360.0));
            Ok(mlua::MultiValue::from_vec(vec![
                mlua::Value::Boolean(true),
                n(pos[0]),
                n(pos[1]),
                n(pos[2]),
                n(deg),
                n(vel[0]),
                n(vel[1]),
                n(vel[2]),
            ]))
        })?;
        let s = self.shared.clone();
        let teleport =
            self.lua
                .create_function(move |_, (id, x, y, z): (PlayerId, f32, f32, f32)| {
                    let pos = [x, y, z];
                    if !pos.iter().all(|v| v.is_finite()) {
                        return Err(mlua::Error::runtime("coordinates must be numbers"));
                    }
                    if pos
                        .iter()
                        .any(|v| v.abs() > am_protocol::limits::WORLD_EXTENT)
                    {
                        return Err(mlua::Error::runtime("coordinates off the map"));
                    }
                    s.push(Action::Teleport { player: id, pos });
                    Ok(())
                })?;
        // A player's health, armour and whether they are dead; 0, 0, false
        // before their game said.
        let s = self.shared.clone();
        let vitals = self.lua.create_function(move |_, id: PlayerId| {
            let v = s.player(id).and_then(|p| p.vitals).unwrap_or_default();
            Ok((v.health, v.armour, v.dead))
        })?;
        self.lua
            .load(PLAYER_PEDS_LUA)
            .set_name("=playerpeds")
            .call::<()>((state, teleport, vitals))?;
        Ok(())
    }
}

/// Players' characters on the server, as FiveM's server has them:
/// `GetPlayerPed(player)` is a handle above every entity id, and the entity
/// functions answer for it from what the player's client last reported.
const PLAYER_PEDS_LUA: &str = r#"
local state, teleport, vitals = ...
local PEDS = 131072
local function player_of(ped)
    ped = tonumber(ped)
    if ped and math.type(ped) == "integer" and ped > PEDS and state(ped - PEDS) then
        return ped - PEDS
    end
end
function GetPlayerPed(player)
    player = tonumber(player)
    if player and math.type(player) == "integer" and player > 0 and state(player) then
        return PEDS + player
    end
    return 0
end
local function over(name, mine)
    local other = rawget(_G, name)
    _G[name] = function(entity, ...)
        local id = player_of(entity)
        if id then return mine(id, ...) end
        if other then return other(entity, ...) end
    end
end
local function vec(x, y, z) return vector3(x or 0.0, y or 0.0, z or 0.0) end
over("DoesEntityExist", function() return true end)
over("GetEntityCoords", function(id)
    local _, x, y, z = state(id)
    return vec(x, y, z)
end)
over("GetEntityHeading", function(id) return select(5, state(id)) or 0.0 end)
if rawget(_G, "GetEntityVelocity") == nil then
    function GetEntityVelocity() return vec() end
end
over("GetEntityVelocity", function(id)
    local _, _, _, _, _, x, y, z = state(id)
    return vec(x, y, z)
end)
over("GetEntityType", function() return 1 end)
over("GetEntityHealth", function(id) return (vitals(id)) end)
over("GetPedArmour", function(id) return select(2, vitals(id)) end)
over("IsPedDeadOrDying", function(id) return select(3, vitals(id)) end)
over("NetworkGetEntityOwner", function(id) return id end)
over("GetEntityRoutingBucket", function(id) return GetPlayerRoutingBucket(id) end)
local move_entity = rawget(_G, "SetEntityCoords")
function SetEntityCoords(entity, x, y, z)
    if type(x) ~= "number" and x ~= nil then x, y, z = x.x, x.y, x.z end
    local id = player_of(entity)
    if id then return teleport(id, x, y, z) end
    if move_entity then return move_entity(entity, x, y, z) end
end
"#;

/// The entity and routing bucket functions, backed by `host`:
/// `CreateVehicle`, `CreatePed`, `CreateObject`, `DeleteEntity`,
/// `DoesEntityExist`, `GetEntityCoords`, `GetEntityHeading`,
/// `GetEntityModel`, `GetEntityType`, `NetworkGetEntityOwner`,
/// `GetAllVehicles`, `GetAllPeds`, `GetAllObjects`,
/// `Set/GetEntityRoutingBucket`, `Set/GetPlayerRoutingBucket`,
/// `Set/GetEntityOrphanMode`, `SetEntityDistanceCullingRadius`.
/// A read-only host (a client's copy) gets no create, delete, bucket,
/// orphan mode or radius functions.
pub fn install_entity_api(lua: &Lua, host: Arc<dyn EntityHost>) -> mlua::Result<()> {
    {
        let g = lua.globals();
        let full = || mlua::Error::RuntimeError("too many entities".into());
        let h = host.clone();
        g.set(
            "CreateVehicle",
            lua.create_function(
                move |lua, (model, x, y, z, heading): (mlua::Value, f32, f32, f32, Option<f32>)| {
                    h.create(
                        EntityKind::Vehicle,
                        model_of(lua, model)?,
                        [x, y, z],
                        heading.unwrap_or(0.0),
                    )
                    .ok_or_else(full)
                },
            )?,
        )?;
        let h = host.clone();
        g.set(
            "CreatePed",
            lua.create_function(
                move |lua,
                      (_ty, model, x, y, z, heading): (
                    mlua::Value,
                    mlua::Value,
                    f32,
                    f32,
                    f32,
                    Option<f32>,
                )| {
                    h.create(
                        EntityKind::Ped,
                        model_of(lua, model)?,
                        [x, y, z],
                        heading.unwrap_or(0.0),
                    )
                    .ok_or_else(full)
                },
            )?,
        )?;
        let h = host.clone();
        g.set(
            "CreateObject",
            lua.create_function(move |lua, (model, x, y, z): (mlua::Value, f32, f32, f32)| {
                h.create(EntityKind::Object, model_of(lua, model)?, [x, y, z], 0.0)
                    .ok_or_else(full)
            })?,
        )?;
        let h = host.clone();
        g.set(
            "DeleteEntity",
            lua.create_function(move |_, id: i64| Ok(entity_id(id).is_some_and(|i| h.delete(i))))?,
        )?;
        let h = host.clone();
        g.set(
            "DoesEntityExist",
            lua.create_function(move |_, id: i64| {
                Ok(entity_id(id).is_some_and(|i| h.get(i).is_some()))
            })?,
        )?;
        let h = host.clone();
        g.set(
            "GetEntityCoords",
            lua.create_function(move |_, id: i64| {
                Ok(match entity_id(id).and_then(|i| h.get(i)) {
                    Some((_, _, s, _)) => (Some(s.pos[0]), Some(s.pos[1]), Some(s.pos[2])),
                    None => (None, None, None),
                })
            })?,
        )?;
        let h = host.clone();
        g.set(
            "GetEntityHeading",
            lua.create_function(move |_, id: i64| {
                Ok(entity_id(id)
                    .and_then(|i| h.get(i))
                    .map(|(_, _, s, _)| s.rot[2]))
            })?,
        )?;
        let h = host.clone();
        g.set(
            "GetEntityModel",
            // The signed model key, as `GetModelKey` gives it.
            lua.create_function(move |_, id: i64| {
                Ok(entity_id(id)
                    .and_then(|i| h.get(i))
                    .map(|(_, m, _, _)| m as i32))
            })?,
        )?;
        // FiveM's numbering: 0 none, 1 ped, 2 vehicle, 3 object.
        let h = host.clone();
        g.set(
            "GetEntityType",
            lua.create_function(move |_, id: i64| {
                Ok(match entity_id(id).and_then(|i| h.get(i)) {
                    Some((EntityKind::Ped, ..)) => 1,
                    Some((EntityKind::Vehicle, ..)) => 2,
                    Some((EntityKind::Object, ..)) => 3,
                    None => 0,
                })
            })?,
        )?;
        let h = host.clone();
        g.set(
            "NetworkGetEntityOwner",
            lua.create_function(move |_, id: i64| {
                Ok(entity_id(id)
                    .and_then(|i| h.get(i))
                    .and_then(|(_, _, _, o)| o))
            })?,
        )?;
        for (name, kind) in [
            ("GetAllVehicles", EntityKind::Vehicle),
            ("GetAllPeds", EntityKind::Ped),
            ("GetAllObjects", EntityKind::Object),
        ] {
            let h = host.clone();
            g.set(
                name,
                lua.create_function(move |_, ()| Ok(h.all(Some(kind))))?,
            )?;
        }
        let h = host.clone();
        g.set(
            "GetEntityRoutingBucket",
            lua.create_function(move |_, id: i64| {
                Ok(entity_id(id).and_then(|i| h.entity_bucket(i)))
            })?,
        )?;
        let h = host.clone();
        g.set(
            "SetEntityRoutingBucket",
            lua.create_function(move |_, (id, b): (i64, u32)| {
                Ok(entity_id(id).is_some_and(|i| h.set_entity_bucket(i, b)))
            })?,
        )?;
        let h = host.clone();
        g.set(
            "GetPlayerRoutingBucket",
            lua.create_function(move |_, p: PlayerId| Ok(h.player_bucket(p)))?,
        )?;
        let h = host.clone();
        g.set(
            "SetPlayerRoutingBucket",
            lua.create_function(move |_, (p, b): (PlayerId, u32)| Ok(h.set_player_bucket(p, b)))?,
        )?;
        let h = host.clone();
        g.set(
            "GetEntityOrphanMode",
            lua.create_function(
                move |_, id: i64| Ok(entity_id(id).and_then(|i| h.orphan_mode(i))),
            )?,
        )?;
        let h = host.clone();
        g.set(
            "SetEntityOrphanMode",
            lua.create_function(move |_, (id, mode): (i64, i64)| {
                let mode = u8::try_from(mode).ok().filter(|m| *m <= 2).ok_or_else(|| {
                    mlua::Error::RuntimeError(format!("bad orphan mode {mode} (0, 1 or 2)"))
                })?;
                Ok(entity_id(id).is_some_and(|i| h.set_orphan_mode(i, mode)))
            })?,
        )?;
        let writable = host.writable();
        let h = host.clone();
        g.set(
            "SetEntityDistanceCullingRadius",
            lua.create_function(move |_, (id, radius): (i64, f32)| {
                if !radius.is_finite() || radius < 0.0 {
                    return Err(mlua::Error::RuntimeError(format!(
                        "bad radius {radius} (metres, 0 for the default)"
                    )));
                }
                let radius = (radius > 0.0).then_some(radius);
                Ok(entity_id(id).is_some_and(|i| h.set_culling_radius(i, radius)))
            })?,
        )?;
        let h = host.clone();
        g.set(
            "GetEntityRotation",
            lua.create_function(move |_, (id, _order): (i64, Option<mlua::Value>)| {
                Ok(match entity_id(id).and_then(|i| h.get(i)) {
                    Some((_, _, s, _)) => (Some(s.rot[0]), Some(s.rot[1]), Some(s.rot[2])),
                    None => (None, None, None),
                })
            })?,
        )?;
        if writable {
            let h = host.clone();
            g.set(
                "SetEntityCoords",
                lua.create_function(move |_, (id, x, y, z): (i64, f32, f32, f32)| {
                    let pos = [x, y, z];
                    if !pos.iter().all(|v| v.is_finite()) {
                        return Err(mlua::Error::runtime("coordinates must be numbers"));
                    }
                    if pos
                        .iter()
                        .any(|v| v.abs() > am_protocol::limits::WORLD_EXTENT)
                    {
                        return Err(mlua::Error::runtime("coordinates off the map"));
                    }
                    Ok(entity_id(id).is_some_and(|i| h.set_coords(i, pos)))
                })?,
            )?;
            let h = host.clone();
            g.set(
                "SetEntityRotation",
                // The rotation order and the last flag are FiveM's; only
                // its default order (2) is kept.
                lua.create_function(
                    move |_,
                          (id, pitch, roll, yaw, _order, _p5): (
                        i64,
                        f32,
                        f32,
                        f32,
                        Option<mlua::Value>,
                        Option<mlua::Value>,
                    )| {
                        let rot = angles([pitch, roll, yaw])?;
                        Ok(entity_id(id).is_some_and(|i| h.set_rotation(i, rot)))
                    },
                )?,
            )?;
            let h = host.clone();
            g.set(
                "SetEntityHeading",
                lua.create_function(move |_, (id, heading): (i64, f32)| {
                    let Some(i) = entity_id(id) else {
                        return Ok(false);
                    };
                    let Some((_, _, s, _)) = h.get(i) else {
                        return Ok(false);
                    };
                    let rot = angles([s.rot[0], s.rot[1], heading])?;
                    Ok(h.set_rotation(i, rot))
                })?,
            )?;
        }
        if !writable {
            for name in [
                "CreateVehicle",
                "CreatePed",
                "CreateObject",
                "DeleteEntity",
                "SetEntityRoutingBucket",
                "SetPlayerRoutingBucket",
                "GetEntityOrphanMode",
                "SetEntityOrphanMode",
                "SetEntityDistanceCullingRadius",
            ] {
                g.set(name, mlua::Value::Nil)?;
            }
        }
        compat::coords_as_vectors(lua, &["GetEntityCoords", "GetEntityRotation"])?;
        Ok(())
    }
}

/// Angles in degrees as kept: finite, each brought into -180..=180.
fn angles(rot: [f32; 3]) -> mlua::Result<[f32; 3]> {
    if !rot.iter().all(|v| v.is_finite()) {
        return Err(mlua::Error::runtime("angles must be numbers"));
    }
    Ok(rot.map(|a| {
        let a = a.rem_euclid(360.0);
        if a > 180.0 { a - 360.0 } else { a }
    }))
}

fn target_of(t: i64) -> mlua::Result<Target> {
    match t {
        -1 => Ok(Target::All),
        id if id > 0 && id <= i64::from(u32::MAX) => Ok(Target::Player(id as PlayerId)),
        _ => Err(mlua::Error::RuntimeError(format!(
            "bad target {t} (a player id, or -1 for everyone)"
        ))),
    }
}

fn display(v: &mlua::Value) -> String {
    match v {
        mlua::Value::Nil => "nil".into(),
        mlua::Value::Boolean(b) => b.to_string(),
        mlua::Value::Integer(i) => i.to_string(),
        // As Lua prints them: 1.0, not 1.
        mlua::Value::Number(n) if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 => {
            format!("{n:.1}")
        }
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

fn to_values(args: &MultiValue) -> mlua::Result<Vec<Value>> {
    args.iter().map(|v| to_value(v, 0)).collect()
}

/// Lua to [`Value`]. A table whose keys are exactly 1..n is a list,
/// anything else a map. Functions and userdata cannot cross.
pub fn to_value(v: &mlua::Value, depth: usize) -> mlua::Result<Value> {
    if depth >= limits::VALUE_DEPTH {
        return Err(mlua::Error::RuntimeError("value nesting too deep".into()));
    }
    Ok(match v {
        mlua::Value::Nil => Value::Nil,
        mlua::Value::Boolean(b) => Value::Bool(*b),
        mlua::Value::Integer(i) => Value::Int(*i),
        mlua::Value::Number(n) => Value::Float(*n),
        mlua::Value::String(s) => match s.to_str() {
            Ok(t) => Value::Str(t.to_owned()),
            Err(_) => Value::Bytes(s.as_bytes().to_vec()),
        },
        mlua::Value::Table(t) => {
            let len = t.raw_len();
            let mut count = 0usize;
            let mut pairs = Vec::new();
            for kv in t.pairs::<mlua::Value, mlua::Value>() {
                let (k, val) = kv?;
                count += 1;
                pairs.push((k, val));
            }
            if count == len && len > 0 {
                let mut list = Vec::with_capacity(len);
                for i in 1..=len {
                    list.push(to_value(&t.raw_get::<mlua::Value>(i)?, depth + 1)?);
                }
                Value::List(list)
            } else {
                let mut m = Vec::with_capacity(pairs.len());
                for (k, val) in &pairs {
                    m.push((to_value(k, depth + 1)?, to_value(val, depth + 1)?));
                }
                Value::Map(m)
            }
        }
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "a {} cannot be sent",
                other.type_name()
            )));
        }
    })
}

pub fn from_value(lua: &Lua, v: &Value) -> mlua::Result<mlua::Value> {
    Ok(match v {
        Value::Nil => mlua::Value::Nil,
        Value::Bool(b) => mlua::Value::Boolean(*b),
        Value::Int(i) => mlua::Value::Integer(*i),
        Value::Float(f) => mlua::Value::Number(*f),
        Value::Str(s) => mlua::Value::String(lua.create_string(s)?),
        Value::Bytes(b) => mlua::Value::String(lua.create_string(b)?),
        Value::List(l) => {
            let t = lua.create_table_with_capacity(l.len(), 0)?;
            for (i, x) in l.iter().enumerate() {
                t.raw_set(i + 1, from_value(lua, x)?)?;
            }
            mlua::Value::Table(t)
        }
        Value::Map(m) => {
            let t = lua.create_table_with_capacity(0, m.len())?;
            for (k, x) in m {
                let k = from_value(lua, k)?;
                if !k.is_nil() {
                    t.raw_set(k, from_value(lua, x)?)?;
                }
            }
            mlua::Value::Table(t)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_command_from_the_brief() {
        let r = LuaResource::new("hello").unwrap();
        r.exec("server.lua", r#"RegisterCommand("hello", function(source, args) print("Hello from AmericanM!", source, #args) end)"#).unwrap();
        assert_eq!(
            r.commands(),
            [CommandInfo {
                name: "hello".into(),
                restricted: false
            }]
        );
        let (actions, err) = r
            .run_command("hello", Some(3), &["a".into(), "b".into()], "hello a b")
            .unwrap();
        assert!(err.is_none());
        assert_eq!(
            actions,
            [Action::Log {
                resource: "hello".into(),
                text: "Hello from AmericanM!\t3\t2".into()
            }]
        );
        assert!(r.run_command("nope", None, &[], "nope").is_none());
    }

    /// One vehicle, read only (a client's copy).
    struct OneCar;
    impl EntityHost for OneCar {
        fn create(&self, _: EntityKind, _: u32, _: [f32; 3], _: f32) -> Option<EntityId> {
            None
        }
        fn delete(&self, _: EntityId) -> bool {
            false
        }
        fn get(&self, id: EntityId) -> Option<(EntityKind, u32, EntityState, Option<PlayerId>)> {
            (id == 4).then(|| {
                let state = EntityState {
                    pos: [1.0, 2.0, 3.0],
                    ..Default::default()
                };
                (EntityKind::Vehicle, 99, state, Some(2))
            })
        }
        fn all(&self, _: Option<EntityKind>) -> Vec<EntityId> {
            vec![4]
        }
        fn entity_bucket(&self, _: EntityId) -> Option<u32> {
            Some(0)
        }
        fn set_entity_bucket(&self, _: EntityId, _: u32) -> bool {
            false
        }
        fn player_bucket(&self, _: PlayerId) -> Option<u32> {
            Some(0)
        }
        fn set_player_bucket(&self, _: PlayerId, _: u32) -> bool {
            false
        }
        fn writable(&self) -> bool {
            false
        }
    }

    /// A server's host with entity 4, recording what scripts move.
    #[derive(Default)]
    struct Mover(Mutex<Vec<(EntityId, [f32; 3])>>);
    impl EntityHost for Mover {
        fn create(&self, _: EntityKind, _: u32, _: [f32; 3], _: f32) -> Option<EntityId> {
            None
        }
        fn delete(&self, _: EntityId) -> bool {
            false
        }
        fn get(&self, id: EntityId) -> Option<(EntityKind, u32, EntityState, Option<PlayerId>)> {
            OneCar.get(id)
        }
        fn all(&self, _: Option<EntityKind>) -> Vec<EntityId> {
            vec![4]
        }
        fn entity_bucket(&self, _: EntityId) -> Option<u32> {
            Some(0)
        }
        fn set_entity_bucket(&self, _: EntityId, _: u32) -> bool {
            false
        }
        fn player_bucket(&self, _: PlayerId) -> Option<u32> {
            Some(0)
        }
        fn set_player_bucket(&self, _: PlayerId, _: u32) -> bool {
            false
        }
        fn set_coords(&self, id: EntityId, pos: [f32; 3]) -> bool {
            self.0.lock().unwrap().push((id, pos));
            id == 4
        }
    }

    #[test]
    fn set_entity_coords_moves_entities_and_players() {
        let r = LuaResource::new("admin").unwrap();
        let host = Arc::new(Mover::default());
        r.install_entities(host.clone()).unwrap();
        r.set_world(Arc::new(World {
            players: vec![PlayerView {
                id: 3,
                position: Some([10.0, 20.0, 5.0]),
                ..Default::default()
            }],
            connecting: vec![],
        }));
        let actions = r
            .exec(
                "server.lua",
                r#"print(SetEntityCoords(4, vector3(1.0, 2.0, 3.0)), SetEntityCoords(5, 0.0, 0.0, 0.0))
                SetEntityCoords(GetPlayerPed(3), 7.0, 8.0, 9.0)"#,
            )
            .unwrap();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::Log { text, .. } if text == "true\tfalse"))
        );
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Teleport { player: 3, pos } if *pos == [7.0, 8.0, 9.0]
        )));
        assert_eq!(
            *host.0.lock().unwrap(),
            [(4, [1.0, 2.0, 3.0]), (5, [0.0, 0.0, 0.0])]
        );
        assert!(r.exec("off.lua", "SetEntityCoords(4, 0, 1e9, 0)").is_err());
    }

    /// A server's host with entity 4, recording what scripts turn.
    #[derive(Default)]
    struct Turner(Mutex<Vec<(EntityId, [f32; 3])>>);
    impl EntityHost for Turner {
        fn create(&self, _: EntityKind, _: u32, _: [f32; 3], _: f32) -> Option<EntityId> {
            None
        }
        fn delete(&self, _: EntityId) -> bool {
            false
        }
        fn get(&self, id: EntityId) -> Option<(EntityKind, u32, EntityState, Option<PlayerId>)> {
            OneCar.get(id).map(|(k, m, mut s, o)| {
                s.rot = [5.0, -3.0, 45.0];
                (k, m, s, o)
            })
        }
        fn all(&self, _: Option<EntityKind>) -> Vec<EntityId> {
            vec![4]
        }
        fn entity_bucket(&self, _: EntityId) -> Option<u32> {
            Some(0)
        }
        fn set_entity_bucket(&self, _: EntityId, _: u32) -> bool {
            false
        }
        fn player_bucket(&self, _: PlayerId) -> Option<u32> {
            Some(0)
        }
        fn set_player_bucket(&self, _: PlayerId, _: u32) -> bool {
            false
        }
        fn set_rotation(&self, id: EntityId, rot: [f32; 3]) -> bool {
            self.0.lock().unwrap().push((id, rot));
            id == 4
        }
    }

    /// A server's host recording the models scripts create.
    #[derive(Default)]
    struct Maker(Mutex<Vec<(EntityKind, u32)>>);
    impl EntityHost for Maker {
        fn create(&self, kind: EntityKind, model: u32, _: [f32; 3], _: f32) -> Option<EntityId> {
            self.0.lock().unwrap().push((kind, model));
            Some(1)
        }
        fn delete(&self, _: EntityId) -> bool {
            false
        }
        fn get(&self, _: EntityId) -> Option<(EntityKind, u32, EntityState, Option<PlayerId>)> {
            None
        }
        fn all(&self, _: Option<EntityKind>) -> Vec<EntityId> {
            Vec::new()
        }
        fn entity_bucket(&self, _: EntityId) -> Option<u32> {
            None
        }
        fn set_entity_bucket(&self, _: EntityId, _: u32) -> bool {
            false
        }
        fn player_bucket(&self, _: PlayerId) -> Option<u32> {
            None
        }
        fn set_player_bucket(&self, _: PlayerId, _: u32) -> bool {
            false
        }
    }

    #[test]
    fn models_by_name_use_the_model_key() {
        let r = LuaResource::new("make").unwrap();
        let host = Arc::new(Maker::default());
        r.install_entities(host.clone()).unwrap();
        let actions = r
            .exec(
                "make.lua",
                r#"CreateVehicle("Sultan", 0, 0, 0)
                CreateVehicle(GetHashKey("sultan"), 0, 0, 0)
                CreateVehicle(GetModelKey("sultan"), 0, 0, 0)
                CreateVehicle(0x41c94862, 0, 0, 0)
                CreatePed(4, "a_m_y_aa_genpop_casual_mixed_mid_00", 0, 0, 0)
                CreateObject(GetHashKey("crane_batchlod") * 1.0, 0, 0, 0)
                CreateVehicle(GetHashKey("RAIN") ~ 1, 0, 0, 0)
                print(GetModelKey("sultan"), GetHashKey("sultan"))"#,
            )
            .unwrap();
        let sultan = am_protocol::model_key("sultan");
        assert_eq!(sultan, 0x41c9_4862);
        assert_eq!(
            *host.0.lock().unwrap(),
            [
                (EntityKind::Vehicle, sultan),
                (EntityKind::Vehicle, sultan),
                (EntityKind::Vehicle, sultan),
                (EntityKind::Vehicle, sultan),
                (EntityKind::Ped, 0x1689_9f6d),
                (EntityKind::Object, 0x065b_4d13),
                // A hash GetHashKey never gave is taken as it is.
                (EntityKind::Vehicle, am_protocol::joaat("rain") ^ 1),
            ]
        );
        let printed: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            printed,
            [format!(
                "{}\t{}",
                sultan as i32,
                am_protocol::joaat("sultan") as i32
            )]
        );
    }

    #[test]
    fn scripts_read_and_set_rotations() {
        let r = LuaResource::new("turn").unwrap();
        let host = Arc::new(Turner::default());
        r.install_entities(host.clone()).unwrap();
        let actions = r
            .exec(
                "turn.lua",
                r#"local rot = GetEntityRotation(4)
                print(rot.x, rot.y, rot.z, GetEntityRotation(9).x)
                print(SetEntityRotation(4, 10.0, 0.0, 270.0, 2, true), SetEntityHeading(4, -450.0), SetEntityRotation(9, 0, 0, 0))"#,
            )
            .unwrap();
        let printed: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(printed, ["5.0\t-3.0\t45.0\t0.0", "true\ttrue\tfalse"]);
        // 270 is -90; the heading keeps pitch and roll, and -450 is -90.
        assert_eq!(
            *host.0.lock().unwrap(),
            [
                (4, [10.0, 0.0, -90.0]),
                (4, [5.0, -3.0, -90.0]),
                (9, [0.0, 0.0, 0.0])
            ]
        );
        assert!(
            r.exec("nan.lua", "SetEntityRotation(4, 0/0, 0, 0)")
                .is_err()
        );
    }
    #[test]
    fn read_only_hosts_have_no_create_or_delete() {
        let r = LuaResource::new("look").unwrap();
        r.install_entities(Arc::new(OneCar)).unwrap();
        let actions = r
            .exec(
                "client.lua",
                r#"local at = GetEntityCoords(GetAllVehicles()[1])
                print(at.x, at.z, GetEntityModel(4), NetworkGetEntityOwner(4), GetEntityType(4))
                print(CreateVehicle == nil, DeleteEntity == nil, SetPlayerRoutingBucket == nil, SetEntityOrphanMode == nil, GetEntityOrphanMode == nil, SetEntityDistanceCullingRadius == nil)"#,
            )
            .unwrap();
        let lines: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            ["1.0\t3.0\t99\t2\t2", "true\ttrue\ttrue\ttrue\ttrue\ttrue"]
        );
    }

    #[test]
    fn players_peds_answer_the_entity_functions() {
        let r = LuaResource::new("near").unwrap();
        r.install_entities(Arc::new(OneCar)).unwrap();
        r.set_world(Arc::new(World {
            players: vec![
                PlayerView {
                    id: 3,
                    name: "Jason".into(),
                    position: Some([10.0, 20.0, 5.0]),
                    heading: Some(std::f32::consts::FRAC_PI_2),
                    velocity: Some([1.0, 0.0, 0.0]),
                    ..Default::default()
                },
                PlayerView {
                    id: 7,
                    name: "Lucia".into(),
                    ..Default::default()
                },
            ],
            connecting: vec![PlayerView {
                id: 9,
                ..Default::default()
            }],
        }));
        let actions = r
            .exec(
                "server.lua",
                r#"local ped = GetPlayerPed("3")
                local at, v = GetEntityCoords(ped), GetEntityVelocity(ped)
                print(ped - 131072, at.x, at.y, at.z, GetEntityHeading(ped), v.x, #(at - vector3(10.0, 20.0, 5.0)))
                print(DoesEntityExist(ped), GetEntityType(ped), NetworkGetEntityOwner(ped), GetEntityRoutingBucket(ped))
                local lucia = GetPlayerPed(7)
                print(GetEntityCoords(lucia).x, GetPlayerPed(9), GetPlayerPed(42), DoesEntityExist(131072 + 42))
                print(GetEntityCoords(4).x, GetEntityType(4), DoesEntityExist(4), GetEntityVelocity(4).x)"#,
            )
            .unwrap();
        let lines: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "3\t10.0\t20.0\t5.0\t90.0\t1.0\t0.0",
                "true\t1\t3\t0",
                // No position yet; still joining; unknown.
                "0.0\t0\t0\tfalse",
                // Entities as before.
                "1.0\t2\ttrue\t0.0",
            ]
        );
    }

    #[test]
    fn set_entity_coords_moves_a_players_character() {
        let r = LuaResource::new("admin").unwrap();
        r.install_entities(Arc::new(OneCar)).unwrap();
        r.set_world(Arc::new(World {
            players: vec![PlayerView {
                id: 3,
                position: Some([10.0, 20.0, 5.0]),
                ..Default::default()
            }],
            connecting: vec![],
        }));
        let actions = r
            .exec(
                "server.lua",
                r#"SetEntityCoords(GetPlayerPed(3), 1.5, -2.0, 30.0, false, false, false, true)
                SetEntityCoords(GetPlayerPed("3"), vector3(4.0, 5.0, 6.0))
                SetEntityCoords(131072 + 42, 1.0, 1.0, 1.0)"#,
            )
            .unwrap();
        let moves: Vec<_> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Teleport { player, pos } => Some((*player, *pos)),
                _ => None,
            })
            .collect();
        assert_eq!(moves, [(3, [1.5, -2.0, 30.0]), (3, [4.0, 5.0, 6.0])]);
        assert!(
            r.exec("off.lua", "SetEntityCoords(GetPlayerPed(3), 1e9, 0, 0)")
                .is_err()
        );
        assert!(
            r.exec("nan.lua", "SetEntityCoords(GetPlayerPed(3), 0, 0/0, 0)")
                .is_err()
        );
    }

    struct TwoResources;
    impl ResourceHost for TwoResources {
        fn names(&self) -> Vec<String> {
            vec!["map".into(), "spawn".into()]
        }
        fn started(&self, name: &str) -> Option<bool> {
            match name {
                "map" => Some(true),
                "spawn" => Some(false),
                _ => None,
            }
        }
        fn metadata(&self, name: &str, key: &str) -> Vec<String> {
            match (name, key) {
                ("map", "spawnpoint") => vec!["1,2,3".into(), "4,5,6".into()],
                _ => vec![],
            }
        }
        fn read_file(&self, name: &str, path: &str) -> Option<Vec<u8>> {
            (name == "map" && path == "a.txt").then(|| b"one two".to_vec())
        }
    }

    #[test]
    fn game_type_and_map_name_are_one_clean_line() {
        let r = LuaResource::new("freeroam").unwrap();
        let long = "m".repeat(100);
        let acts = r
            .exec(
                "s.lua",
                &format!(
                    r#"SetGameType("  Free\nroam ")
                    SetMapName("{long}")
                    SetMapName("")"#
                ),
            )
            .unwrap();
        assert_eq!(
            acts,
            [
                Action::GameType("Free roam".into()),
                Action::MapName("m".repeat(GAME_INFO_MAX)),
                Action::MapName(String::new()),
            ]
        );
        assert_eq!(game_info_text("\tżółw\u{7}"), "żółw");
    }

    #[test]
    fn identifiers_commands_and_resource_files() {
        let r = LuaResource::new("admin").unwrap();
        r.install_resources(Arc::new(TwoResources)).unwrap();
        r.set_world(Arc::new(World {
            players: vec![PlayerView {
                id: 3,
                name: "Jason".into(),
                principal: "key:ab".into(),
                position: None,
                ping: Default::default(),
                ..Default::default()
            }],
            connecting: vec![],
        }));
        let acts = r
            .exec(
                "s.lua",
                r#"print(GetNumPlayerIdentifiers(3), GetPlayerIdentifier(3), GetPlayerIdentifier(3, 0), GetPlayerIdentifier(3, 1))
                print(#GetPlayerIdentifiers(3), GetPlayerIdentifiers(3)[1], #GetPlayerIdentifiers(9), GetNumPlayerIdentifiers(9))
                print(GetPlayerIdentifierByType(3, "key"), GetPlayerIdentifierByType(3, "license"))
                local f = LoadResourceFile("map", "a.txt")
                print(#f, f:sub(5), LoadResourceFile("map", "b.txt"))
                ExecuteCommand("say hi")
                print(StartResource("spawn"), StopResource("bad name"))"#,
            )
            .unwrap();
        assert_eq!(
            acts,
            [
                "1	key:ab	key:ab	nil",
                "1	key:ab	0	0",
                "key:ab	nil",
                "7	two	nil",
            ]
            .map(|t| Action::Log {
                resource: "admin".into(),
                text: t.into()
            })
            .into_iter()
            .chain([
                Action::Command("say hi".into()),
                Action::Command("ensure spawn".into()),
                Action::Log {
                    resource: "admin".into(),
                    text: "true	false".into()
                },
            ])
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn resource_functions_list_states_and_metadata() {
        let r = LuaResource::new("look").unwrap();
        r.install_resources(Arc::new(TwoResources)).unwrap();
        let actions = r
            .exec(
                "server.lua",
                r#"print(GetNumResources(), GetResourceByFindIndex(1), GetResourceByFindIndex(2))
                print(GetResourceState("map"), GetResourceState("spawn"), GetResourceState("x"))
                print(GetNumResourceMetadata("map", "spawnpoint"), GetResourceMetadata("map", "spawnpoint", 1),
                      GetResourceMetadata("map", "spawnpoint", 2), GetNumResourceMetadata("spawn", "spawnpoint"))"#,
            )
            .unwrap();
        let lines: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "2\tspawn\tnil",
                "started\tstopped\tmissing",
                "2\t4,5,6\tnil\t0"
            ]
        );
    }

    /// Remembers what `SaveResourceFile` wrote.
    #[derive(Default)]
    struct Files(Mutex<Vec<(String, String, Vec<u8>)>>);
    impl ResourceHost for Files {
        fn names(&self) -> Vec<String> {
            vec!["notes".into()]
        }
        fn started(&self, _: &str) -> Option<bool> {
            Some(true)
        }
        fn metadata(&self, _: &str, _: &str) -> Vec<String> {
            vec![]
        }
        fn path(&self, name: &str) -> Option<String> {
            (name == "notes").then(|| "/srv/resources/notes".into())
        }
        fn write_file(
            &self,
            name: &str,
            path: &str,
            data: &[u8],
        ) -> std::result::Result<(), String> {
            if path.contains("..") {
                return Err("bad path".into());
            }
            self.0
                .lock()
                .unwrap()
                .push((name.into(), path.into(), data.to_vec()));
            Ok(())
        }
    }

    fn log_lines(actions: &[Action]) -> Vec<&str> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Log { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn resources_save_only_their_own_files() {
        let files = Arc::new(Files::default());
        let r = LuaResource::new("notes").unwrap();
        r.install_resources(files.clone()).unwrap();
        let actions = r
            .exec(
                "s.lua",
                r#"print(GetResourcePath("notes"), GetResourcePath("gone"))
                print(SaveResourceFile("notes", "data/a.json", "hello world", 5),
                      SaveResourceFile("notes", "b.txt", "all", -1),
                      SaveResourceFile("other", "x.txt", "no"),
                      SaveResourceFile("notes", "../x.txt", "no"))"#,
            )
            .unwrap();
        let lines = log_lines(&actions);
        assert_eq!(lines[0], "/srv/resources/notes\tnil");
        assert!(lines[1].contains("only notes's own files"), "{lines:?}");
        assert!(lines[2].contains("bad path"), "{lines:?}");
        assert_eq!(lines[3], "true\ttrue\tfalse\tfalse");
        assert_eq!(
            *files.0.lock().unwrap(),
            [
                ("notes".into(), "data/a.json".into(), b"hello".to_vec()),
                ("notes".into(), "b.txt".into(), b"all".to_vec()),
            ]
        );
    }

    struct Aces;
    impl PermissionHost for Aces {
        fn allowed(&self, principal: &str, permission: &str) -> bool {
            matches!(
                (principal, permission),
                ("key:ab", "command.kick") | ("resource.admin", "command")
            )
        }
    }

    #[test]
    fn ace_checks_ask_the_server() {
        let r = LuaResource::new("admin").unwrap();
        r.install_permissions(Arc::new(Aces)).unwrap();
        r.set_world(Arc::new(World {
            players: vec![PlayerView {
                id: 3,
                principal: "key:ab".into(),
                ..Default::default()
            }],
            connecting: vec![],
        }));
        let actions = r
            .exec(
                "s.lua",
                r#"print(IsPlayerAceAllowed(3, "command.kick"), IsPlayerAceAllowed("3", "command.kick"),
                         IsPlayerAceAllowed(3, "command.ban"), IsPlayerAceAllowed(9, "command.kick"),
                         IsAceAllowed("command"), IsAceAllowed("command.kick"), GetGameName())"#,
            )
            .unwrap();
        assert_eq!(
            log_lines(&actions),
            ["true\ttrue\tfalse\tfalse\ttrue\tfalse\tgta6"]
        );
    }

    #[test]
    fn resource_starting_can_be_cancelled() {
        let r = LuaResource::new("guard").unwrap();
        r.exec(
            "s.lua",
            r#"AddEventHandler("onResourceStarting", function(name)
                   if name == "cheats" then CancelEvent() end
               end)"#,
        )
        .unwrap();
        let start =
            |name: &str| r.dispatch_cancellable("onResourceStarting", &[Value::Str(name.into())]);
        let (_, errors, cancelled) = start("cheats");
        assert!(errors.is_empty() && cancelled);
        let (_, errors, cancelled) = start("chat");
        assert!(errors.is_empty() && !cancelled);
        // Outside it, CancelEvent is an error again.
        let e = r.exec("t.lua", "CancelEvent()").unwrap_err().to_string();
        assert!(e.contains("only playerConnecting"), "{e}");
        // And the sandbox's `os` has the clock only.
        let actions = r
            .exec(
                "u.lua",
                "print(type(os.time()), type(os.date('*t')), os.execute, os.remove, io)",
            )
            .unwrap();
        assert_eq!(log_lines(&actions), ["number\ttable\tnil\tnil\tnil"]);
    }

    #[test]
    fn promises_settle_and_threads_await_them() {
        let r = LuaResource::new("p").unwrap();
        let acts = r
            .exec(
                "server.lua",
                r#"local p = promise.new()
                CreateThread(function()
                    print("got", Citizen.Await(p))
                    print(pcall(Citizen.Await, promise.reject("no")))
                    print(table.concat(Citizen.Await(promise.all({ promise.resolve(1), p })), ","))
                end)
                p:next(function(v) return v * 2 end):next(function(v) print("next", v) end)
                print(pcall(Citizen.Await, p))
                SetTimeout(10, function() p:resolve(21) p:resolve(5) end)"#,
            )
            .unwrap();
        let log = |acts: &[Action]| -> Vec<String> {
            acts.iter()
                .filter_map(|a| match a {
                    Action::Log { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let first = log(&acts);
        assert_eq!(first.len(), 1);
        assert!(
            first[0].starts_with("false\t") && first[0].contains("inside CreateThread"),
            "{first:?}"
        );
        let t0 = Instant::now();
        let mut lines = Vec::new();
        for ms in [0, 20, 40, 60] {
            let (acts, errs) = r.tick(t0 + Duration::from_millis(ms));
            assert!(errs.is_empty(), "{errs:?}");
            lines.extend(log(&acts));
        }
        assert_eq!(lines, ["next\t42", "got\t21", "false\tno", "1,21"]);
        assert_eq!(r.threads(), 0);
    }

    #[test]
    fn server_timers_run_on_ticks() {
        let r = LuaResource::new("timers").unwrap();
        r.exec(
            "server.lua",
            r#"SetTimeout(50, function() print("later") end)
               CreateThread(function() Wait(0) error("oops") end)"#,
        )
        .unwrap();
        assert_eq!(r.threads(), 2);
        let t0 = Instant::now();
        let (acts, errs) = r.tick(t0);
        assert!(acts.is_empty() && errs.is_empty());
        let (acts, errs) = r.tick(t0 + Duration::from_millis(60));
        assert_eq!(
            acts,
            [Action::Log {
                resource: "timers".into(),
                text: "later".into()
            }]
        );
        assert_eq!(errs.len(), 1);
        assert_eq!(r.threads(), 0);
    }

    #[test]
    fn state_bags_and_convars_are_shared() {
        let store = store::SharedStore::default();
        store
            .lock()
            .unwrap()
            .set_convar("max_cars", "12", false)
            .unwrap();
        let a = LuaResource::with_store("a", store.clone()).unwrap();
        let b = LuaResource::with_store("b", store.clone()).unwrap();
        a.exec(
            "a.lua",
            r#"GlobalState.round = 3
               Player(7).state:set("job", { name = "taxi", rank = 2 })
               SetConvarReplicated("mode", "race")
               assert(GlobalState.round == 3 and Player(7).state.job.rank == 2)
               assert(GetConvarInt("max_cars", 0) == 12 and GetConvar("nope", "x") == "x")"#,
        )
        .unwrap();
        b.exec(
            "b.lua",
            r#"seen = {}
               AddStateBagChangeHandler("round", nil, function(bag, key, value)
                   seen[#seen + 1] = bag .. "." .. key .. "=" .. tostring(value)
               end)
               assert(GlobalState.round == 3 and GetConvar("mode") == "race")"#,
        )
        .unwrap();
        let changes = store.lock().unwrap().take_changes();
        assert_eq!(changes.len(), 3);
        for c in changes {
            if let store::Change::Bag { bag, key, value } = c {
                let (_, err) = b.state_changed(&bag, &key, &value);
                assert!(err.is_none());
            }
        }
        let seen: Vec<String> = b.lua.load("return seen").eval().unwrap();
        assert_eq!(seen, ["global.round=3"]);
    }

    #[test]
    fn kvp_is_saved_and_found_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/kvp/bank.json");
        let r = LuaResource::new("bank").unwrap();
        r.open_kvp(path.clone()).unwrap();
        r.exec(
            "s.lua",
            r#"SetResourceKvpInt("cash:alice", 250)
               SetResourceKvpInt("cash:bob", 10)
               SetResourceKvpFloat("rate", 1.5)
               SetResourceKvp("motd", "hello")
               DeleteResourceKvp("cash:bob")"#,
        )
        .unwrap();
        r.flush_kvp().unwrap();

        let r = LuaResource::new("bank").unwrap();
        r.open_kvp(path).unwrap();
        let out = r
            .exec(
                "s.lua",
                r#"local h, found = StartFindKvp("cash:"), {}
                   while true do
                       local k = FindKvp(h)
                       if not k then break end
                       found[#found + 1] = k
                   end
                   EndFindKvp(h)
                   print(table.concat(found, ","), GetResourceKvpInt("cash:alice"),
                         GetResourceKvpFloat("rate"), GetResourceKvpString("motd"),
                         GetResourceKvpString("none"))"#,
            )
            .unwrap();
        assert_eq!(
            out,
            [Action::Log {
                resource: "bank".into(),
                text: "cash:alice\t250\t1.5\thello\tnil".into()
            }]
        );
    }

    #[test]
    fn the_sandbox_has_no_way_out() {
        let r = LuaResource::new("evil").unwrap();
        for code in [
            "io.open('x', 'w')",
            "os.execute('calc')",
            "require('socket')",
            "load('return 1')()",
            "dofile('C:/Windows/win.ini')",
            "package.loadlib('x.dll', 'f')",
            "debug.getregistry()",
            "string.dump(print)",
        ] {
            assert!(r.exec("t.lua", code).is_err(), "{code} should fail");
        }
    }

    #[test]
    fn runaway_scripts_are_stopped() {
        let r = LuaResource::new("loop").unwrap();
        let t = Instant::now();
        let e = r.exec("t.lua", "while true do end").unwrap_err();
        assert!(e.to_string().contains("time budget"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(2));
        let e = r
            .exec(
                "t.lua",
                "local t = {} for i = 1, 1e9 do t[i] = ('x'):rep(1024) .. i end",
            )
            .unwrap_err();
        assert!(
            e.to_string().to_lowercase().contains("memory")
                || e.to_string().contains("time budget"),
            "{e}"
        );
        // A loop inside a coroutine is stopped too (the hook reaches every
        // thread, not only the main one).
        let t = Instant::now();
        for code in [
            "coroutine.wrap(function() while true do end end)()",
            "local c = coroutine.create(function() while true do end end) coroutine.resume(c)",
        ] {
            let r = LuaResource::new("co").unwrap();
            let e = r.exec("t.lua", code);
            assert!(
                format!("{e:?}").contains("time budget") || e.is_ok(),
                "{code}: {e:?}"
            );
        }
        assert!(t.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn events_values_and_net_event_registration() {
        let r = LuaResource::new("chat").unwrap();
        r.exec(
            "s.lua",
            r#"
            RegisterNetEvent("chat:say", function(msg, meta)
                TriggerClientEvent("chat:show", -1, source, msg, meta.color, {1, 2, 3})
            end)
            AddEventHandler("local:only", function() end)
            "#,
        )
        .unwrap();
        assert!(r.accepts_net_event("chat:say"));
        assert!(!r.accepts_net_event("local:only"));
        let meta = Value::Map(vec![(Value::Str("color".into()), Value::Str("red".into()))]);
        let (actions, errs) = r.dispatch("chat:say", Some(7), &[Value::Str("hi".into()), meta]);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(
            actions,
            [Action::Client {
                target: Target::All,
                name: "chat:show".into(),
                args: vec![
                    Value::Int(7),
                    Value::Str("hi".into()),
                    Value::Str("red".into()),
                    Value::List(vec![Value::Int(1), Value::Int(2), Value::Int(3)])
                ]
            }]
        );
    }

    #[test]
    fn resources_are_isolated_and_read_the_world() {
        let a = LuaResource::new("a").unwrap();
        let b = LuaResource::new("b").unwrap();
        a.exec("a.lua", "secret = 42").unwrap();
        let acts = b
            .exec("b.lua", "print(secret, GetCurrentResourceName())")
            .unwrap();
        assert_eq!(
            acts,
            [Action::Log {
                resource: "b".into(),
                text: "nil\tb".into()
            }]
        );
        b.set_world(Arc::new(World {
            players: vec![PlayerView {
                id: 1,
                name: "Lucia".into(),
                principal: "key:ab".into(),
                position: Some([1.0, 2.0, 3.0]),
                ping: Arc::new(std::sync::atomic::AtomicU32::new(42)),
                ..Default::default()
            }],
            connecting: vec![],
        }));
        let acts = b.exec("b.lua", "local x, y, z = GetPlayerPosition(1) print(#GetPlayers(), GetPlayerName(1), x, GetPlayerPosition(9)) print(GetPlayerPing(1), GetPlayerPing(9), GetNumPlayerIndices(), GetPlayerFromIndex(0), GetPlayerFromIndex(1))").unwrap();
        assert_eq!(
            acts,
            [
                Action::Log {
                    resource: "b".into(),
                    text: "1\tLucia\t1.0\tnil\tnil\tnil".into()
                },
                Action::Log {
                    resource: "b".into(),
                    text: "42\t0\t1\t1\tnil".into()
                }
            ]
        );
    }

    #[test]
    fn cancel_event_only_refuses_joins() {
        let r = LuaResource::new("gate").unwrap();
        let err = r.exec("a.lua", "CancelEvent()").unwrap_err().to_string();
        assert!(err.contains("only playerConnecting"), "{err}");
        r.exec(
            "b.lua",
            r#"AddEventHandler("playerConnecting", function(name, setKickReason, d)
                   d:update("hi " .. name)
                   setKickReason("no")
                   CancelEvent()
               end)"#,
        )
        .unwrap();
        let (acts, errs) = r.dispatch("playerConnecting", Some(4), &[Value::Str("Ann".into())]);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(
            acts,
            [
                Action::Connecting {
                    player: 4,
                    op: ConnectOp::Update("hi Ann".into())
                },
                Action::Connecting {
                    player: 4,
                    op: ConnectOp::Refuse("no".into())
                }
            ]
        );
    }

    #[test]
    fn functions_cannot_be_sent() {
        let r = LuaResource::new("x").unwrap();
        assert!(
            r.exec("x.lua", "TriggerClientEvent('a', -1, print)")
                .is_err()
        );
        assert!(r.exec("x.lua", "TriggerClientEvent('a', 0, 1)").is_err());
    }
}
