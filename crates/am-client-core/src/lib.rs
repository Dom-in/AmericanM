//! The client half of a session, independent of the game: the launcher's
//! server browser, the in-game client and test bots all use it.

pub mod entities;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use am_net::identity::Identity;
use am_net::{
    Connected, Connection, Endpoint, Fingerprint, RecvStream, SendStream, read_frame, write_frame,
};
use am_protocol::{
    ClientDatagram, ClientMsg, ClientResource, FileRequest, PROTOCOL_VERSION, PlayerId,
    PlayerState, PlayerSummary, ServerDatagram, ServerInfo, ServerMsg,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Net(#[from] am_net::Error),
    #[error(transparent)]
    Protocol(#[from] am_protocol::Error),
    #[error("the server refused: {0}")]
    Rejected(String),
    #[error("the server closed the connection")]
    Closed,
    #[error("unexpected reply from the server")]
    Unexpected,
    #[error("timed out")]
    Timeout,
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0} failed verification")]
    BadFile(String),
}

pub type Result<T> = std::result::Result<T, Error>;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

async fn within<T>(f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, f)
        .await
        .map_err(|_| Error::Timeout)?
}

async fn expect(recv: &mut RecvStream) -> Result<ServerMsg> {
    read_frame(recv).await?.ok_or(Error::Closed)
}

/// Asks a server for its public information without joining.
pub async fn query(
    addr: SocketAddr,
    pinned: Option<Fingerprint>,
) -> Result<(ServerInfo, Connected, Duration)> {
    within(async {
        let started = std::time::Instant::now();
        let (_ep, conn, connected) = am_net::connect(addr, pinned).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| am_net::Error::Stream(e.to_string()))?;
        write_frame(&mut send, &ClientMsg::Query).await?;
        let reply = expect(&mut recv).await?;
        let rtt = started.elapsed();
        conn.close(0u32.into(), b"query");
        match reply {
            ServerMsg::Info(info) => Ok((info, connected, rtt)),
            _ => Err(Error::Unexpected),
        }
    })
    .await
}

pub struct JoinOptions {
    pub addr: SocketAddr,
    pub name: String,
    pub password: Option<String>,
    pub game_build: Option<String>,
    pub pinned: Option<Fingerprint>,
}

pub struct Session {
    // Kept so the socket lives as long as the session.
    _endpoint: Endpoint,
    pub conn: Connection,
    send: std::sync::Arc<tokio::sync::Mutex<SendStream>>,
    recv: RecvStream,
    pub connected: Connected,
    pub player_id: PlayerId,
    pub info: ServerInfo,
    /// Everyone on the server, this player included.
    pub players: Vec<PlayerSummary>,
    pub resources: Vec<ClientResource>,
    /// The shared clock and weather at the time of joining.
    pub world: am_protocol::WorldState,
    seq: std::sync::Arc<std::sync::atomic::AtomicU32>,
    motion: std::sync::Arc<std::sync::Mutex<Motion>>,
}

pub async fn join(opts: &JoinOptions, identity: &Identity) -> Result<Session> {
    join_with(opts, identity, |_| {}).await
}

/// How long a join may wait once the server's resources hold it
/// (deferrals); before they say anything, the usual handshake time.
const HELD_JOIN: Duration = Duration::from_secs(600);

