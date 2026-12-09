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

pub const PROTOCOL_VERSION: u16 = 11;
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
    /// World time stays within this many years after 1970.
    pub const WORLD_YEARS: i64 = 200;
    /// ConVar names and state bag keys.
    pub const KEY_MAX: usize = 64;
    pub const CONVAR_VALUE_MAX: usize = 256;
    /// A state bag value, encoded.
    pub const STATE_VALUE_MAX: usize = 16 << 10;
    /// One voice frame (20 ms of Opus): speech at our bitrates is well
    /// under 200 bytes; this leaves room and keeps a datagram small.
    pub const VOICE_FRAME_MAX: usize = 512;
    /// Farthest a player can be heard, in metres, whatever its client asks.
    pub const VOICE_RANGE_MAX: f32 = 500.0;
}

/// The game's name hash (Jenkins one-at-a-time over the lower-cased name):
/// models, weather types and more are named by it.
pub fn joaat(name: &str) -> u32 {
    let mut h: u32 = 0;
    for b in name.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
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
    /// Registers an entity the sender made in its game (its own car): the
    /// sender owns it. Answered with [`ServerMsg::EntityMade`] for `token`.
    CreateEntity {
        token: u32,
        kind: EntityKind,
        model: u32,
        state: EntityState,
    },
    /// An entity the sender made and owns is gone from its game.
    DeleteEntity {
        id: EntityId,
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
    /// What a script set with `SetGameType` ("" until then).
    pub game_type: String,
    /// What a script set with `SetMapName` ("" until then).
    pub map_name: String,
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
    /// The page stays after the player is placed, until a client script
    /// shuts it (`ShutdownLoadingScreenNui`).
    #[serde(default)]
    pub loadscreen_manual_shutdown: bool,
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
        world: WorldState,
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
    /// The shared clock or weather changed (a command, a script).
    World(WorldState),
    /// Every replicated ConVar (`setr`), name and value: on joining and
    /// whenever one changes.
    Convars(Vec<(String, String)>),
    /// A state bag key changed (`GlobalState`, `Player(id).state`). `bag` is
    /// `global` or `player:<id>`; `value` is one [`Value`] encoded with
    /// [`value::encode_list`], nil when the key was removed.
    StateBag {
        bag: String,
        key: String,
        value: Vec<u8>,
    },
    /// A networked entity came into the receiver's scope (or was made in
    /// it). `owner` simulates it and sends its state; `None`: nobody yet.
    EntityCreated(EntityInfo),
    /// An entity left the receiver's scope or was deleted.
    EntityRemoved {
        id: EntityId,
    },
    /// Who simulates an entity now. The new owner starts sending its state;
    /// the old one stops.
    EntityOwner {
        id: EntityId,
        owner: Option<PlayerId>,
    },
    /// While joining, before [`ServerMsg::Welcome`]: the server's resources
    /// hold the join (FiveM's deferrals) and say why. More may follow; the
    /// client keeps waiting while they come.
    Deferral {
        text: String,
    },
    /// The answer to [`ClientMsg::CreateEntity`]: the new entity's id, or
    /// `None` when the server refused it (limit, bad state, kind).
    EntityMade {
        token: u32,
        id: Option<EntityId>,
    },
}

/// A networked entity: its server id, valid while it exists. Players are
/// not entities on the wire (they have [`PlayerId`]s).
pub type EntityId = u16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EntityKind {
    Vehicle,
    Ped,
    Object,
}

/// What a client needs to make an entity in its game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityInfo {
    pub id: EntityId,
    pub kind: EntityKind,
    /// The model's name hash (joaat).
    pub model: u32,
    pub state: EntityState,
    pub owner: Option<PlayerId>,
}

/// An entity's state as its owner reports it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct EntityState {
    /// Increases with every update from the same owner; older ones are
    /// dropped.
    pub seq: u32,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    /// Pitch, roll, yaw in degrees.
    pub rot: [f32; 3],
}

impl EntityState {
    /// Finite numbers inside the world.
    pub fn plausible(&self) -> bool {
        self.pos
            .iter()
            .chain(&self.vel)
            .chain(&self.rot)
            .all(|v| v.is_finite())
            && self.pos.iter().all(|v| v.abs() <= limits::WORLD_EXTENT)
    }
}

