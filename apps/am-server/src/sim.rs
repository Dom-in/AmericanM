//! The simulation thread: the one owner of players and resources.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use am_protocol::value::{decode_list, encode_list};
use am_protocol::{
    ClientMsg, ClientResource, PlayerId, PlayerState, PlayerSummary, ServerDatagram, ServerMsg,
    Value, limits,
};
use am_resources::{Language, Resource, language_of};
use am_script_lua::store::{Change, SharedStore};
use am_script_lua::{Action, LuaResource, PlayerView, Target, World};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Sender;
use tracing::{info, warn};

use crate::entities::{self, Host, Scope, SharedHub, Viewer};
use crate::grid::Grid;
use crate::{Inbound, Out, ServerConfig, Shared, perms};

/// Players listed per state datagram: at most 44 bytes each, so a full one
/// fits the ~1160 bytes a QUIC datagram is sure to carry.
const STATES_PER_DATAGRAM: usize = 26;
/// States of one player kept between two ticks: a burst after a stall
/// sends only the newest few.
const FRESH_KEEP: usize = 4;
/// Entity states per datagram: ~45 bytes each.
const ENTITIES_PER_DATAGRAM: usize = 20;
/// Most other players one player hears about.
const MAX_VISIBLE: usize = 128;
/// How often a player hears of another, by distance: every tick (20 Hz)
/// within the first distance (m), every second tick within the next, else
/// every fourth (5 Hz). Clients play others back a little in the past and
/// learn how far from how late states come, so far players only move a
/// little less finely.
const RATE_NEAR: f32 = 100.0;
const RATE_MID: f32 = 200.0;

/// Every how many ticks a player `d2` (squared metres) away is sent.
fn send_every(d2: f32) -> u32 {
    if d2 <= RATE_NEAR * RATE_NEAR {
        1
    } else if d2 <= RATE_MID * RATE_MID {
        2
    } else {
        4
    }
}

/// Whether `other` is due for a viewer this tick: players on a slower rate
/// are spread over the ticks by id, so no one tick sends them all.
fn due(tick: u32, other: PlayerId, every: u32) -> bool {
    tick.wrapping_add(other).is_multiple_of(every)
}
/// Events one call may set off through TriggerEvent before the chain is cut.
const EVENT_CHAIN: usize = 256;
/// How often every player gets the shared clock again, so the game's own
/// clock (a little faster or slower than the server's) stays close.
const WORLD_RESEND: Duration = Duration::from_secs(30);
/// The parts of a tick, in order, as `perf` and the slow-tick warning name
/// them.
const PHASES: [&str; 5] = ["joins", "scripts", "world", "entities", "players"];
/// Least time between two slow-tick warnings.
const SLOW_TICK_LOG: Duration = Duration::from_secs(10);
/// Farthest a voice carries unless `voice_maxRange` says otherwise, in
/// metres.
const DEFAULT_VOICE_MAX_RANGE: f32 = 100.0;

struct Player {
    name: String,
    principal: String,
    out: Sender<Out>,
    state: Option<(PlayerState, Instant)>,
    suspicious_moves: u32,
    /// When the server last moved this player (`SetEntityCoords`), changed
    /// their routing bucket, or they stopped being dead: their next states
    /// may jump.
    teleported: Option<Instant>,
    joined: Instant,
    /// The routing bucket at their last state.
    bucket: u32,
    /// When their recent movement flags were, for `kick` mode.
    flags: VecDeque<Instant>,
    /// States accepted since the last tick, oldest first (at most
    /// [`FRESH_KEEP`]).
    fresh: Vec<PlayerState>,
    /// Health as their game last reported it.
    vitals: Option<am_protocol::Vitals>,
    /// The entities this player was told about.
    scope: Scope,
    /// The players in this player's scope at the last tick.
    seen: BTreeSet<PlayerId>,
    /// Round-trip time in ms, kept current by the connection.
    ping: Arc<std::sync::atomic::AtomicU32>,
}

/// A player whose join resources may still hold (`playerConnecting`).
struct Connecting {
    name: String,
    principal: String,
    game_build: Option<String>,
    out: Sender<Out>,
    ping: Arc<std::sync::atomic::AtomicU32>,
    reply: tokio::sync::mpsc::UnboundedSender<crate::JoinReply>,
    /// Handlers that called `deferrals.defer()` and not yet `done()`.
    holds: u32,
    refused: Option<String>,
    /// Refused if still held then.
    deadline: Instant,
}

/// Where `AmericanM.Runtime.dll` is: `AMERICANM_DOTNET_DIR`, else `dotnet/`
/// next to the server.
fn csharp_runtime_dir() -> PathBuf {
    std::env::var_os("AMERICANM_DOTNET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(am_script_cs::default_runtime_dir)
}

/// How long resources may hold a join.
const CONNECT_HOLD: Duration = Duration::from_secs(600);

struct Running {
    /// The resource's C#, if it lists assemblies; let go first.
    _cs: Option<am_script_cs::CsResource>,
    lua: LuaResource,
    /// The resource's JavaScript, if it has `.js` scripts.
    js: Option<am_script_js::JsResource>,
    view: ClientResource,
}

#[derive(Default, Serialize, Deserialize)]
struct Bans {
    #[serde(default)]
    bans: BTreeSet<String>,
}

/// Counters since the server started (the metrics'; `Stats` is `perf`'s).
#[derive(Default)]
struct Totals {
    started: Option<Instant>,
    ticks: u64,
    tick_time: Duration,
    /// The slowest tick since the last publish.
    tick_max: Duration,
    inbound: u64,
    published: Option<Instant>,
}

#[derive(Default)]
struct Stats {
    ticks: u64,
    tick_total: Duration,
    tick_max: Duration,
    /// The longest each phase took in one tick.
    phase_max: [Duration; PHASES.len()],
    inbound: u64,
    since: Option<Instant>,
    /// The server's UDP byte totals (sent, received) at `since`.
    net: (u64, u64),
}

pub struct Sim {
    cfg: ServerConfig,
    dir: PathBuf,
    shared: Arc<Shared>,
    rx: Receiver<Inbound>,
    players: BTreeMap<PlayerId, Player>,
    /// Players whose join is with the resources (`playerConnecting`).
    connecting: BTreeMap<PlayerId, Connecting>,
    next_id: PlayerId,
    available: BTreeMap<String, Resource>,
    running: BTreeMap<String, Running>,
    /// Start order, for dispatch and stop.
    order: Vec<String>,
    bans: Bans,
    world: Arc<World>,
    world_dirty: bool,
    tick: u32,
    /// Shared game time at `clock.1`, its rate and the weather.
    clock: (i64, Instant),
    minute_ms: u32,
    weather: String,
    world_sent: Instant,
    stats: Stats,
    /// How long each phase took in the last tick.
    phases: [Duration; PHASES.len()],
    /// When a slow tick was last logged, and the slow ticks since then that
    /// were not.
    slow_logged: Option<Instant>,
    slow_unlogged: u32,
    /// How long each resource's scripts ran since the server started (an
    /// export call counts for its caller).
    script_time: BTreeMap<String, Duration>,
    /// `script_time` when `resmon` last showed it, and when.
    script_shown: BTreeMap<String, Duration>,
    script_since: Instant,
    /// Since the server started, for the metrics.
    totals: Totals,
    /// Where the metrics are published, if they are on.
    metrics: Option<crate::metrics::SharedSnapshot>,
    quit: bool,
    /// ConVars and state bags, shared by every resource.
    store: SharedStore,
    /// Networked entities (vehicles, peds, objects) and routing buckets,
    /// shared with the scripts.
    hub: SharedHub,
    /// The entities scripts were last told about (entityCreated/Removed).
    entity_ids: BTreeSet<am_protocol::EntityId>,
    /// The resources as scripts see them (GetResourceState, metadata).
    resource_index: ResourceIndex,
    /// How deep `ExecuteCommand` lines run inside each other.
    command_depth: u32,
    /// The server resources' `exports`.
    exports: am_script_lua::exports::SharedExports,
    /// Who may do what: the config's permissions and what the console
    /// added since (`add_ace`, `add_principal`).
    permissions: perms::SharedPermissions,
}

/// Every known resource's metadata and which are started, shared with the
/// scripts (FiveM's resource functions).
#[derive(Clone, Default)]
struct ResourceIndex(Arc<std::sync::RwLock<IndexData>>);

#[derive(Default)]
struct IndexData {
    metadata: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    started: BTreeSet<String>,
    resources: BTreeMap<String, Resource>,
}

impl ResourceIndex {
    fn known(&self, available: &BTreeMap<String, Resource>) {
        let mut d = self.0.write().unwrap();
        d.metadata = available
            .iter()
            .map(|(name, r)| {
                let meta = r
                    .manifest
                    .metadata
                    .iter()
                    .map(|(k, v)| (k.clone(), v.values().to_vec()))
                    .collect();
                (name.clone(), meta)
            })
            .collect();
        d.resources = available.clone();
    }

    fn set_started(&self, name: &str, started: bool) {
        let mut d = self.0.write().unwrap();
        if started {
            d.started.insert(name.to_owned());
        } else {
            d.started.remove(name);
        }
    }
}

impl am_script_lua::ResourceHost for ResourceIndex {
    fn names(&self) -> Vec<String> {
        self.0.read().unwrap().metadata.keys().cloned().collect()
    }
    fn started(&self, name: &str) -> Option<bool> {
        let d = self.0.read().unwrap();
        let started = d.started.contains(name);
        (started || d.metadata.contains_key(name)).then_some(started)
    }
    fn metadata(&self, name: &str, key: &str) -> Vec<String> {
        let d = self.0.read().unwrap();
        d.metadata
            .get(name)
            .and_then(|m| m.get(key))
            .cloned()
            .unwrap_or_default()
    }
    fn read_file(&self, name: &str, path: &str) -> Option<Vec<u8>> {
        // Clone out so a slow disk read does not hold the lock.
        let r = self.0.read().unwrap().resources.get(name).cloned()?;
        r.read_file(path)
    }
    fn path(&self, name: &str) -> Option<String> {
        let d = self.0.read().unwrap();
        let dir = &d.resources.get(name)?.dir;
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.clone());
        Some(dir.to_string_lossy().into_owned())
    }
    fn write_file(&self, name: &str, path: &str, data: &[u8]) -> Result<(), String> {
        let r = self
            .0
            .read()
            .unwrap()
            .resources
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no resource named {name}"))?;
        r.write_file(path, data)
    }
}

