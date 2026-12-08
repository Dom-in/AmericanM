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
    pub permissions: Permissions,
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
            permissions: Permissions::default(),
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
    }
}