/// The clock and weather every player shares. The server owns it; clients
/// put it into the game and let the game's own clock run between updates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldState {
    /// Game time in seconds since 1970-01-01 00:00 (game calendar).
    pub time: i64,
    /// Real milliseconds per game minute; 0 means the clock stands still.
    pub minute_ms: u32,
    /// Weather type name, such as `SUNNY` or `RAIN` (ASCII, upper case).
    pub weather: String,
}

/// A calendar date and time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: i32,
    /// 1-12.
    pub month: u32,
    /// 1-31.
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl DateTime {
    /// From seconds since 1970-01-01 (proleptic Gregorian calendar).
    pub fn from_seconds(t: i64) -> Self {
        let days = t.div_euclid(86_400);
        let secs = t.rem_euclid(86_400) as u32;
        // Days to civil date (H. Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        Self {
            year,
            month,
            day,
            hour: secs / 3600,
            minute: secs / 60 % 60,
            second: secs % 60,
        }
    }

    /// Seconds since 1970-01-01; `None` for a date that does not exist.
    pub fn to_seconds(&self) -> Option<i64> {
        let leap = |y: i64| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let y = i64::from(self.year);
        let len = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap(y) => 29,
            2 => 28,
            _ => return None,
        };
        if !(1..=len).contains(&self.day) || self.hour > 23 || self.minute > 59 || self.second > 59
        {
            return None;
        }
        let (m, d) = (i64::from(self.month), i64::from(self.day));
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(days * 86_400 + i64::from(self.hour * 3600 + self.minute * 60 + self.second))
    }
}

impl WorldState {
    /// The game time `elapsed` after this state was sent.
    pub fn time_after(&self, elapsed: std::time::Duration) -> i64 {
        if self.minute_ms == 0 {
            return self.time;
        }
        let game_ms = elapsed.as_millis() * 60_000 / u128::from(self.minute_ms);
        self.time + (game_ms / 1000) as i64
    }

    /// A weather name a client may use.
    pub fn valid(&self) -> bool {
        !self.weather.is_empty()
            && self.weather.len() <= 32
            && self
                .weather
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && (0..=limits::WORLD_YEARS * 31_557_600).contains(&self.time)
    }
}

/// One player's state as its own client reports it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct PlayerState {
    /// Increases with every update; older ones are dropped.
    pub seq: u32,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub heading: f32,
    /// A movement action (jump, vault, climb) the player's character
    /// started lately; sent in a few states in a row, so receivers play
    /// each `id` once.
    pub action: Option<Action>,
}

/// A movement action as the sender's game requested it for its character.
/// The request fields are the game's own (opaque here).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Action {
    /// Counts up (wrapping) per action of this player.
    pub id: u8,
    pub flags: u32,
    pub conditions: u32,
    pub variant: u32,
    pub stage: u32,
    /// The point it aims at (a ledge top), relative to `pos`, in
    /// centimetres.
    pub target: Option<[i16; 3]>,
    /// Its direction, unit vector times 127.
    pub direction: [i8; 3],
}

impl Action {
    /// A target offset (m) in the wire's centimetres; None if out of range.
    pub fn encode_target(t: [f32; 3]) -> Option<[i16; 3]> {
        let ok = t
            .iter()
            .all(|v| v.is_finite() && (v * 100.0).abs() < i16::MAX as f32);
        ok.then(|| t.map(|v| (v * 100.0).round() as i16))
    }

    pub fn target_m(&self) -> Option<[f32; 3]> {
        self.target.map(|t| t.map(|v| v as f32 / 100.0))
    }

    pub fn encode_direction(d: [f32; 3]) -> [i8; 3] {
        d.map(|v| {
            if v.is_finite() {
                (v.clamp(-1.0, 1.0) * 127.0).round() as i8
            } else {
                0
            }
        })
    }

