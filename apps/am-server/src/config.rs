//! `server.toml`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub name: String,
    pub description: String,
    pub bind: SocketAddr,
    pub max_players: u16,
    /// Players must send it to join; servers with one show as locked.
    pub password: Option<String>,
    /// Folder of resources, relative to the server folder.
    pub resources_dir: PathBuf,
    /// Resources started at boot, in order (dependencies come first anyway).
    pub ensure: Vec<String>,
    /// Simulation ticks per second.
    pub tick_rate: u32,
    /// Players receive the state of other players within this many metres.
    pub stream_radius: f32,
    pub world: WorldConfig,
    pub permissions: Permissions,
    /// ConVars scripts read with `GetConvar` (like `set` in the console).
    pub convars: BTreeMap<String, String>,
    /// ConVars clients' scripts can read too (like `setr`).
    pub replicated_convars: BTreeMap<String, String>,
    /// Answer the menu's search for servers on the local network (UDP
    /// port 30198).
    pub lan: bool,
    /// Master list to announce this server to (`host` or `host:port`);
    /// none: not listed publicly. Its players still need the game port
    /// reachable from the internet.
    pub master: Option<String>,
    /// Remote console; off unless it has a password.
    pub rcon: RconConfig,
    /// Numbers for dashboards over HTTP; off unless enabled.
    pub metrics: MetricsConfig,
    /// Checks on how players move (`docs/movement-checks.md`).
    pub movement: crate::movecheck::MovementConfig,
}

/// The metrics listener (`docs/metrics.md`): read-only numbers, no
/// commands, no player names or keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricsConfig {
    pub enabled: bool,
    /// TCP address to listen on. Keep it on 127.0.0.1 unless the port is
    /// firewalled to your own addresses: anyone who reaches it reads it.
    pub bind: SocketAddr,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: "127.0.0.1:30122".parse().unwrap(),
        }
    }
}

/// Remote console (`docs/rcon.md`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RconConfig {
    /// Turns RCON on: 16-256 characters; use a long random one.
    pub password: Option<String>,
    /// TCP address to listen on. Keep it on 127.0.0.1 unless the port is
    /// firewalled to your own addresses: commands are not encrypted.
    pub bind: SocketAddr,
}

impl Default for RconConfig {
    fn default() -> Self {
        Self {
            password: None,
            bind: "127.0.0.1:30121".parse().unwrap(),
        }
    }
}

// Never prints the password.
impl std::fmt::Debug for RconConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RconConfig")
            .field("password", &self.password.as_ref().map(|_| "<hidden>"))
            .field("bind", &self.bind)
            .finish()
    }
}

impl RconConfig {
    /// The password, if RCON is on.
    pub fn enabled(&self) -> Option<&str> {
        self.password.as_deref().filter(|p| !p.is_empty())
    }
}

/// The clock and weather all players share at start.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorldConfig {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM`.
    pub time: String,
    /// Real milliseconds per game minute; 0 stops the clock. Players' games
    /// are put right when 90 game seconds off (the game's own clock runs at
    /// about 5000 by day and twice as fast at night); scripts read this one.
    pub minute_ms: u32,
    /// Weather type, such as SUNNY, CLOUDS, OVERCAST, RAIN, THUNDER.
    pub weather: String,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            date: "2019-07-21".into(),
            time: "12:00".into(),
            minute_ms: 5500,
            weather: "SUNNY".into(),
        }
    }
}

impl WorldConfig {
    /// The configured start, in seconds since 1970 (game calendar).
    pub fn start(&self) -> anyhow::Result<i64> {
        let num = |s: &str| s.trim().parse::<u32>().ok();
        let d: Vec<_> = self.date.split('-').map(num).collect();
        let t: Vec<_> = self.time.split(':').map(num).collect();
        let ([Some(year), Some(month), Some(day)], [Some(hour), Some(minute)]) =
            (d.as_slice(), t.as_slice())
        else {
            anyhow::bail!("world.date must be YYYY-MM-DD and world.time HH:MM");
        };
        am_protocol::DateTime {
            year: *year as i32,
            month: *month,
            day: *day,
            hour: *hour,
            minute: *minute,
            second: 0,
        }
        .to_seconds()
        .filter(|t| (0..am_protocol::limits::WORLD_YEARS * 31_557_600).contains(t))
        .ok_or_else(|| anyhow::anyhow!("world.date or world.time is out of range"))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    /// Principal (`key:<16 hex>`) -> groups.
    pub principals: BTreeMap<String, Vec<String>>,
    /// Group -> permissions granted. `command` grants every command,
    /// `command.kick` only that one.
    pub groups: BTreeMap<String, Vec<String>>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            name: "AmericanM server".into(),
            description: String::new(),
            bind: "0.0.0.0:30120".parse().unwrap(),
            max_players: 32,
            password: None,
            resources_dir: "resources".into(),
            ensure: Vec::new(),
            tick_rate: 20,
            stream_radius: 400.0,
            world: WorldConfig::default(),
            permissions: Permissions::default(),
            convars: BTreeMap::new(),
            replicated_convars: BTreeMap::new(),
            lan: true,
            master: None,
            rcon: RconConfig::default(),
            metrics: MetricsConfig::default(),
            movement: Default::default(),
        }
    }
}