/// [`join`], telling `waiting` what the server's resources say while they
/// hold the join (FiveM's deferrals: queues, whitelists, checks).
pub async fn join_with(
    opts: &JoinOptions,
    identity: &Identity,
    mut waiting: impl FnMut(&str),
) -> Result<Session> {
    let (endpoint, conn, connected, send, mut recv) = within(async {
        let (endpoint, conn, connected) = am_net::connect(opts.addr, opts.pinned).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| am_net::Error::Stream(e.to_string()))?;
        write_frame(
            &mut send,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                client_version: am_shared::VERSION.into(),
                name: opts.name.clone(),
                password: opts.password.clone(),
                game_build: opts.game_build.clone(),
                public_key: identity.public_key(),
            },
        )
        .await?;
        let nonce = match expect(&mut recv).await? {
            ServerMsg::Challenge { nonce } => nonce,
            ServerMsg::Rejected { reason } => return Err(Error::Rejected(reason)),
            _ => return Err(Error::Unexpected),
        };
        write_frame(
            &mut send,
            &ClientMsg::Auth {
                signature: identity.sign_challenge(&nonce),
            },
        )
        .await?;
        Ok((endpoint, conn, connected, send, recv))
    })
    .await?;
    let started = std::time::Instant::now();
    let mut held = false;
    loop {
        let limit = if held { HELD_JOIN } else { HANDSHAKE_TIMEOUT };
        let left = limit.saturating_sub(started.elapsed());
        let msg = tokio::time::timeout(left, expect(&mut recv))
            .await
            .map_err(|_| Error::Timeout)??;
        match msg {
            ServerMsg::Deferral { text } => {
                held = true;
                waiting(&text);
            }
            ServerMsg::Welcome {
                player_id,
                info,
                players,
                resources,
                world,
            } => {
                return Ok(Session {
                    _endpoint: endpoint,
                    conn,
                    send: std::sync::Arc::new(tokio::sync::Mutex::new(send)),
                    recv,
                    connected,
                    player_id,
                    info,
                    players,
                    resources,
                    world,
                    seq: Default::default(),
                    motion: Default::default(),
                });
            }
            ServerMsg::Rejected { reason } => return Err(Error::Rejected(reason)),
            _ => return Err(Error::Unexpected),
        }
    }
}

/// Sends control messages (chat, commands, events) from any task while the
/// session reads; cheap to clone. Messages from all clones keep their order
/// per sender.
#[derive(Clone)]
pub struct ControlSender {
    send: std::sync::Arc<tokio::sync::Mutex<SendStream>>,
}

impl ControlSender {
    pub async fn send(&self, msg: &ClientMsg) -> Result<()> {
        Ok(write_frame(&mut *self.send.lock().await, msg).await?)
    }
}

/// Milliseconds on this process's clock, for `PlayerState::time_ms`.
fn clock_ms() -> u32 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_millis() as u32
}

/// Sends this player's state as datagrams; cheap to clone, usable from any
/// thread (sending never blocks).
#[derive(Clone)]
pub struct StateSender {
    conn: Connection,
    seq: std::sync::Arc<std::sync::atomic::AtomicU32>,
    motion: std::sync::Arc<std::sync::Mutex<Motion>>,
}

/// The pose and last action every state carries.
#[derive(Debug, Default, Clone, Copy)]
struct Motion {
    pose: u8,
    action: u8,
    action_seq: u8,
    action_ms: u32,
}

impl StateSender {
    pub fn send(&self, pos: [f32; 3], vel: [f32; 3], heading: f32) {
        let state = self.state(pos, vel, heading);
        self.send_datagram(&ClientDatagram::State(state));
    }

    /// The next state, numbered and timed now, without sending it: for a
    /// caller that sends it later ([`Self::send_datagram`]), such as a test
    /// bot holding it back like a slow network would.
    pub fn state(&self, pos: [f32; 3], vel: [f32; 3], heading: f32) -> PlayerState {
        let seq = self
            .seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1);
        let m = *self.motion.lock().unwrap_or_else(|e| e.into_inner());
        PlayerState {
            seq,
            time_ms: clock_ms(),
            pos,
            vel,
            heading,
            pose: m.pose,
            action: m.action,
            action_seq: m.action_seq,
            action_ms: m.action_ms,
        }
    }

    /// Sends a datagram as it is.
    pub fn send_datagram(&self, d: &ClientDatagram) {
        am_net::send_datagram(&self.conn, d);
    }

    /// The pose ([`am_protocol::pose`] bits) the next states carry.
    pub fn set_pose(&self, pose: u8) {
        self.motion.lock().unwrap_or_else(|e| e.into_inner()).pose = pose;
    }

    /// The player starts `action` ([`am_protocol::action`]) now: the next
    /// states carry it, until the next action.
    pub fn act(&self, action: u8) {
        let mut m = self.motion.lock().unwrap_or_else(|e| e.into_inner());
        m.action = action;
        m.action_seq = m.action_seq.wrapping_add(1);
        m.action_ms = clock_ms();
    }

    /// The state of an entity this client owns (`state.seq` increasing per
    /// entity, kept by the caller).
    pub fn send_entity(&self, id: am_protocol::EntityId, state: am_protocol::EntityState) {
        am_net::send_datagram(&self.conn, &ClientDatagram::Entity(id, state));
    }

    /// 20 ms of this player's voice, for `target` (the server decides who
    /// actually hears it).
    pub fn send_voice(&self, target: am_protocol::VoiceTarget, frame: am_protocol::VoiceFrame) {
        am_net::send_datagram(&self.conn, &ClientDatagram::Voice { target, frame });
    }

    /// Whether the connection has ended.
    pub fn closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }
}

