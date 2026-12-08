//! The AmericanM wire protocol.
//!
//! Transport (see `am-net`): one QUIC connection per player.
//! * Control: one bidirectional stream of length-prefixed [`ClientMsg`] /
//!   [`ServerMsg`] frames, reliable and ordered.
//! * State: QUIC datagrams ([`ClientDatagram`] / [`ServerDatagram`]),
//!   unreliable, newest wins: a lost position is replaced by the next one
//!   rather than resent.
//! * Files: one bidirectional stream per resource file request.
//!
//! Encoding is postcard (compact varints, no field names). Script event
//! arguments use [`value`]'s own codec, which bounds nesting depth.
//!
//! Everything a peer sends is checked against [`limits`] before use.

use serde::{Deserialize, Serialize};

pub mod value;

pub use value::Value;

pub const PROTOCOL_VERSION: u16 = 3;
/// QUIC ALPN: a client of another protocol version fails the handshake
/// early instead of sending frames the server cannot read.
pub const ALPN: &[u8] = b"americanm/1";
/// What a client signs to prove it holds its identity key.
pub const AUTH_CONTEXT: &[u8] = b"americanm-auth-v1";

pub mod limits {
    pub const MAX_FRAME: usize = 1 << 20;
    pub const NAME_MIN: usize = 2;
    pub const NAME_MAX: usize = 32;
    pub const CHAT_MAX: usize = 256;
    pub const COMMAND_MAX: usize = 256;
    pub const EVENT_NAME_MAX: usize = 64;
    pub const EVENT_ARGS_MAX: usize = 16 << 10;
    pub const VALUE_DEPTH: usize = 16;
    /// The playable map fits well inside this, in metres from the origin.
    pub const WORLD_EXTENT: f32 = 50_000.0;
    /// Faster than any vehicle in the game; a jump past this between two
    /// updates is a teleport the server did not make.
    pub const MAX_SPEED: f32 = 200.0;
}

