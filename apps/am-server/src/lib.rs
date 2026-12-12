//! The AmericanM dedicated server.
//!
//! Threads: a small tokio runtime runs the QUIC endpoint and one task per
//! connection (handshake, rate limits, file serving); one simulation
//! thread owns all state (players, resources and their Lua states) and is
//! the only place game logic runs. They talk through channels: [`Inbound`]
//! into the simulation, [`Out`] to each connection.
//!
//! The server runs no game: it holds what clients report and what scripts
//! decide, and relays it. See `docs/02-feasibility.md` for why, and what
//! that means for server authority.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use am_protocol::{ClientMsg, PlayerId, PlayerState, ServerDatagram, ServerInfo, ServerMsg};

pub mod capture;
pub mod config;
pub mod entities;
pub mod grid;
pub mod metrics;
pub mod movecheck;
mod net;
pub mod perms;
pub mod rcon;
mod sim;
pub mod template;

pub use config::ServerConfig;

/// The simulation's answer to a join.
pub enum JoinReply {
    /// Still joining: a resource holds the join and says why.
    Wait(String),
    /// Joined (the id and the welcome), or refused and why.
    /// The welcome is boxed: it is far larger than a reason.
    Done(Result<(PlayerId, Box<ServerMsg>), String>),
}

pub enum Inbound {
    Join {
        name: String,
        public_key: [u8; 32],
        game_build: Option<String>,
        out: tokio::sync::mpsc::Sender<Out>,
        /// The connection's round-trip time in ms, kept current.
        ping: std::sync::Arc<std::sync::atomic::AtomicU32>,
        /// Waiting messages (deferrals), then the outcome.
        reply: tokio::sync::mpsc::UnboundedSender<JoinReply>,
    },
    Msg {
        player: PlayerId,
        msg: ClientMsg,
    },
    State {
        player: PlayerId,
        state: PlayerState,
    },
    /// 20 ms of the player's voice, for the players it targets.
    Voice {
        player: PlayerId,
        target: am_protocol::VoiceTarget,
        frame: am_protocol::VoiceFrame,
    },
    /// The state of an entity the player says it owns.
    EntityState {
        player: PlayerId,
        id: am_protocol::EntityId,
        state: am_protocol::EntityState,
    },
    Left {
        player: PlayerId,
        reason: String,
    },
    Console(String),
    /// A console line from RCON; the reply gets the lines it logged.
    Rcon {
        line: String,
        reply: tokio::sync::oneshot::Sender<Vec<String>>,
    },
    Shutdown,
}

pub enum Out {
    Msg(ServerMsg),
    Datagram(ServerDatagram),
    Close(String),
}

pub(crate) struct Shared {
    pub info: RwLock<ServerInfo>,
    /// Files clients may download, by BLAKE3.
    pub files: RwLock<HashMap<[u8; 32], PathBuf>>,
    pub password: Option<String>,
    /// UDP bytes sent and received over all connections, for `perf`.
    pub sent: std::sync::atomic::AtomicU64,
    pub received: std::sync::atomic::AtomicU64,
    /// Datagrams to players dropped: their queue was full, or QUIC had no
    /// room (congestion).
    pub dropped: std::sync::atomic::AtomicU64,
}

pub struct ServerHandle {
    pub addr: SocketAddr,
    pub fingerprint: am_net::Fingerprint,
    /// Where RCON listens, if it is on.
    pub rcon_addr: Option<SocketAddr>,
    /// Where the metrics listener is, if it is on.
    pub metrics_addr: Option<SocketAddr>,
    pub inbound: std::sync::mpsc::Sender<Inbound>,
    sim: Option<std::thread::JoinHandle<()>>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl ServerHandle {
    /// Blocks until the simulation ends (console `quit` or [`Self::shutdown`]).
    pub fn wait(mut self) {
        if let Some(s) = self.sim.take() {
            let _ = s.join();
        }
    }

    pub fn shutdown(self) {
        let _ = self.inbound.send(Inbound::Shutdown);
        self.wait();
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

/// Starts a server whose files (certificate, bans, resources) live in `dir`.
pub fn start(cfg: ServerConfig, dir: &Path) -> anyhow::Result<ServerHandle> {
    cfg.check()?;
    let cert = am_net::ServerCert::load_or_create(dir)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("am-net")
        .enable_all()
        .build()?;
    let endpoint = {
        let _g = runtime.enter();
        am_net::server_endpoint(cfg.bind, &cert)?
    };
    let addr = endpoint.local_addr()?;
    let shared = Arc::new(Shared {
        info: RwLock::new(ServerInfo {
            name: cfg.name.clone(),
            description: cfg.description.clone(),
            max_players: cfg.max_players,
            players: 0,
            locked: cfg.password.is_some(),
            server_version: am_shared::VERSION.into(),
            game_type: String::new(),
            map_name: String::new(),
        }),
        files: RwLock::new(HashMap::new()),
        password: cfg.password.clone(),
        sent: Default::default(),
        received: Default::default(),
        dropped: Default::default(),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    runtime.spawn(net::accept_loop(endpoint, shared.clone(), tx.clone()));
    if cfg.lan {
        let port = addr.port();
        runtime.spawn(async move {
            match am_net::lan::bind(am_net::lan::PORT).await {
                Ok(s) => {
                    tracing::info!(port = am_net::lan::PORT, "answering LAN searches");
                    am_net::lan::answer(s, port).await;
                }
                // Another server on this PC has it; this one is still
                // reachable by address.
                Err(e) => tracing::info!("LAN search not answered: {e}"),
            }
        });
    }
    if let Some(master) = cfg.master.as_deref().map(am_net::master::with_port) {
        let port = addr.port();
        runtime.spawn(async move {
            let mut listed = false;
            loop {
                let wait = match am_net::master::heartbeat(&master, port).await {
                    Ok(next) => {
                        if !listed {
                            tracing::info!("announced to the master list {master}");
                            listed = true;
                        }
                        next
                    }
                    Err(e) => {
                        tracing::warn!("master list {master}: {e}");
                        listed = false;
                        am_net::master::INTERVAL
                    }
                };
                tokio::time::sleep(wait).await;
            }
        });
    }
    let rcon_addr = match cfg.rcon.enabled() {
        Some(pw) => Some(rcon::start(
            &runtime,
            cfg.rcon.bind,
            pw,
            dir.join(rcon::AUDIT_FILE),
            tx.clone(),
        )?),
        None => None,
    };
    let (snapshot, metrics_addr) = if cfg.metrics.enabled {
        let snapshot = metrics::SharedSnapshot::default();
        let addr = metrics::start(&runtime, cfg.metrics.bind, snapshot.clone())?;
        (Some(snapshot), Some(addr))
    } else {
        (None, None)
    };
    let mut sim = sim::Sim::new(cfg, dir.to_owned(), shared, rx)?;
    if let Some(s) = snapshot {
        sim.publish_metrics_to(s);
    }
    let sim = std::thread::Builder::new()
        .name("am-sim".into())
        .spawn(move || sim.run())?;
    tracing::info!(%addr, fingerprint = %hex::encode(cert.fingerprint), "server listening");
    Ok(ServerHandle {
        addr,
        fingerprint: cert.fingerprint,
        rcon_addr,
        metrics_addr,
        inbound: tx,
        sim: Some(sim),
        runtime: Some(runtime),
    })
}