impl Session {
    pub async fn send(&mut self, msg: &ClientMsg) -> Result<()> {
        Ok(write_frame(&mut *self.send.lock().await, msg).await?)
    }

    /// The next control message; `None` once the server ends the session.
    pub async fn next(&mut self) -> Result<Option<ServerMsg>> {
        Ok(read_frame(&mut self.recv).await?)
    }

    pub fn send_state(&mut self, pos: [f32; 3], vel: [f32; 3], heading: f32) {
        self.state_sender().send(pos, vel, heading);
    }

    /// A handle for sending state from another thread while this session
    /// reads control messages; it shares the session's sequence numbers.
    pub fn state_sender(&self) -> StateSender {
        StateSender {
            conn: self.conn.clone(),
            seq: self.seq.clone(),
            motion: self.motion.clone(),
        }
    }

    /// A handle for sending control messages while this session reads them.
    pub fn control_sender(&self) -> ControlSender {
        ControlSender {
            send: self.send.clone(),
        }
    }

    pub async fn next_datagram(&self) -> Result<ServerDatagram> {
        let d = self.conn.read_datagram().await.map_err(|_| Error::Closed)?;
        Ok(am_protocol::decode(&d)?)
    }

    /// Every file of every resource, from `cache` (`<hex hash>`) or the
    /// server. Returns how many were downloaded.
    pub async fn sync_resources(&self, cache: &Path) -> Result<usize> {
        let mut fetched = 0;
        for r in &self.resources {
            for f in &r.files {
                if fetch_file(
                    &self.conn,
                    cache,
                    &f.blake3,
                    f.size,
                    &format!("{}/{}", r.name, f.path),
                )
                .await?
                {
                    fetched += 1;
                }
            }
        }
        Ok(fetched)
    }

    /// Ends the session and waits (briefly) until the server has been told,
    /// so it sees the player leave now rather than at the idle timeout.
    pub async fn close(self, why: &str) {
        self.conn.close(0u32.into(), why.as_bytes());
        let _ = tokio::time::timeout(Duration::from_secs(1), self._endpoint.wait_idle()).await;
    }
}

/// Where a file with this hash lives in the cache.
pub fn cache_path(cache: &Path, hash: &[u8; 32]) -> PathBuf {
    cache.join(hex::encode(hash))
}

/// `true` if downloaded, `false` if already cached. The cache is
/// content-addressed, so a file is trusted only if it hashes to its name.
pub async fn fetch_file(
    conn: &Connection,
    cache: &Path,
    hash: &[u8; 32],
    size: u64,
    label: &str,
) -> Result<bool> {
    let path = cache_path(cache, hash);
    if let Ok(bytes) = std::fs::read(&path)
        && blake3::hash(&bytes).as_bytes() == hash
    {
        return Ok(false);
    }
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| am_net::Error::Stream(e.to_string()))?;
    write_frame(&mut send, &FileRequest { blake3: *hash }).await?;
    let _ = send.finish();
    let limit = usize::try_from(size).unwrap_or(usize::MAX).min(64 << 20);
    let bytes = recv
        .read_to_end(limit)
        .await
        .map_err(|e| am_net::Error::Stream(e.to_string()))?;
    if blake3::hash(&bytes).as_bytes() != hash {
        return Err(Error::BadFile(label.to_owned()));
    }
    am_shared::fsx::write_atomic(&path, &bytes).map_err(|e| Error::Io {
        path: path.clone(),
        source: std::io::Error::other(e),
    })?;
    Ok(true)
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("player_id", &self.player_id)
            .field("server", &self.info.name)
            .finish_non_exhaustive()
    }
}