impl ServerConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        let c: Self =
            toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        c.check()?;
        Ok(c)
    }

    pub fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 64,
            "name must be 1-64 characters"
        );
        anyhow::ensure!(
            self.description.len() <= 512,
            "description is longer than 512 bytes"
        );
        anyhow::ensure!(
            (1..=1024).contains(&self.max_players),
            "max_players must be 1-1024"
        );
        anyhow::ensure!(
            (1..=128).contains(&self.tick_rate),
            "tick_rate must be 1-128"
        );
        anyhow::ensure!(
            self.stream_radius > 0.0 && self.stream_radius.is_finite(),
            "stream_radius must be positive"
        );
        if let Some(p) = self.rcon.enabled() {
            anyhow::ensure!(
                (16..=256).contains(&p.chars().count()),
                "rcon.password must be 16-256 characters"
            );
        }
        self.world.start()?;
        anyhow::ensure!(
            am_protocol::WorldState {
                time: 0,
                minute_ms: 0,
                weather: self.world.weather.clone()
            }
            .valid(),
            "world.weather must be an upper-case name such as SUNNY"
        );
        Ok(())
    }
}

pub const EXAMPLE: &str = r#"# AmericanM server configuration.
name = "My AmericanM server"
description = "A place to start"
bind = "0.0.0.0:30120"
max_players = 32
# password = "secret"
resources_dir = "resources"
ensure = ["hello"]
tick_rate = 20
stream_radius = 400.0
# Show up in the menu's LAN list of players on the same network (UDP 30198).
lan = true
# Announce the server on a public master list (TCP 30110 unless given).
# master = "list.example.org"

[world]
date = "2019-07-21"
time = "12:00"
# Real milliseconds per game minute (0 stops the clock).
minute_ms = 5500
# SUNNY, CLEAR, CLOUDS, OVERCAST, DRIZZLE, RAIN, THUNDER, ...
weather = "SUNNY"

# Remote console, off unless a password is set (docs/rcon.md). Use a long
# random password; keep bind on 127.0.0.1 unless the port is firewalled.
[rcon]
# password = "a-long-random-password"
bind = "127.0.0.1:30121"

# Numbers for dashboards: http://127.0.0.1:30122/ shows them, /metrics is
# for Prometheus (docs/metrics.md). Read-only; keep it on 127.0.0.1 too.
[metrics]
enabled = false
bind = "127.0.0.1:30122"

# Moves no player can make: speed, teleports, broken numbers
# (docs/movement-checks.md). check: off, log, event (also the
# playerBadMovement event for scripts) or kick (also kicks after 3 in a
# minute).
[movement]
check = "log"
max_speed = 200.0
join_grace = 90

[permissions.principals]
# Players are identified by their key; `players` on the console shows it.
# "key:0123456789abcdef" = ["admin"]

[permissions.groups]
admin = ["command"]
moderator = ["command.kick"]
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn example_parses() {
        let c: super::ServerConfig = toml::from_str(super::EXAMPLE).unwrap();
        c.check().unwrap();
        assert_eq!(c.ensure, ["hello"]);
        assert_eq!(c.permissions.groups["admin"], ["command"]);
        assert!(c.rcon.enabled().is_none(), "rcon is off by default");
        assert!(!c.metrics.enabled, "metrics are off by default");
        assert!(c.metrics.bind.ip().is_loopback());
    }

    #[test]
    fn rcon_password_is_checked_and_never_printed() {
        let mut c = super::ServerConfig::default();
        c.rcon.password = Some("short".into());
        assert!(c.check().is_err());
        c.rcon.password = Some("a-long-enough-password".into());
        c.check().unwrap();
        assert!(!format!("{c:?}").contains("a-long-enough-password"));
        // Empty means off.
        c.rcon.password = Some(String::new());
        assert!(c.rcon.enabled().is_none());
        c.check().unwrap();
    }
}