    pub fn direction_unit(&self) -> [f32; 3] {
        self.direction.map(|v| v as f32 / 127.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientDatagram {
    State(PlayerState),
    /// The state of an entity the sender owns.
    Entity(EntityId, EntityState),
    /// 20 ms of the sender's voice, and who should hear it. Sent only
    /// while the player talks (push-to-talk held or open mic).
    Voice {
        target: VoiceTarget,
        frame: VoiceFrame,
    },
}

/// 20 ms of one player's voice: Opus, 48 kHz mono.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceFrame {
    /// Increases by one per frame while the player talks; a gap is a lost
    /// frame (the receiver conceals it).
    pub seq: u32,
    pub data: Vec<u8>,
}

impl VoiceFrame {
    pub fn valid(&self) -> bool {
        !self.data.is_empty() && self.data.len() <= limits::VOICE_FRAME_MAX
    }
}

/// Who hears a voice frame. Only proximity exists now; radio and phone
/// calls (channels a server script puts players in, heard without
/// distance) become further variants: an old peer drops what it cannot
/// decode rather than misreading it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum VoiceTarget {
    /// Every player within `range` metres, in the same routing bucket.
    Proximity { range: f32 },
}

impl VoiceTarget {
    /// The same target with what a client may ask for enforced: the range
    /// a finite number in `0..=max`.
    pub fn clamped(self, max: f32) -> Self {
        match self {
            VoiceTarget::Proximity { range } => VoiceTarget::Proximity {
                range: if range.is_finite() {
                    range.clamp(0.0, max)
                } else {
                    0.0
                },
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerDatagram {
    /// The players near the receiver (`am-server`'s interest grid).
    States {
        tick: u32,
        players: Vec<(PlayerId, PlayerState)>,
    },
    /// The entities in the receiver's scope that others own.
    Entities {
        tick: u32,
        entities: Vec<(EntityId, EntityState)>,
    },
    /// Another player's voice, relayed because the receiver is a target
    /// (for proximity: near enough, same bucket). The receiver sets the
    /// volume from the distance itself.
    Voice {
        from: PlayerId,
        target: VoiceTarget,
        frame: VoiceFrame,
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

/// A ConVar name or state bag key: the characters event names may have.
pub fn valid_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > limits::KEY_MAX {
        return Err(Error::Invalid("key length"));
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
    {
        return Err(Error::Invalid("key characters"));
    }
    Ok(())
}

/// A state bag's name: `global`, `player:<id>` or `entity:<id>`.
pub fn valid_bag(bag: &str) -> Result<()> {
    let ok = bag == "global"
        || bag
            .strip_prefix("player:")
            .is_some_and(|id| id.parse::<PlayerId>().is_ok_and(|i| i > 0) && !id.starts_with('+'))
        || bag
            .strip_prefix("entity:")
            .is_some_and(|id| id.parse::<EntityId>().is_ok_and(|i| i > 0) && !id.starts_with('+'));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid("state bag name"))
    }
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
    fn dates_round_trip() {
        let d = DateTime {
            year: 2019,
            month: 7,
            day: 21,
            hour: 14,
            minute: 5,
            second: 9,
        };
        let t = d.to_seconds().unwrap();
        assert_eq!(t, 1_563_717_909);
        assert_eq!(DateTime::from_seconds(t), d);
        // Every day of a leap year and the next, at a few times of day.
        for day in 0..731 {
            for s in [0, 1, 43_200, 86_399] {
                let t = 1_577_836_800 + day * 86_400 + s;
                assert_eq!(DateTime::from_seconds(t).to_seconds(), Some(t));
            }
        }
        let feb29 = DateTime {
            month: 2,
            day: 29,
            ..d
        };
        assert_eq!(feb29.to_seconds(), None);
        assert!(
            DateTime {
                year: 2020,
                ..feb29
            }
            .to_seconds()
            .is_some()
        );
        assert_eq!(DateTime { hour: 24, ..d }.to_seconds(), None);
    }

    #[test]
    fn world_time_runs_at_its_rate() {
        let w = WorldState {
            time: 1000,
            minute_ms: 2000,
            weather: "SUNNY".into(),
        };
        assert!(w.valid());
        assert_eq!(w.time_after(std::time::Duration::from_secs(4)), 1120);
        let still = WorldState {
            minute_ms: 0,
            ..w.clone()
        };
        assert_eq!(still.time_after(std::time::Duration::from_secs(60)), 1000);
        assert!(
            !WorldState {
                weather: "sunny".into(),
                ..w.clone()
            }
            .valid()
        );
        assert!(!WorldState { time: -1, ..w }.valid());
    }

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
            action: None,
        });
        assert_eq!(decode::<ClientDatagram>(&encode(&d)).unwrap(), d);
        assert!(encode(&d).len() <= 34);
        // With a jump: still small.
        let d = ClientDatagram::State(PlayerState {
            seq: 9,
            pos: [1.0, 2.0, 3.0],
            vel: [0.0; 3],
            heading: 1.5,
            action: Some(Action {
                id: 200,
                flags: 0x160,
                conditions: 0x0400_0800,
                variant: 1,
                stage: 3,
                target: Action::encode_target([1.25, -0.5, 1.9]),
                direction: Action::encode_direction([0.0, 1.0, f32::NAN]),
            }),
        });
        assert_eq!(decode::<ClientDatagram>(&encode(&d)).unwrap(), d);
        assert!(encode(&d).len() <= 56, "{}", encode(&d).len());
        // The largest a listed player can be (the server packs 15 into one
        // datagram of ~1200 bytes).
        let worst = ServerDatagram::States {
            tick: u32::MAX,
            players: vec![
                (
                    PlayerId::MAX,
                    PlayerState {
                        seq: u32::MAX,
                        action: Some(Action {
                            id: 255,
                            flags: u32::MAX,
                            conditions: u32::MAX,
                            variant: u32::MAX,
                            stage: u32::MAX,
                            target: Some([i16::MIN; 3]),
                            direction: [-127; 3],
                        }),
                        ..Default::default()
                    }
                );
                15
            ],
        };
        assert!(encode(&worst).len() <= 1150, "{}", encode(&worst).len());
    }

    #[test]
    fn action_fields_round_to_the_wire() {
        let t = Action::encode_target([1.234, -0.5, 300.0]).unwrap();
        assert_eq!(t, [123, -50, 30000]);
        assert!(Action::encode_target([400.0, 0.0, 0.0]).is_none());
        assert!(Action::encode_target([f32::NAN, 0.0, 0.0]).is_none());
        let a = Action {
            target: Some(t),
            direction: Action::encode_direction([0.6, -0.8, 2.0]),
            ..Default::default()
        };
        assert_eq!(a.direction, [76, -102, 127]);
        let back = a.target_m().unwrap();
        assert!((back[0] - 1.23).abs() < 1e-6 && (back[2] - 300.0).abs() < 1e-3);
        assert!((a.direction_unit()[1] + 0.8).abs() < 0.01);
    }

    #[test]
    fn voice_frames_fit_a_datagram_and_ranges_are_clamped() {
        let d = ClientDatagram::Voice {
            target: VoiceTarget::Proximity { range: 15.0 },
            frame: VoiceFrame {
                seq: 70_000,
                data: vec![0x55; limits::VOICE_FRAME_MAX],
            },
        };
        let bytes = encode(&d);
        // Opus bytes go as they are (one byte each), plus a few for the rest.
        assert!(
            bytes.len() <= limits::VOICE_FRAME_MAX + 16,
            "{}",
            bytes.len()
        );
        assert_eq!(decode::<ClientDatagram>(&bytes).unwrap(), d);
        let relayed = ServerDatagram::Voice {
            from: 3,
            target: VoiceTarget::Proximity { range: 15.0 },
            frame: VoiceFrame {
                seq: 1,
                data: vec![1; 80],
            },
        };
        assert_eq!(
            decode::<ServerDatagram>(&encode(&relayed)).unwrap(),
            relayed
        );
        let clamp = |r: f32| match (VoiceTarget::Proximity { range: r }).clamped(100.0) {
            VoiceTarget::Proximity { range } => range,
        };
        assert_eq!(
            (clamp(1e9), clamp(-5.0), clamp(f32::NAN), clamp(8.0)),
            (100.0, 0.0, 0.0, 8.0)
        );
        assert!(
            !VoiceFrame {
                seq: 1,
                data: vec![]
            }
            .valid()
        );
        assert!(
            !VoiceFrame {
                seq: 1,
                data: vec![0; limits::VOICE_FRAME_MAX + 1]
            }
            .valid()
        );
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