/// The scripts' ACE checks, on the server's permissions.
struct PermissionCheck(perms::SharedPermissions);

impl am_script_lua::PermissionHost for PermissionCheck {
    fn allowed(&self, principal: &str, permission: &str) -> bool {
        perms::allowed(&self.0.read().unwrap(), Some(principal), permission)
    }
}

/// A command name (lowercase, without a leading `/`) and its arguments.
/// Arguments are split on whitespace; a part in double quotes is one
/// argument, without the quotes, as in FiveM's console.
/// The table of `playerEnteredScope` and `playerLeftScope`, as FiveM gives
/// it: `for` is the player whose scope changed, `player` who entered or
/// left it, both as strings.
fn scope_data(viewer: PlayerId, other: PlayerId) -> Value {
    Value::Map(vec![
        (Value::Str("for".into()), Value::Str(viewer.to_string())),
        (Value::Str("player".into()), Value::Str(other.to_string())),
    ])
}

/// A convar's value as the log shows it, passwords hidden: all of it when
/// the name sounds secret, else a URL's password (`mysql://user:****@host`)
/// and the `password=`/`pwd=` parts of a `key=value;` string.
fn for_log(name: &str, value: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if [
        "password", "secret", "token", "apikey", "api_key", "license",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return "****".into();
    }
    let mut out = value.to_owned();
    if let Some(scheme) = out.find("://") {
        let start = scheme + 3;
        let end = out[start..]
            .find(['/', '?'])
            .map_or(out.len(), |e| start + e);
        if let Some(at) = out[start..end].rfind('@').map(|a| start + a)
            && let Some(colon) = out[start..at].find(':').map(|c| start + c)
        {
            out.replace_range(colon + 1..at, "****");
        }
    }
    out.split(';')
        .map(|part| match part.split_once('=') {
            Some((k, _))
                if ["password", "pwd"].contains(&k.trim().to_ascii_lowercase().as_str()) =>
            {
                format!("{k}=****")
            }
            _ => part.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn split_command(line: &str) -> (String, Vec<String>) {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut started) = (false, false);
    for c in line.trim().trim_start_matches('/').chars() {
        match c {
            '"' => (quoted, started) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    let mut it = words.into_iter();
    let name = it.next().unwrap_or_default().to_ascii_lowercase();
    (name, it.collect())
}

impl Sim {
    pub fn new(
        cfg: ServerConfig,
        dir: PathBuf,
        shared: Arc<Shared>,
        rx: Receiver<Inbound>,
    ) -> anyhow::Result<Self> {
        let bans = std::fs::read_to_string(dir.join("bans.toml"))
            .ok()
            .map(|t| toml::from_str(&t))
            .transpose()?
            .unwrap_or_default();
        let store = SharedStore::default();
        {
            let mut s = store.lock().unwrap();
            for (set, replicated) in [(&cfg.convars, false), (&cfg.replicated_convars, true)] {
                for (name, value) in set {
                    s.set_convar(name, value, replicated)
                        .map_err(|e| anyhow::anyhow!("server.toml: {e}"))?;
                }
            }
            s.take_changes();
        }
        let (start, minute_ms, weather) = (
            cfg.world.start()?,
            cfg.world.minute_ms,
            cfg.world.weather.clone(),
        );
        let permissions = Arc::new(std::sync::RwLock::new(cfg.permissions.clone()));
        Ok(Self {
            cfg,
            dir,
            shared,
            rx,
            players: BTreeMap::new(),
            connecting: BTreeMap::new(),
            next_id: 1,
            available: BTreeMap::new(),
            running: BTreeMap::new(),
            order: Vec::new(),
            bans,
            world: Arc::new(World::default()),
            world_dirty: false,
            tick: 0,
            clock: (start, Instant::now()),
            minute_ms,
            weather,
            world_sent: Instant::now(),
            stats: Stats {
                since: Some(Instant::now()),
                ..Default::default()
            },
            phases: Default::default(),
            slow_logged: None,
            slow_unlogged: 0,
            script_time: BTreeMap::new(),
            script_shown: BTreeMap::new(),
            script_since: Instant::now(),
            totals: Totals {
                started: Some(Instant::now()),
                ..Totals::default()
            },
            metrics: None,
            quit: false,
            store,
            hub: SharedHub::default(),
            entity_ids: BTreeSet::new(),
            resource_index: ResourceIndex::default(),
            command_depth: 0,
            exports: Default::default(),
            permissions,
        })
    }

    pub fn run(mut self) {
        self.refresh();
        for name in self.cfg.ensure.clone() {
            if let Err(e) = self.start_resource(&name) {
                warn!("cannot start {name}: {e}");
            }
        }
        let period = Duration::from_secs_f64(1.0 / f64::from(self.cfg.tick_rate));
        let mut next = Instant::now() + period;
        while !self.quit {
            match self
                .rx
                .recv_timeout(next.saturating_duration_since(Instant::now()))
            {
                Ok(msg) => {
                    self.stats.inbound += 1;
                    self.totals.inbound += 1;
                    self.handle(msg);
                    if Instant::now() < next {
                        continue;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let t = Instant::now();
            self.step();
            let spent = t.elapsed();
            self.stats.ticks += 1;
            self.stats.tick_total += spent;
            self.stats.tick_max = self.stats.tick_max.max(spent);
            self.totals.ticks += 1;
            self.totals.tick_time += spent;
            self.totals.tick_max = self.totals.tick_max.max(spent);
            if spent > period {
                self.slow_tick(spent, period);
            }
            if self.metrics.is_some()
                && self
                    .totals
                    .published
                    .is_none_or(|t| t.elapsed() >= crate::metrics::PUBLISH_EVERY)
            {
                self.publish_metrics();
            }
            next += period;
            // Fell behind (debugger, overload): skip ticks rather than burst.
            if next < Instant::now() {
                next = Instant::now() + period;
            }
        }
        for p in self.players.values() {
            let _ = p.out.try_send(Out::Close("server shutting down".into()));
        }
        for name in self.order.clone().into_iter().rev() {
            self.stop_one(&name);
        }
        info!("server stopped");
    }

    fn handle(&mut self, msg: Inbound) {
        match msg {
            Inbound::Join {
                name,
                public_key,
                game_build,
                out,
                ping,
                reply,
            } => {
                self.connect(name, public_key, game_build, out, ping, reply);
            }
            Inbound::Msg { player, msg } => self.player_msg(player, msg),
            Inbound::State { player, state } => self.player_state(player, state),
            Inbound::Voice {
                player,
                target,
                frame,
            } => self.player_voice(player, target, frame),
            Inbound::EntityState { player, id, state } => {
                self.hub().registry.update(id, player, state);
            }
            Inbound::Left { player, reason } => self.leave(player, &reason),
            Inbound::Console(line) => self.console(&line),
            Inbound::Rcon { line, reply } => {
                let ((), lines) = crate::capture::capture(|| self.console(&line));
                let _ = reply.send(lines);
            }
            Inbound::Shutdown => self.quit = true,
        }
    }

    // ----- players -----

    /// `name`, or `name (2)`, `name (3)`, ... if it is in use.
    fn free_name(&self, name: String) -> String {
        let taken = |n: &str| {
            self.players
                .values()
                .map(|p| &p.name)
                .chain(self.connecting.values().map(|c| &c.name))
                .any(|p| p.eq_ignore_ascii_case(n))
        };
        if !taken(&name) {
            return name;
        }
        (2..)
            .map(|i| format!("{name} ({i})"))
            .find(|n| !taken(n))
            .unwrap_or(name)
    }

    /// A player asks to join: checked, then offered to the resources'
    /// `playerConnecting` handlers, which may hold (defer) or refuse it.
    fn connect(
        &mut self,
        name: String,
        public_key: [u8; 32],
        game_build: Option<String>,
        out: Sender<Out>,
        ping: Arc<std::sync::atomic::AtomicU32>,
        reply: tokio::sync::mpsc::UnboundedSender<crate::JoinReply>,
    ) {
        let principal = am_net::identity::principal(&public_key);
        if let Err(reason) = self.admit(&principal) {
            let _ = reply.send(crate::JoinReply::Done(Err(reason)));
            return;
        }
        let name = self.free_name(name);
        let id = self.next_id;
        self.next_id += 1;
        info!(id, %name, %principal, "player connecting");
        self.connecting.insert(
            id,
            Connecting {
                name: name.clone(),
                principal,
                game_build,
                out,
                ping,
                reply,
                holds: 0,
                refused: None,
                deadline: Instant::now() + CONNECT_HOLD,
            },
        );
        self.world_dirty = true;
        self.emit("playerConnecting", Some(id), vec![Value::Str(name)], false);
        self.settle(id);
    }

    /// A `playerConnecting` decision.
    fn connecting_op(&mut self, player: PlayerId, op: am_script_lua::ConnectOp) {
        use am_script_lua::ConnectOp;
        let Some(c) = self.connecting.get_mut(&player) else {
            return;
        };
        match op {
            ConnectOp::Defer => c.holds += 1,
            ConnectOp::Update(text) => {
                let _ = c.reply.send(crate::JoinReply::Wait(text));
            }
            ConnectOp::Done(None) => c.holds = c.holds.saturating_sub(1),
            ConnectOp::Done(Some(reason)) | ConnectOp::Refuse(reason) => {
                c.refused.get_or_insert(reason);
            }
        }
    }

    /// Ends a join that is no longer held: refused, gone, timed out, or
    /// let in.
    fn settle(&mut self, id: PlayerId) {
        let Some(c) = self.connecting.get(&id) else {
            return;
        };
        let refused = if c.reply.is_closed() {
            Some(String::new())
        } else if Instant::now() >= c.deadline {
            Some("the server took too long to let you in".to_owned())
        } else {
            c.refused.clone()
        };
        let held = c.holds > 0;
        if refused.is_none() && held {
            return;
        }
        let c = self.connecting.remove(&id).expect("checked above");
        self.world_dirty = true;
        if let Some(reason) = refused {
            info!(id, name = %c.name, %reason, "join refused");
            let _ = c
                .reply
                .send(crate::JoinReply::Done(Err(if reason.is_empty() {
                    "left while joining".into()
                } else {
                    reason
                })));
            return;
        }
        // Things may have changed while it was held.
        if let Err(reason) = self.admit(&c.principal) {
            let _ = c.reply.send(crate::JoinReply::Done(Err(reason)));
            return;
        }
        let reply = c.reply.clone();
        let (id, welcome) = self.join(id, c);
        let r = (id, Box::new(welcome));
        // The connection may have gone meanwhile.
        if reply.send(crate::JoinReply::Done(Ok(r))).is_err() {
            self.leave(id, "left during handshake");
        }
    }

    /// Whether a player with `principal` may join now; an older session of
    /// the same key makes way.
    fn admit(&mut self, principal: &str) -> Result<(), String> {
        if self.bans.bans.contains(principal) {
            return Err("you are banned from this server".into());
        }
        // The same key again is the same player reconnecting (a game that
        // crashed or was closed is only noticed when its connection times
        // out): the old session makes way for the new one.
        let stale: Vec<PlayerId> = self
            .players
            .iter()
            .filter(|(_, p)| p.principal == principal)
            .map(|(id, _)| *id)
            .collect();
        for old in stale {
            self.kick(old, "connected again");
            self.leave(old, "connected again");
        }
        let others = self
            .connecting
            .values()
            .filter(|c| c.principal != principal)
            .count();
        if self.players.len() + others >= usize::from(self.cfg.max_players) {
            return Err("the server is full".into());
        }
        Ok(())
    }

    /// Lets a player in; returns its id and welcome.
    fn join(&mut self, id: PlayerId, c: Connecting) -> (PlayerId, ServerMsg) {
        let Connecting {
            name,
            principal,
            game_build,
            out,
            ping,
            ..
        } = c;
        let summary = PlayerSummary {
            id,
            name: name.clone(),
        };
        self.broadcast(&ServerMsg::PlayerJoined(summary), None);
        self.players.insert(
            id,
            Player {
                name: name.clone(),
                principal: principal.clone(),
                out,
                state: None,
                suspicious_moves: 0,
                teleported: None,
                joined: Instant::now(),
                bucket: 0,
                flags: VecDeque::new(),
                fresh: Vec::new(),
                vitals: None,
                scope: Scope::default(),
                seen: BTreeSet::new(),
                ping,
            },
        );
        // Everyone, this player too (its name may have been changed).
        let players = self
            .players
            .iter()
            .map(|(id, p)| PlayerSummary {
                id: *id,
                name: p.name.clone(),
            })
            .collect();
        self.hub().joined(id);
        self.world_dirty = true;
        self.shared.info.write().unwrap().players = self.players.len() as u16;
        info!(id, %name, %principal, build = game_build.as_deref().map(|b| &b[..16.min(b.len())]).unwrap_or("none"), "player joined");
        let welcome = ServerMsg::Welcome {
            player_id: id,
            info: self.shared.info.read().unwrap().clone(),
            players,
            resources: self
                .order
                .iter()
                .map(|n| self.running[n].view.clone())
                .collect(),
            world: self.world_state(),
        };
        // After the welcome (the connection writes it first): what the
        // player's scripts can read.
        let (convars, bags) = {
            let s = self.store.lock().unwrap();
            (s.replicated(), s.snapshot())
        };
        if !convars.is_empty() {
            self.send(id, ServerMsg::Convars(convars));
        }
        for (bag, key, value) in bags {
            self.send(
                id,
                ServerMsg::StateBag {
                    bag,
                    key,
                    value: encode_list(&[value]),
                },
            );
        }
        // Everyone else's health, as far as their games said.
        let vitals: Vec<_> = self
            .players
            .iter()
            .filter(|(other, _)| **other != id)
            .filter_map(|(other, p)| p.vitals.map(|vitals| (*other, vitals)))
            .collect();
        for (other, vitals) in vitals {
            self.send(id, ServerMsg::PlayerVitals { id: other, vitals });
        }
        self.emit("playerJoining", Some(id), vec![], false);
        (id, welcome)
    }

    fn leave(&mut self, id: PlayerId, reason: &str) {
        let Some(p) = self.players.remove(&id) else {
            return;
        };
        self.world_dirty = true;
        self.shared.info.write().unwrap().players = self.players.len() as u16;
        info!(id, name = %p.name, reason, "player left");
        self.store.lock().unwrap().drop_bag(&format!("player:{id}"));
        // Entities that go with their owner are deleted now; the next step
        // tells clients and scripts, and hands the rest over.
        self.hub().left(id);
        for other in self.players.values_mut() {
            other.seen.remove(&id);
        }
        self.broadcast(
            &ServerMsg::PlayerLeft {
                id,
                reason: reason.into(),
            },
            None,
        );
        // The player is gone from the world, but handlers still get its id.
        self.emit(
            "playerDropped",
            Some(id),
            vec![Value::Str(reason.into())],
            false,
        );
    }

    fn kick(&mut self, id: PlayerId, reason: &str) -> bool {
        match self.players.get(&id) {
            Some(p) => {
                let _ = p.out.try_send(Out::Close(reason.into()));
                true
            }
            None => false,
        }
    }

    /// A datagram for a player, dropped (and counted) if their queue is
    /// full: the next tick has newer data.
    fn datagram(&self, id: PlayerId, d: ServerDatagram) {
        if let Some(p) = self.players.get(&id)
            && p.out.try_send(Out::Datagram(d)).is_err()
        {
            self.shared
                .dropped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn send(&mut self, id: PlayerId, msg: ServerMsg) {
        // A closed queue is a player whose connection just ended: their
        // leaving is on its way.
        let full = match self.players.get(&id) {
            Some(p) => matches!(
                p.out.try_send(Out::Msg(msg)),
                Err(tokio::sync::mpsc::error::TrySendError::Full(_))
            ),
            None => false,
        };
        // A client that cannot keep up is dropped rather than buffered
        // without bound.
        if full {
            warn!(id, "outbound queue full");
            self.kick(id, "connection too slow");
        }
    }

    fn broadcast(&mut self, msg: &ServerMsg, except: Option<PlayerId>) {
        let ids: Vec<PlayerId> = self
            .players
            .keys()
            .copied()
            .filter(|i| Some(*i) != except)
            .collect();
        for id in ids {
            self.send(id, msg.clone());
        }
    }

    fn notify(&mut self, id: Option<PlayerId>, text: String) {
        match id {
            Some(id) => self.send(id, ServerMsg::Notify { text }),
            None => info!("{text}"),
        }
    }

    fn player_msg(&mut self, id: PlayerId, msg: ClientMsg) {
        if !self.players.contains_key(&id) {
            return;
        }
        match msg {
            ClientMsg::Chat { text } => {
                if am_protocol::valid_text(&text, limits::CHAT_MAX).is_err() {
                    return;
                }
                let name = self.players[&id].name.clone();
                info!(target: "chat", "{name}: {text}");
                self.broadcast(
                    &ServerMsg::Chat {
                        from: Some(id),
                        text: text.clone(),
                    },
                    None,
                );
                self.emit(
                    "chatMessage",
                    Some(id),
                    vec![Value::Str(name), Value::Str(text)],
                    false,
                );
            }
            ClientMsg::Command { line } => {
                if am_protocol::valid_text(&line, limits::COMMAND_MAX).is_ok() {
                    self.command(Some(id), &line);
                }
            }
            ClientMsg::Event { name, args } => {
                let Ok(()) = am_protocol::valid_event_name(&name) else {
                    return;
                };
                match decode_list(&args) {
                    Ok(args) => self.emit(&name, Some(id), args, true),
                    Err(e) => warn!(id, event = %name, "bad event arguments: {e}"),
                }
            }
            ClientMsg::Ping { nonce } => self.send(id, ServerMsg::Pong { nonce }),
            ClientMsg::CreateEntity {
                token,
                kind,
                model,
                state,
            } => {
                let made = {
                    let mut hub = self.hub();
                    let bucket = hub.bucket(id);
                    hub.registry.create_for(id, bucket, kind, model, state)
                };
                if made.is_none() {
                    warn!(id, ?kind, "entity from a client refused");
                }
                self.send(id, ServerMsg::EntityMade { token, id: made });
            }
            ClientMsg::DeleteEntity { id: entity } => {
                self.hub().registry.delete_by(entity, id);
            }
            ClientMsg::Vitals(v) => self.player_vitals(id, v),
            ClientMsg::Hello { .. } | ClientMsg::Auth { .. } | ClientMsg::Query => {}
        }
    }

    /// A player's own state, after the movement checks (see
    /// [`movecheck`]). Without a game on the server it cannot be fully
    /// verified: an invalid state is refused; an impossible move is
    /// flagged as `[movement] check` says but accepted as the new
    /// reference, so a move the server did not see (a client script's)
    /// does not freeze the player.
    fn player_state(&mut self, id: PlayerId, s: PlayerState) {
        use crate::movecheck::{self, Bad, Mode};
        let cfg = self.cfg.movement.clone();
        let bucket = self.hub().bucket(id);
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let now = Instant::now();
        if let Some((prev, _)) = p.state {
            if s.seq <= prev.seq && prev.seq.wrapping_sub(s.seq) < u32::MAX / 2 {
                return;
            }
            let dead = |s: &PlayerState| s.pose & am_protocol::pose::DEAD != 0;
            if dead(&prev) && !dead(&s) {
                p.teleported = Some(now);
            }
        }
        if bucket != p.bucket {
            p.bucket = bucket;
            p.teleported = Some(now);
        }
        let excused = now.duration_since(p.joined) < Duration::from_secs(cfg.join_grace.into())
            || p.teleported
                .is_some_and(|t| now.duration_since(t) < movecheck::MOVE_GRACE)
            || p.vitals.is_some_and(|v| v.dead);
        let bad = if cfg.check == Mode::Off {
            (!s.plausible()).then_some(Bad::Invalid)
        } else {
            let prev = p.state.as_ref().map(|(s, at)| (s, *at));
            movecheck::check(prev, &s, now, excused, cfg.max_speed)
        };
        if bad != Some(Bad::Invalid) {
            p.state = Some((s, now));
            if p.fresh.len() >= FRESH_KEEP {
                p.fresh.remove(0);
            }
            p.fresh.push(s);
            self.world_dirty = true;
        }
        if let Some(bad) = bad
            && cfg.check != Mode::Off
        {
            self.flag_movement(id, bad, cfg.check);
        }
    }

    /// A player's health, as their game reports it: kept for scripts,
    /// passed on to everyone else, and `playerDied(player, killer)` or
    /// `playerRevived(player)` when they die or come back.
    fn player_vitals(&mut self, id: PlayerId, mut v: am_protocol::Vitals) {
        if !v.valid() {
            return;
        }
        // Only a player who is here, and not themselves, kills.
        if v.killer
            .is_some_and(|k| k == id || !self.players.contains_key(&k))
        {
            v.killer = None;
        }
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let was = p.vitals.replace(v);
        if was == Some(v) {
            return;
        }
        let was_dead = was.is_some_and(|w| w.dead);
        if was_dead && !v.dead {
            // Respawns move the player: no movement flags for it.
            p.teleported = Some(Instant::now());
        }
        self.world_dirty = true;
        self.broadcast(&ServerMsg::PlayerVitals { id, vitals: v }, Some(id));
        if v.dead && !was_dead {
            let killer = v.killer.map_or(Value::Nil, |k| Value::Int(i64::from(k)));
            self.emit(
                "playerDied",
                None,
                vec![Value::Int(i64::from(id)), killer],
                false,
            );
        } else if was_dead && !v.dead {
            self.emit(
                "playerRevived",
                None,
                vec![Value::Int(i64::from(id))],
                false,
            );
        }
    }

    /// Logs (now and then), tells scripts and kicks, as `mode` says.
    fn flag_movement(
        &mut self,
        id: PlayerId,
        bad: crate::movecheck::Bad,
        mode: crate::movecheck::Mode,
    ) {
        use crate::movecheck::{KICK_AFTER, KICK_WINDOW, Mode};
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        p.suspicious_moves += 1;
        if p.suspicious_moves.is_power_of_two() {
            warn!(
                id,
                name = %p.name,
                count = p.suspicious_moves,
                "impossible movement: {bad}"
            );
        }
        let now = Instant::now();
        p.flags.push_back(now);
        while p
            .flags
            .front()
            .is_some_and(|t| now.duration_since(*t) > KICK_WINDOW)
        {
            p.flags.pop_front();
        }
        let kick = mode == Mode::Kick && p.flags.len() >= KICK_AFTER;
        if matches!(mode, Mode::Event | Mode::Kick) {
            let (distance, seconds, speed) = match bad {
                crate::movecheck::Bad::Teleport { distance, seconds } => (distance, seconds, 0.0),
                crate::movecheck::Bad::Speed { speed } => (0.0, 0.0, speed),
                crate::movecheck::Bad::Invalid => (0.0, 0.0, 0.0),
            };
            let detail = [
                ("distance", distance),
                ("seconds", seconds),
                ("speed", speed),
            ]
            .into_iter()
            .map(|(k, v)| (Value::Str(k.into()), Value::Float(f64::from(v))))
            .collect();
            self.emit(
                "playerBadMovement",
                None,
                vec![
                    Value::Int(i64::from(id)),
                    Value::Str(bad.reason().into()),
                    Value::Map(detail),
                ],
                false,
            );
        }
        if kick && self.players.contains_key(&id) {
            self.kick(id, "impossible movement");
        }
    }

    /// Relays a voice frame to the players it is for. Proximity: everyone
    /// within the talker's range (capped by `voice_maxRange`) in the same
    /// routing bucket, by the positions the server holds. Nothing when
    /// `voice_enabled` is false or the talker has no position yet.
    fn player_voice(
        &mut self,
        id: PlayerId,
        target: am_protocol::VoiceTarget,
        frame: am_protocol::VoiceFrame,
    ) {
        if !frame.valid() {
            return;
        }
        let (enabled, max) = {
            let store = self.store.lock().unwrap();
            let enabled = !matches!(
                store.convar("voice_enabled").map(str::trim),
                Some("false" | "0" | "off")
            );
            let max = store
                .convar("voice_maxRange")
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(DEFAULT_VOICE_MAX_RANGE)
                .min(limits::VOICE_RANGE_MAX);
            (enabled, max)
        };
        if !enabled {
            return;
        }
        let Some((me, _)) = self.players.get(&id).and_then(|p| p.state) else {
            return;
        };
        let target = target.clamped(max);
        let am_protocol::VoiceTarget::Proximity { range } = target;
        let hub = self.hub.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = hub.bucket(id);
        for (other, p) in &self.players {
            if *other == id || hub.bucket(*other) != bucket {
                continue;
            }
            let Some((them, _)) = p.state else { continue };
            let d2: f32 = (0..3).map(|i| (them.pos[i] - me.pos[i]).powi(2)).sum();
            if d2 <= range * range {
                // Dropped if the queue is full: late voice is useless.
                if p.out
                    .try_send(Out::Datagram(ServerDatagram::Voice {
                        from: id,
                        target,
                        frame: frame.clone(),
                    }))
                    .is_err()
                {
                    self.shared
                        .dropped
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }

    /// One tick; how long each part took goes to `phases`.
    fn step(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        let mut lap = Instant::now();
        let mut done = |slot: &mut Duration| {
            let now = Instant::now();
            *slot = now - lap;
            lap = now;
        };
        let mut phases = [Duration::ZERO; PHASES.len()];
        // Held joins whose player left or whose time ran out.
        let held: Vec<PlayerId> = self.connecting.keys().copied().collect();
        for id in held {
            self.settle(id);
        }
        done(&mut phases[0]);
        self.run_threads();
        done(&mut phases[1]);
        if self.world_sent.elapsed() >= WORLD_RESEND {
            self.send_world();
        }
        done(&mut phases[2]);
        self.entity_events();
        self.sync_entities();
        done(&mut phases[3]);
        self.sync_players();
        done(&mut phases[4]);
        for (max, p) in self.stats.phase_max.iter_mut().zip(phases) {
            *max = (*max).max(p);
        }
        self.phases = phases;
    }

    /// A slow tick, logged with its phases at most every [`SLOW_TICK_LOG`].
    fn slow_tick(&mut self, spent: Duration, budget: Duration) {
        if self
            .slow_logged
            .is_some_and(|t| t.elapsed() < SLOW_TICK_LOG)
        {
            self.slow_unlogged += 1;
            return;
        }
        let more = match std::mem::take(&mut self.slow_unlogged) {
            0 => String::new(),
            n => format!(" ({n} more slow ticks not logged since the last)"),
        };
        warn!(
            "tick took {:.1} ms of {:.1}: {}{more}",
            spent.as_secs_f64() * 1e3,
            budget.as_secs_f64() * 1e3,
            phase_list(&self.phases)
        );
        self.slow_logged = Some(Instant::now());
    }

    /// Other players' states to each player, and scope changes.
    fn sync_players(&mut self) {
        if self.players.len() < 2 {
            for p in self.players.values_mut() {
                p.fresh.clear();
            }
            return;
        }
        // One grid a routing bucket: players only see their own bucket.
        let buckets: BTreeMap<PlayerId, u32> = {
            let hub = self.hub();
            self.players
                .keys()
                .map(|id| (*id, hub.bucket(*id)))
                .collect()
        };
        let mut grids: BTreeMap<u32, Grid> = BTreeMap::new();
        for (id, p) in &self.players {
            if let Some((s, _)) = p.state {
                grids
                    .entry(buckets[id])
                    .or_insert_with(|| Grid::new(self.cfg.stream_radius.max(50.0) / 2.0))
                    .insert(*id, s.pos);
            }
        }
        let mut sends = Vec::new();
        let mut scope_changes = Vec::new();
        for (id, p) in &self.players {
            let near = match (p.state, grids.get(&buckets[id])) {
                (Some((me, _)), Some(grid)) => {
                    grid.near(*id, me.pos, self.cfg.stream_radius, MAX_VISIBLE)
                }
                _ => Vec::new(),
            };
            let now: BTreeSet<PlayerId> = near.iter().copied().collect();
            if now != p.seen {
                scope_changes.push((*id, now));
            }
            // Near players: every state that came since the last tick,
            // oldest first, so none is lost when two come within one tick;
            // else the newest again (clients take a player as gone without
            // states). Farther ones: the newest when due, and at once when
            // they come into scope.
            let mut entries = Vec::with_capacity(near.len());
            for o in &near {
                let other = &self.players[o];
                let every = match (p.state, other.state) {
                    (Some((me, _)), Some((them, _))) => {
                        send_every((0..3).map(|i| (me.pos[i] - them.pos[i]).powi(2)).sum())
                    }
                    _ => 1,
                };
                if every > 1 {
                    if !p.seen.contains(o) || due(self.tick, *o, every) {
                        entries.extend(other.state.map(|(s, _)| (*o, s)));
                    }
                } else if other.fresh.is_empty() {
                    entries.extend(other.state.map(|(s, _)| (*o, s)));
                } else {
                    entries.extend(other.fresh.iter().map(|s| (*o, *s)));
                }
            }
            for chunk in entries.chunks(STATES_PER_DATAGRAM) {
                let players = chunk.to_vec();
                sends.push((
                    *id,
                    ServerDatagram::States {
                        tick: self.tick,
                        players,
                    },
                ));
            }
        }
        for p in self.players.values_mut() {
            p.fresh.clear();
        }
        for (id, d) in sends {
            // Dropped if the queue is full: the next tick has newer data.
            self.datagram(id, d);
        }
        for (id, now) in scope_changes {
            let Some(p) = self.players.get_mut(&id) else {
                continue;
            };
            let old = std::mem::replace(&mut p.seen, now);
            let new = &self.players[&id].seen;
            let entered: Vec<_> = new.difference(&old).copied().collect();
            let left: Vec<_> = old.difference(new).copied().collect();
            for (name, others) in [("playerEnteredScope", entered), ("playerLeftScope", left)] {
                for other in others {
                    self.emit(name, None, vec![scope_data(id, other)], false);
                }
            }
        }
    }

    // ----- entities -----

    fn hub(&self) -> std::sync::MutexGuard<'_, entities::Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `entityCreated(id)` and `entityRemoved(id)` for what scripts made or
    /// deleted (or the registry orphaned) since the last tick.
    fn entity_events(&mut self) {
        let now: BTreeSet<_> = self.hub().registry.iter().map(|(id, _)| id).collect();
        if now == self.entity_ids {
            return;
        }
        let old = std::mem::replace(&mut self.entity_ids, now);
        let created: Vec<_> = self.entity_ids.difference(&old).copied().collect();
        let removed: Vec<_> = old.difference(&self.entity_ids).copied().collect();
        for id in created {
            self.emit(
                "entityCreated",
                None,
                vec![Value::Int(i64::from(id))],
                false,
            );
        }
        for id in removed {
            // Its state bag goes with it, for everyone: the id is reused.
            self.store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_bag(&format!("entity:{id}"));
            self.emit(
                "entityRemoved",
                None,
                vec![Value::Int(i64::from(id))],
                false,
            );
        }
    }

    /// Owners, scope and entity states, once a tick: ownership goes to a
    /// fitting player (see [`entities::Registry::rebalance`]); every player
    /// is told what entered and left its scope (a deleted entity leaves it)
    /// and who owns what it sees; and gets the states of the entities in
    /// scope that others own (those standing still at a heartbeat, see
    /// [`entities::Scope::due`]).
    fn sync_entities(&mut self) {
        let hub = self.hub.clone();
        let mut hub = hub.lock().unwrap_or_else(|e| e.into_inner());
        if hub.registry.is_empty() && self.players.values().all(|p| p.scope.is_empty()) {
            return;
        }
        let viewers: Vec<Viewer> = self
            .players
            .iter()
            .filter_map(|(id, p)| {
                p.state.map(|(s, _)| Viewer {
                    id: *id,
                    pos: s.pos,
                    bucket: hub.bucket(*id),
                })
            })
            .collect();
        let mut msgs: Vec<(PlayerId, ServerMsg)> = Vec::new();
        let mut owner_events = Vec::new();
        for (owner, id, pos) in std::mem::take(&mut hub.moves) {
            msgs.push((owner, ServerMsg::MoveEntity { id, pos }));
        }
        for c in hub.registry.rebalance(&viewers, entities::FOCUS_RADIUS) {
            if let entities::Change::Owner { id, owner, old } = c {
                for (pid, p) in &self.players {
                    if p.scope.knows(id) {
                        msgs.push((*pid, ServerMsg::EntityOwner { id, owner }));
                    }
                }
                owner_events.push((id, owner, old));
            }
        }
        let mut datagrams = Vec::new();
        let sent_at = Instant::now();
        for (pid, p) in &mut self.players {
            // A player not placed yet sees nothing.
            let now = viewers
                .iter()
                .find(|v| v.id == *pid)
                .map(|v| hub.registry.in_scope(v, entities::FOCUS_RADIUS))
                .unwrap_or_default();
            let (entered, left) = p.scope.diff(now);
            for id in left {
                msgs.push((*pid, ServerMsg::EntityRemoved { id }));
            }
            for id in entered {
                if let Some(info) = hub.registry.info(id) {
                    msgs.push((*pid, ServerMsg::EntityCreated(info)));
                }
            }
            let known: Vec<_> = p.scope.known().collect();
            let mut states: Vec<_> = known
                .into_iter()
                .filter_map(|id| {
                    let e = hub.registry.get(id)?;
                    // Only cars are simulated by their owner; peds and objects
                    // stand where the server has them, for the owner too.
                    // What stands still goes at a heartbeat.
                    ((e.owner != Some(*pid) || e.kind != am_protocol::EntityKind::Vehicle)
                        && p.scope.due(id, e.state, e.owner, sent_at))
                    .then_some((id, e.state))
                })
                .collect();
            states.sort_unstable_by_key(|(id, _)| *id);
            for chunk in states.chunks(ENTITIES_PER_DATAGRAM) {
                datagrams.push((
                    *pid,
                    ServerDatagram::Entities {
                        tick: self.tick,
                        entities: chunk.to_vec(),
                    },
                ));
            }
        }
        drop(hub);
        for (id, m) in msgs {
            self.send(id, m);
        }
        for (id, d) in datagrams {
            self.datagram(id, d);
        }
        let player = |p: Option<PlayerId>| p.map_or(Value::Nil, |p| Value::Int(i64::from(p)));
        for (id, owner, old) in owner_events {
            self.emit(
                "entityOwnerChanged",
                None,
                vec![Value::Int(i64::from(id)), player(owner), player(old)],
                false,
            );
        }
    }

    // ----- world -----

    fn world_state(&self) -> am_protocol::WorldState {
        am_protocol::WorldState {
            time: self.world_now(),
            minute_ms: self.minute_ms,
            weather: self.weather.clone(),
        }
    }

    fn world_now(&self) -> i64 {
        am_protocol::WorldState {
            time: self.clock.0,
            minute_ms: self.minute_ms,
            weather: String::new(),
        }
        .time_after(self.clock.1.elapsed())
    }

    fn send_world(&mut self) {
        self.world_sent = Instant::now();
        let w = self.world_state();
        self.broadcast(&ServerMsg::World(w), None);
    }

    /// Sets the clock (`time`), its rate or the weather, and tells everyone.
    fn set_world(&mut self, time: Option<i64>, minute_ms: Option<u32>, weather: Option<String>) {
        let now = time.unwrap_or_else(|| self.world_now());
        self.clock = (now, Instant::now());
        if let Some(m) = minute_ms {
            self.minute_ms = m;
        }
        if let Some(w) = weather {
            self.weather = w;
        }
        self.send_world();
    }

    // ----- scripting -----

    fn world(&mut self) -> Arc<World> {
        if self.world_dirty {
            self.world = Arc::new(World {
                players: self
                    .players
                    .iter()
                    .map(|(id, p)| PlayerView {
                        id: *id,
                        name: p.name.clone(),
                        principal: p.principal.clone(),
                        position: p.state.map(|(s, _)| s.pos),
                        heading: p.state.map(|(s, _)| s.heading),
                        velocity: p.state.map(|(s, _)| s.vel),
                        vitals: p.vitals,
                        ping: p.ping.clone(),
                    })
                    .collect(),
                connecting: self
                    .connecting
                    .iter()
                    .map(|(id, c)| PlayerView {
                        id: *id,
                        name: c.name.clone(),
                        principal: c.principal.clone(),
                        position: None,
                        ping: c.ping.clone(),
                        ..Default::default()
                    })
                    .collect(),
            });
            self.world_dirty = false;
        }
        self.world.clone()
    }

    /// Delivers an event to every running resource. `from_net`: a client
    /// sent it, so only resources that declared it with RegisterNetEvent
    /// receive it.
    fn emit(&mut self, name: &str, source: Option<PlayerId>, args: Vec<Value>, from_net: bool) {
        let mut queue = VecDeque::from([(name.to_owned(), source, args, from_net)]);
        let mut n = 0;
        while let Some((name, source, args, from_net)) = queue.pop_front() {
            n += 1;
            if n > EVENT_CHAIN {
                warn!(event = %name, "event chain too long; cut");
                break;
            }
            let world = self.world();
            let mut actions = Vec::new();
            let mut accepted = false;
            for r in &self.order {
                let res = &self.running[r];
                if from_net && !res.lua.accepts_net_event(&name) {
                    continue;
                }
                accepted |= res.lua.has_handlers(&name);
                res.lua.set_world(world.clone());
                let t = Instant::now();
                let (acts, errs) = res.lua.dispatch(&name, source, &args);
                *self.script_time.entry(r.clone()).or_default() += t.elapsed();
                for e in errs {
                    warn!(resource = %r, event = %name, "script error: {e}");
                }
                actions.extend(acts);
            }
            // What handlers' calls to other resources' exports queued there.
            for r in &self.order {
                actions.extend(self.running[r].lua.take_pending());
            }
            if from_net && !accepted {
                tracing::debug!(event = %name, ?source, "client event nobody registered; dropped");
            }
            for local in self.apply(actions) {
                queue.push_back(local);
            }
        }
    }

    /// Saves changed KVP, resumes every resource's threads and timers
    /// that are due, then carries out what they asked for.
    fn run_threads(&mut self) {
        let now = Instant::now();
        let world = self.world();
        let mut actions = Vec::new();
        for r in &self.order {
            let res = &self.running[r];
            // What the last tick's calls saved (writes only when changed).
            if let Err(e) = res.lua.flush_kvp() {
                warn!(resource = %r, "KVP not saved: {e}");
            }
            // What other resources' calls to its exports queued.
            actions.extend(res.lua.take_pending());
            if res.lua.threads() == 0 {
                continue;
            }
            res.lua.set_world(world.clone());
            let t = Instant::now();
            let (acts, errs) = res.lua.tick(now);
            *self.script_time.entry(r.clone()).or_default() += t.elapsed();
            for e in errs {
                warn!(resource = %r, "script thread stopped: {e}");
            }
            actions.extend(acts);
        }
        for (name, source, args, from_net) in self.apply(actions) {
            self.emit(&name, source, args, from_net);
        }
    }

    /// Carries out what scripts asked for, then sends out and hands to
    /// change handlers what they changed in the store; returns local
    /// events to deliver.
    fn apply(&mut self, actions: Vec<Action>) -> Vec<(String, Option<PlayerId>, Vec<Value>, bool)> {
        let mut locals = self.apply_actions(actions);
        locals.extend(self.flush_store());
        locals
    }

    /// Sends ConVar and state bag changes to the players and runs the
    /// resources' state bag change handlers (whose own changes go round
    /// again, at most `EVENT_CHAIN` times).
    fn flush_store(&mut self) -> Vec<(String, Option<PlayerId>, Vec<Value>, bool)> {
        let mut locals = Vec::new();
        for _ in 0..EVENT_CHAIN {
            let changes = self.store.lock().unwrap().take_changes();
            if changes.is_empty() {
                return locals;
            }
            let mut actions = Vec::new();
            for c in changes {
                match c {
                    Change::Convars => {
                        let list = self.store.lock().unwrap().replicated();
                        self.broadcast(&ServerMsg::Convars(list), None);
                    }
                    Change::Bag { bag, key, value } => {
                        self.broadcast(
                            &ServerMsg::StateBag {
                                bag: bag.clone(),
                                key: key.clone(),
                                value: encode_list(std::slice::from_ref(&value)),
                            },
                            None,
                        );
                        for r in &self.order {
                            let (acts, err) = self.running[r].lua.state_changed(&bag, &key, &value);
                            if let Some(e) = err {
                                warn!(resource = %r, %bag, %key, "state bag handler: {e}");
                            }
                            actions.extend(acts);
                        }
                    }
                }
            }
            locals.extend(self.apply_actions(actions));
        }
        warn!("state bag changes kept causing changes; cut");
        self.store.lock().unwrap().take_changes();
        locals
    }

    fn apply_actions(
        &mut self,
        actions: Vec<Action>,
    ) -> Vec<(String, Option<PlayerId>, Vec<Value>, bool)> {
        let mut locals = Vec::new();
        let mut joins = Vec::new();
        for a in actions {
            match a {
                Action::Log { resource, text } => info!(target: "script", "[{resource}] {text}"),
                Action::Local { name, args } => locals.push((name, None, args, false)),
                Action::Client { target, name, args } => {
                    let msg = ServerMsg::Event {
                        name,
                        args: encode_list(&args),
                    };
                    match target {
                        Target::All => self.broadcast(&msg, None),
                        Target::Player(id) => self.send(id, msg),
                    }
                }
                Action::Chat { target, text } => {
                    let msg = ServerMsg::Chat { from: None, text };
                    match target {
                        Target::All => self.broadcast(&msg, None),
                        Target::Player(id) => self.send(id, msg),
                    }
                }
                Action::Drop { player, reason } => {
                    self.kick(player, &reason);
                }
                Action::Teleport { player, pos } => {
                    if let Some(p) = self.players.get_mut(&player) {
                        p.teleported = Some(Instant::now());
                        self.send(player, ServerMsg::Teleport { pos });
                    }
                }
                Action::Command(line) => {
                    // A command that runs `ExecuteCommand` of itself would
                    // never end.
                    if self.command_depth >= 8 {
                        warn!("ExecuteCommand nested too deep; dropped {line:?}");
                    } else {
                        self.command_depth += 1;
                        self.console(&line);
                        self.command_depth -= 1;
                    }
                }
                Action::Connecting { player, op } => {
                    self.connecting_op(player, op);
                    joins.push(player);
                }
                Action::GameType(text) => {
                    info!(game_type = %text, "game type set");
                    self.shared.info.write().unwrap().game_type = text;
                }
                Action::MapName(text) => {
                    info!(map_name = %text, "map name set");
                    self.shared.info.write().unwrap().map_name = text;
                }
            }
        }
        // After the whole batch: `update` then `defer` from one call holds.
        for id in joins {
            self.settle(id);
        }
        locals
    }

    fn command(&mut self, source: Option<PlayerId>, line: &str) {
        let (name, args) = split_command(line);
        if name.is_empty() {
            return;
        }
        let owner = self
            .order
            .iter()
            .find(|r| {
                self.running[*r]
                    .lua
                    .commands()
                    .iter()
                    .any(|c| c.name == name)
            })
            .cloned();
        let Some(owner) = owner else {
            self.notify(source, format!("unknown command: {name}"));
            return;
        };
        let restricted = self.running[&owner]
            .lua
            .commands()
            .iter()
            .any(|c| c.name == name && c.restricted);
        let principal = source
            .and_then(|id| self.players.get(&id))
            .map(|p| p.principal.clone());
        if restricted
            && !perms::allowed(
                &self.permissions.read().unwrap(),
                principal.as_deref(),
                &format!("command.{name}"),
            )
        {
            self.notify(source, format!("you may not use {name}"));
            return;
        }
        let world = self.world();
        let res = &self.running[&owner];
        res.lua.set_world(world);
        let t = Instant::now();
        let ran = res.lua.run_command(&name, source, &args, line.trim());
        *self.script_time.entry(owner.clone()).or_default() += t.elapsed();
        if let Some((mut actions, err)) = ran {
            if let Some(e) = err {
                warn!(resource = %owner, command = %name, "script error: {e}");
            }
            for r in &self.order {
                actions.extend(self.running[r].lua.take_pending());
            }
            for (n, s, a, f) in self.apply(actions) {
                self.emit(&n, s, a, f);
            }
        }
    }

    // ----- resources -----

    fn refresh(&mut self) {
        let root = self.dir.join(&self.cfg.resources_dir);
        let (found, errors) = am_resources::scan(&root);
        for e in errors {
            warn!("{e}");
        }
        info!(count = found.len(), dir = %root.display(), "resources found");
        self.available = found;
        self.resource_index.known(&self.available);
    }

    fn start_resource(&mut self, name: &str) -> Result<(), String> {
        let order = am_resources::start_order(&self.available, &[name.to_owned()])
            .map_err(|e| e.to_string())?;
        for n in order {
            if !self.running.contains_key(&n) {
                self.start_one(&n)?;
            }
        }
        Ok(())
    }

    fn start_one(&mut self, name: &str) -> Result<(), String> {
        if !self.resource_starting(name) {
            return Err("a resource cancelled its start (onResourceStarting)".into());
        }
        // Started for the scripts from the moment they run.
        self.resource_index.set_started(name, true);
        let r = self.start_scripts(name);
        if r.is_err() {
            self.resource_index.set_started(name, false);
        }
        r
    }

    fn start_scripts(&mut self, name: &str) -> Result<(), String> {
        let res = self
            .available
            .get(name)
            .ok_or_else(|| format!("no resource named {name}"))?
            .clone();
        let lua = LuaResource::with_store(name, self.store.clone()).map_err(|e| e.to_string())?;
        lua.install_entities(Arc::new(Host {
            hub: self.hub.clone(),
            resource: name.to_owned(),
        }))
        .map_err(|e| e.to_string())?;
        lua.install_resources(Arc::new(self.resource_index.clone()))
            .map_err(|e| e.to_string())?;
        lua.install_exports(self.exports.clone())
            .map_err(|e| e.to_string())?;
        lua.install_permissions(Arc::new(PermissionCheck(self.permissions.clone())))
            .map_err(|e| e.to_string())?;
        lua.open_kvp(
            self.dir
                .join("data")
                .join("kvp")
                .join(format!("{name}.json")),
        )
        .map_err(|e| e.to_string())?;
        lua.set_world(self.world());
        let mut actions = Vec::new();
        let mut js: Option<am_script_js::JsResource> = None;
        let mut cs: Option<am_script_cs::CsResource> = None;
        for script in res.server_scripts() {
            let language = language_of(script);
            match language {
                Some(Language::Lua | Language::JavaScript) => {}
                Some(Language::CSharp) => {
                    if !script.to_ascii_lowercase().ends_with(".dll") {
                        return Err(format!(
                            "{script}: C# runs compiled: list the built .dll (see docs/csharp.md)"
                        ));
                    }
                    if cs.is_none() {
                        am_script_cs::start(&csharp_runtime_dir())
                            .map_err(|e| format!("{script}: C# is not available: {e}"))?;
                        cs = Some(
                            am_script_cs::CsResource::new(lua.lua())
                                .map_err(|e| format!("{script}: {e}"))?,
                        );
                    }
                    if let Some(c) = &cs {
                        c.load(&res.dir.join(script))
                            .map_err(|e| format!("{script}: {e}"))?;
                    }
                    actions.extend(lua.take_pending());
                    continue;
                }
                None => return Err(format!("{script}: unknown language")),
            }
            let src = std::fs::read_to_string(res.dir.join(script))
                .map_err(|e| format!("{script}: {e}"))?;
            if language == Some(Language::JavaScript) {
                if js.is_none() {
                    js = Some(
                        am_script_js::JsResource::new(lua.lua())
                            .map_err(|e| format!("{script}: {e}"))?,
                    );
                }
                if let Some(j) = &js {
                    j.exec(script, &src).map_err(|e| e.to_string())?;
                }
                actions.extend(lua.take_pending());
            } else {
                actions.extend(
                    lua.exec(script, &src)
                        .map_err(|e| format!("{script}: {e}"))?,
                );
            }
        }
        let view = res.client_view().map_err(|e| e.to_string())?;
        self.running.insert(
            name.to_owned(),
            Running {
                _cs: cs,
                lua,
                js,
                view: view.clone(),
            },
        );
        self.order.push(name.to_owned());
        self.rebuild_files();
        info!(resource = name, version = %res.manifest.version, "started");
        self.broadcast(&ServerMsg::ResourceStarted(view), None);
        for (n, s, a, f) in self.apply(actions) {
            self.emit(&n, s, a, f);
        }
        for event in ["onResourceStart", "onServerResourceStart"] {
            self.emit(event, None, vec![Value::Str(name.into())], false);
        }
        Ok(())
    }

    /// `onResourceStarting(name)` to the running resources; false when one
    /// of them called `CancelEvent`.
    fn resource_starting(&mut self, name: &str) -> bool {
        let args = [Value::Str(name.into())];
        let world = self.world();
        let mut actions = Vec::new();
        let mut cancelled = false;
        for r in &self.order {
            let res = &self.running[r];
            if !res.lua.has_handlers("onResourceStarting") {
                continue;
            }
            res.lua.set_world(world.clone());
            let (acts, errs, c) = res.lua.dispatch_cancellable("onResourceStarting", &args);
            for e in errs {
                warn!(resource = %r, event = "onResourceStarting", "script error: {e}");
            }
            if c {
                info!(resource = %r, "cancelled the start of {name}");
            }
            cancelled |= c;
            actions.extend(acts);
        }
        for r in &self.order {
            actions.extend(self.running[r].lua.take_pending());
        }
        for (n, s, a, f) in self.apply(actions) {
            self.emit(&n, s, a, f);
        }
        !cancelled
    }

    /// Stops `name` and, first, everything running that depends on it.
    /// Returns what was stopped, in stop order.
    fn stop_resource(&mut self, name: &str) -> Vec<String> {
        if !self.running.contains_key(name) {
            return vec![];
        }
        let mut stopped = Vec::new();
        let dependents: Vec<String> = self
            .order
            .iter()
            .filter(|r| {
                self.available
                    .get(*r)
                    .is_some_and(|res| res.manifest.dependencies.iter().any(|d| d == name))
            })
            .cloned()
            .collect();
        for d in dependents {
            stopped.extend(self.stop_resource(&d));
        }
        self.stop_one(name);
        stopped.push(name.to_owned());
        stopped
    }

    fn stop_one(&mut self, name: &str) {
        for event in ["onResourceStop", "onServerResourceStop"] {
            self.emit(event, None, vec![Value::Str(name.into())], false);
        }
        // As in FiveM: what its scripts made goes with it (players see it
        // leave their scope at the next step).
        let gone = self
            .hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .registry
            .remove_resource(name);
        if !gone.is_empty() {
            info!(
                resource = name,
                count = gone.len(),
                "entities it made deleted"
            );
        }
        self.exports.remove(name);
        if let Some(r) = self.running.remove(name)
            && let Err(e) = r.lua.flush_kvp()
        {
            warn!(resource = name, "KVP not saved: {e}");
        }
        self.order.retain(|n| n != name);
        self.resource_index.set_started(name, false);
        self.rebuild_files();
        self.broadcast(&ServerMsg::ResourceStopped { name: name.into() }, None);
        info!(resource = name, "stopped");
    }

    fn rebuild_files(&self) {
        let mut files = std::collections::HashMap::new();
        for name in &self.order {
            let dir = &self.available[name].dir;
            for f in &self.running[name].view.files {
                files.insert(f.blake3, dir.join(&f.path));
            }
        }
        *self.shared.files.write().unwrap() = files;
    }

    // ----- console -----

    /// Publishes the metrics to `snapshot` from now on (`[metrics]`).
    pub fn publish_metrics_to(&mut self, snapshot: crate::metrics::SharedSnapshot) {
        self.metrics = Some(snapshot);
    }

    /// What the metrics say now.
    fn metrics_snapshot(&self) -> crate::metrics::Snapshot {
        let net = self.net_totals();
        let (cpu, memory) = crate::metrics::process();
        let t = &self.totals;
        crate::metrics::Snapshot {
            version: am_shared::VERSION.into(),
            uptime_seconds: t.started.map_or(0.0, |s| s.elapsed().as_secs_f64()),
            ticks_total: t.ticks,
            tick_seconds_total: t.tick_time.as_secs_f64(),
            tick_max_seconds: t.tick_max.as_secs_f64(),
            tick_rate: self.cfg.tick_rate,
            inbound_messages_total: t.inbound,
            network_sent_bytes_total: net.0,
            network_received_bytes_total: net.1,
            datagrams_dropped_total: self
                .shared
                .dropped
                .load(std::sync::atomic::Ordering::Relaxed),
            players: self.players.len() as u64,
            max_players: u64::from(self.cfg.max_players),
            resources: self
                .order
                .iter()
                .map(|r| {
                    let res = &self.running[r];
                    crate::metrics::ResourceStat {
                        name: r.clone(),
                        memory_bytes: (res.lua.memory_used()
                            + res
                                .js
                                .as_ref()
                                .map_or(0, am_script_js::JsResource::memory_used))
                            as u64,
                        script_seconds_total: self
                            .script_time
                            .get(r)
                            .map_or(0.0, Duration::as_secs_f64),
                    }
                })
                .collect(),
            cpu_seconds_total: cpu,
            memory_bytes: memory,
        }
    }

    fn publish_metrics(&mut self) {
        let Some(shared) = &self.metrics else {
            return;
        };
        let s = self.metrics_snapshot();
        if let Ok(mut g) = shared.lock() {
            *g = s;
        }
        self.totals.tick_max = Duration::ZERO;
        self.totals.published = Some(Instant::now());
    }

    /// The server's UDP byte totals so far: (sent, received).
    fn net_totals(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.shared.sent.load(Relaxed),
            self.shared.received.load(Relaxed),
        )
    }

    fn console(&mut self, line: &str) {
        let (cmd, args) = split_command(line);
        let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
        let rest = |i: usize| args.get(i..).map(|a| a.join(" ")).unwrap_or_default();
        match cmd.as_str() {
            "" => {}
            "help" => info!(
                "commands: status, players, time [HH[:MM]], timescale <ms>, weather <name>, say <text>, kick <id> [reason], ban <id> [reason], unban <key:...>, \
                 set|setr <convar> <value>, convars, state, resources, start|stop|restart|ensure <resource>, refresh, add_ace|remove_ace <who> <permission> allow, add_principal|remove_principal <who> group.<name>, perf, resmon, quit; anything else runs a resource command"
            ),
            "set" | "setr" => {
                let r = self
                    .store
                    .lock()
                    .unwrap()
                    .set_convar(arg(0), &rest(1), cmd == "setr");
                match r {
                    Ok(()) => {
                        info!("{} = {:?}", arg(0), for_log(arg(0), &rest(1)));
                        for (name, source, args, from_net) in self.flush_store() {
                            self.emit(&name, source, args, from_net);
                        }
                    }
                    Err(e) => warn!("{e} (usage: set|setr <name> <value>)"),
                }
            }
            "convars" => {
                for (name, value, replicated) in self.store.lock().unwrap().convars() {
                    let value = for_log(name, value);
                    info!(
                        "{}{name} = {value:?}",
                        if replicated { "setr " } else { "set " }
                    );
                }
            }
            "state" => {
                for (bag, key, value) in self.store.lock().unwrap().snapshot() {
                    info!("{bag}.{key} = {value:?}");
                }
            }
            "status" => {
                let i = self.shared.info.read().unwrap().clone();
                let mut game = [i.game_type.as_str(), i.map_name.as_str()]
                    .iter()
                    .filter(|t| !t.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" on ");
                if !game.is_empty() {
                    game = format!(" | {game}");
                }
                info!(
                    "{} | {}/{} players{game} | {} resources running | tick {}",
                    i.name,
                    i.players,
                    i.max_players,
                    self.order.len(),
                    self.tick
                );
            }
            "players" => {
                for (id, p) in &self.players {
                    let pos = p
                        .state
                        .map(|(s, _)| format!("{:.0} {:.0} {:.0}", s.pos[0], s.pos[1], s.pos[2]))
                        .unwrap_or("-".into());
                    info!(
                        "{id:>4}  {:<24} {}  pos {pos}  flags {}",
                        p.name, p.principal, p.suspicious_moves
                    );
                }
            }
            "time" => {
                let now = am_protocol::DateTime::from_seconds(self.world_now());
                if arg(0).is_empty() {
                    info!(
                        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}, {} ms per game minute, {}",
                        now.year,
                        now.month,
                        now.day,
                        now.hour,
                        now.minute,
                        now.second,
                        self.minute_ms,
                        self.weather
                    );
                    return;
                }
                let mut hm = arg(0).split(':').map(|v| v.parse::<u32>().ok());
                let at = match (hm.next().flatten(), hm.next().unwrap_or(Some(0))) {
                    (Some(hour), Some(minute)) => am_protocol::DateTime {
                        hour,
                        minute,
                        second: 0,
                        ..now
                    }
                    .to_seconds(),
                    _ => None,
                };
                match at {
                    Some(t) => {
                        self.set_world(Some(t), None, None);
                        info!("time set to {}", arg(0));
                    }
                    None => info!("usage: time [HH[:MM]]"),
                }
            }
            "timescale" => match arg(0).parse::<u32>() {
                Ok(ms) if ms == 0 || (100..=600_000).contains(&ms) => {
                    self.set_world(None, Some(ms), None);
                    info!("{ms} ms per game minute");
                }
                _ => info!("usage: timescale <ms per game minute, 100-600000, or 0 to stop>"),
            },
            "weather" => {
                let name = arg(0).to_ascii_uppercase();
                let w = am_protocol::WorldState {
                    time: 0,
                    minute_ms: 0,
                    weather: name.clone(),
                };
                if w.valid() {
                    self.set_world(None, None, Some(name.clone()));
                    info!("weather set to {name}");
                } else {
                    info!("usage: weather <SUNNY|CLEAR|CLOUDS|OVERCAST|DRIZZLE|RAIN|THUNDER|...>");
                }
            }
            "say" => {
                let text = rest(0);
                if am_protocol::valid_text(&text, limits::CHAT_MAX).is_ok() {
                    self.broadcast(&ServerMsg::Chat { from: None, text }, None);
                }
            }
            "kick" | "ban" => {
                let Ok(id) = arg(0).parse::<PlayerId>() else {
                    info!("usage: {cmd} <player id> [reason]");
                    return;
                };
                let reason = Some(rest(1))
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| format!("{cmd}ned by an admin"));
                if cmd == "ban" {
                    let Some(p) = self.players.get(&id) else {
                        info!("no player {id}");
                        return;
                    };
                    self.bans.bans.insert(p.principal.clone());
                    self.save_bans();
                }
                if !self.kick(id, &reason) {
                    info!("no player {id}");
                }
            }
            "unban" => {
                if self.bans.bans.remove(arg(0)) {
                    self.save_bans();
                    info!("unbanned {}", arg(0));
                } else {
                    info!("{} is not banned", arg(0));
                }
            }
            "resources" => {
                for (n, r) in &self.available {
                    let state = if self.running.contains_key(n) {
                        "started"
                    } else {
                        "stopped"
                    };
                    info!("{n:<24} {:<10} {state}", r.manifest.version);
                }
            }
            "start" | "ensure" => match self.start_resource(arg(0)) {
                Ok(()) => {}
                Err(e) => warn!("{}: {e}", arg(0)),
            },
            "stop" => {
                if self.stop_resource(arg(0)).is_empty() {
                    info!("{} is not running", arg(0));
                }
            }
            "restart" => {
                let stopped = self.stop_resource(arg(0));
                if stopped.is_empty() {
                    info!("{} is not running", arg(0));
                }
                // Re-read the manifest and files from disk.
                self.refresh();
                for n in stopped.iter().rev() {
                    if let Err(e) = self.start_resource(n) {
                        warn!("{n}: {e}");
                    }
                }
            }
            "refresh" => self.refresh(),
            "add_ace" | "remove_ace" | "add_principal" | "remove_principal" => {
                let r = perms::console(&mut self.permissions.write().unwrap(), &cmd, &args);
                match r {
                    Some(Ok(text)) => info!("{text}"),
                    Some(Err(e)) => warn!("{cmd}: {e}"),
                    None => {}
                }
            }
            "resmon" => {
                let secs = self.script_since.elapsed().as_secs_f64().max(1e-3);
                let mut rows: Vec<_> = self
                    .order
                    .iter()
                    .map(|r| {
                        let total = self.script_time.get(r).copied().unwrap_or_default();
                        let shown = self.script_shown.get(r).copied().unwrap_or_default();
                        let ms = total.saturating_sub(shown).as_secs_f64() * 1e3;
                        let res = &self.running[r];
                        let mem = res.lua.memory_used()
                            + res
                                .js
                                .as_ref()
                                .map_or(0, am_script_js::JsResource::memory_used);
                        (ms / secs, mem, r)
                    })
                    .collect();
                rows.sort_by(|a, b| b.0.total_cmp(&a.0));
                info!("resource                  ms/s   memory, Lua and JS (last {secs:.0} s)");
                for (ms, mem, r) in rows {
                    info!(
                        "{r:<24} {ms:>6.2} {:>7.1} MiB",
                        mem as f64 / (1 << 20) as f64
                    );
                }
                self.script_shown.clone_from(&self.script_time);
                self.script_since = Instant::now();
            }
            "perf" => {
                let s = &self.stats;
                let secs = s.since.map_or(1.0, |t| t.elapsed().as_secs_f64()).max(1e-3);
                let avg = if s.ticks > 0 {
                    s.tick_total.as_secs_f64() * 1e3 / s.ticks as f64
                } else {
                    0.0
                };
                let lua_mb: usize = self.running.values().map(|r| r.lua.memory_used()).sum();
                let js_mb: usize = self
                    .running
                    .values()
                    .filter_map(|r| r.js.as_ref().map(am_script_js::JsResource::memory_used))
                    .sum();
                let net = self.net_totals();
                let kib = |now: u64, then: u64| now.saturating_sub(then) as f64 / 1024.0 / secs;
                info!(
                    "ticks {} | tick avg {avg:.3} ms, max {:.3} ms | inbound {:.1}/s | network out {:.1} KiB/s, in {:.1} KiB/s | lua memory {:.1} MiB | js memory {:.1} MiB",
                    s.ticks,
                    s.tick_max.as_secs_f64() * 1e3,
                    s.inbound as f64 / secs,
                    kib(net.0, s.net.0),
                    kib(net.1, s.net.1),
                    lua_mb as f64 / (1 << 20) as f64,
                    js_mb as f64 / (1 << 20) as f64
                );
                info!(
                    "slowest phase times in one tick: {}",
                    phase_list(&s.phase_max)
                );
                self.stats = Stats {
                    since: Some(Instant::now()),
                    net,
                    ..Default::default()
                };
            }
            "quit" | "exit" => self.quit = true,
            _ => self.command(None, line),
        }
    }

    fn save_bans(&self) {
        if let Ok(text) = toml::to_string_pretty(&self.bans)
            && let Err(e) =
                am_shared::fsx::write_atomic(&self.dir.join("bans.toml"), text.as_bytes())
        {
            warn!("saving bans: {e}");
        }
    }
}

/// The phases, slowest first: `scripts 31.2 ms, players 0.4 ms, ...`.
fn phase_list(phases: &[Duration; PHASES.len()]) -> String {
    let mut list: Vec<_> = PHASES.iter().zip(phases).collect();
    list.sort_by(|a, b| b.1.cmp(a.1));
    list.iter()
        .map(|(name, d)| format!("{name} {:.1} ms", d.as_secs_f64() * 1e3))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn phases_slowest_first() {
        let ms = super::Duration::from_millis;
        let list = super::phase_list(&[ms(1), ms(30), ms(0), ms(2), ms(5)]);
        assert_eq!(
            list,
            "scripts 30.0 ms, players 5.0 ms, entities 2.0 ms, joins 1.0 ms, world 0.0 ms"
        );
    }

    use super::{for_log, split_command};

    #[test]
    fn far_players_are_sent_less_often_and_spread_out() {
        assert_eq!(super::send_every(0.0), 1);
        assert_eq!(super::send_every(100.0 * 100.0), 1);
        assert_eq!(super::send_every(150.0 * 150.0), 2);
        assert_eq!(super::send_every(399.0 * 399.0), 4);
        // Each player once in every four ticks, and not all on the same one.
        for other in 1..=8u32 {
            let ticks = (0..8u32).filter(|t| super::due(*t, other, 4)).count();
            assert_eq!(ticks, 2);
        }
        let on_tick_0 = (1..=8u32).filter(|o| super::due(0, *o, 4)).count();
        assert_eq!(on_tick_0, 2);
        assert!(super::due(u32::MAX, 1, 4), "wraps round");
    }

    #[test]
    fn a_full_state_datagram_always_fits() {
        // Every number at its longest encoding; positions as far out as
        // the server lets a state be.
        let s = am_protocol::PlayerState {
            seq: u32::MAX,
            time_ms: u32::MAX,
            pos: [-am_protocol::limits::WORLD_EXTENT; 3],
            vel: [-1000.0; 3],
            heading: 1.0,
            pose: u8::MAX,
            action: u8::MAX,
            action_seq: u8::MAX,
            action_ms: 0,
        };
        let d = am_protocol::ServerDatagram::States {
            tick: u32::MAX,
            players: vec![(u32::MAX, s); super::STATES_PER_DATAGRAM],
        };
        // QUIC starts at 1200-byte packets, less its own headers.
        let len = am_protocol::encode(&d).len();
        assert!(len <= 1160, "{len} bytes");
    }

    #[test]
    fn passwords_stay_out_of_the_log() {
        let c = "mysql_connection_string";
        assert_eq!(
            for_log(c, "mysql://user:pa:ss@db.lan:3306/game?charset=utf8mb4"),
            "mysql://user:****@db.lan:3306/game?charset=utf8mb4"
        );
        assert_eq!(
            for_log(c, "server=db;userid=me;Password=hunter2;database=x"),
            "server=db;userid=me;Password=****;database=x"
        );
        assert_eq!(for_log(c, "mysql://user@db/x"), "mysql://user@db/x");
        assert_eq!(for_log("sv_licenseKey", "abc"), "****");
        assert_eq!(for_log("my_api_token", "abc"), "****");
        assert_eq!(for_log("sv_hostname", "Leonida RP"), "Leonida RP");
    }

    #[test]
    fn console_arguments_in_quotes_stay_whole() {
        let s = |v: &[&str]| v.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(
            split_command(r#"/SET spawn_points "1,2,3; 4,5,6""#),
            ("set".into(), s(&["spawn_points", "1,2,3; 4,5,6"]))
        );
        assert_eq!(
            split_command("  kick 3   too fast "),
            ("kick".into(), s(&["3", "too", "fast"]))
        );
        assert_eq!(split_command(r#"say """#), ("say".into(), s(&[""])));
        assert_eq!(split_command(""), (String::new(), vec![]));
    }
}