pub type PlayerId = u32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientMsg {
    /// Server-browser query, allowed before `Hello`; answered with `Info`
    /// and nothing else.
    Query,
    Hello {
        protocol: u16,
        client_version: String,
        name: String,
        password: Option<String>,
        /// BLAKE3 of the game executable, if a game is attached.
        game_build: Option<String>,
        /// Ed25519 public key: the player's identity across sessions.
        public_key: [u8; 32],
    },
    /// Signature over `AUTH_CONTEXT || nonce`.
    Auth {
        signature: Vec<u8>,
    },
    Chat {
        text: String,
    },
    Command {
        line: String,
    },
    /// A script event for the server. `args`: [`value::encode_list`].
    Event {
        name: String,
        args: Vec<u8>,
    },
    Ping {
        nonce: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub description: String,
    pub max_players: u16,
    pub players: u16,
    pub locked: bool,
    pub server_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceFile {
    pub path: String,
    pub blake3: [u8; 32],
    pub size: u64,
}

/// A resource as a client sees it: the files it must run on its side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientResource {
    pub name: String,
    pub version: String,
    pub files: Vec<ResourceFile>,
    /// Scripts to run on the client, in order (paths among `files`).
    pub scripts: Vec<String>,
    /// The HTML page shown over the game, if any (a path among `files`).
    pub ui_page: Option<String>,
    /// A page shown full-screen while the game loads (a path among `files`).
    #[serde(default)]
    pub loadscreen: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSummary {
    pub id: PlayerId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerMsg {
    Info(ServerInfo),
    Challenge {
        nonce: [u8; 32],
    },
    Welcome {
        player_id: PlayerId,
        info: ServerInfo,
        players: Vec<PlayerSummary>,
        resources: Vec<ClientResource>,
    },
    Rejected {
        reason: String,
    },
    PlayerJoined(PlayerSummary),
    PlayerLeft {
        id: PlayerId,
        reason: String,
    },
    Chat {
        from: Option<PlayerId>,
        text: String,
    },
    Event {
        name: String,
        args: Vec<u8>,
    },
    ResourceStarted(ClientResource),
    ResourceStopped {
        name: String,
    },
    Notify {
        text: String,
    },
    Kicked {
        reason: String,
    },
    Pong {
        nonce: u64,
    },
}

/// One player's state as its own client reports it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct PlayerState {
    /// Increases with every update; older ones are dropped.
    pub seq: u32,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub heading: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientDatagram {
    State(PlayerState),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerDatagram {
    /// The players near the receiver (`am-server`'s interest grid).
    States {
        tick: u32,
        players: Vec<(PlayerId, PlayerState)>,
    },
}

/// Request on a file stream: the file's hash. Answer: its bytes, then EOF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRequest {
    pub blake3: [u8; 32],
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum Error {
    #[error("frame of {0} bytes exceeds the limit")]
    TooLarge(usize),
    #[error("malformed message: {0}")]
    Decode(String),
    #[error("invalid: {0}")]
    Invalid(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("in-memory encoding cannot fail")
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T> {
    if bytes.len() > limits::MAX_FRAME {
        return Err(Error::TooLarge(bytes.len()));
    }
    postcard::from_bytes(bytes).map_err(|e| Error::Decode(e.to_string()))
}

/// `u32` little-endian length, then the message.
pub fn frame<T: Serialize>(msg: &T) -> Vec<u8> {
    let body = encode(msg);
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

pub fn valid_name(name: &str) -> Result<()> {
    let n = name.chars().count();
    if !(limits::NAME_MIN..=limits::NAME_MAX).contains(&n) {
        return Err(Error::Invalid("name length"));
    }
    if name.trim() != name || name.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("name characters"));
    }
    Ok(())
}

pub fn valid_text(text: &str, max: usize) -> Result<()> {
    if text.is_empty() || text.len() > max {
        return Err(Error::Invalid("text length"));
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(Error::Invalid("control characters"));
    }
    Ok(())
}

pub fn valid_event_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > limits::EVENT_NAME_MAX {
        return Err(Error::Invalid("event name length"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
    {
        return Err(Error::Invalid("event name characters"));
    }
    Ok(())
}

impl PlayerState {
    /// Finite numbers inside the world.
    pub fn plausible(&self) -> bool {
        let finite = self
            .pos
            .iter()
            .chain(&self.vel)
            .chain([&self.heading])
            .all(|v| v.is_finite());
        finite && self.pos.iter().all(|v| v.abs() <= limits::WORLD_EXTENT)
    }

    /// Whether moving from `prev` to `self` in `dt` seconds is possible.
    pub fn reachable_from(&self, prev: &PlayerState, dt: f32) -> bool {
        let d2: f32 = (0..3).map(|i| (self.pos[i] - prev.pos[i]).powi(2)).sum();
        let max = limits::MAX_SPEED * dt.max(0.05) + 2.0;
        d2 <= max * max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_compactly() {
        let msg = ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            client_version: "0.1.0".into(),
            name: "Tester".into(),
            password: None,
            game_build: None,
            public_key: [7; 32],
        };
        let bytes = encode(&msg);
        assert!(bytes.len() < 60, "{} bytes", bytes.len());
        assert_eq!(decode::<ClientMsg>(&bytes).unwrap(), msg);
        let d = ClientDatagram::State(PlayerState {
            seq: 9,
            pos: [1.0, 2.0, 3.0],
            vel: [0.0; 3],
            heading: 1.5,
        });
        assert_eq!(decode::<ClientDatagram>(&encode(&d)).unwrap(), d);
        assert!(encode(&d).len() <= 34);
    }

    #[test]
    fn garbage_and_oversized_input_are_errors() {
        assert!(decode::<ClientMsg>(&[0xff, 0xff, 0xff]).is_err());
        assert!(matches!(
            decode::<ClientMsg>(&vec![0u8; limits::MAX_FRAME + 1]),
            Err(Error::TooLarge(_))
        ));
    }

    #[test]
    fn validation() {
        assert!(valid_name("Jason").is_ok());
        assert!(valid_name(" Jason").is_err());
        assert!(valid_name("J").is_err());
        assert!(valid_name("a\u{7}b").is_err());
        assert!(valid_event_name("chat:message").is_ok());
        assert!(valid_event_name("bad name").is_err());
        assert!(valid_text(&"x".repeat(limits::CHAT_MAX + 1), limits::CHAT_MAX).is_err());
    }

    #[test]
    fn movement_checks() {
        let a = PlayerState {
            pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let near = PlayerState {
            pos: [10.0, 0.0, 0.0],
            ..Default::default()
        };
        let far = PlayerState {
            pos: [5000.0, 0.0, 0.0],
            ..Default::default()
        };
        assert!(near.reachable_from(&a, 0.1));
        assert!(!far.reachable_from(&a, 0.1));
        assert!(
            !PlayerState {
                pos: [f32::NAN, 0.0, 0.0],
                ..Default::default()
            }
            .plausible()
        );
        assert!(
            !PlayerState {
                pos: [1e6, 0.0, 0.0],
                ..Default::default()
            }
            .plausible()
        );
    }
}
