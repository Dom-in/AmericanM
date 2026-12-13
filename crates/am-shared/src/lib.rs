//! Paths, the launcher's configuration file and small helpers that every
//! AmericanM crate shares.
//!
//! Everything AmericanM writes lives under one root (`%LOCALAPPDATA%\AmericanM`
//! unless `AMERICANM_HOME` is set). The game directory is only ever read.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod crash;
pub mod fsx;
pub mod language;
pub mod loading;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot determine a user directory; set AMERICANM_HOME")]
    NoHome,
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {source}")]
    Toml {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("serialising configuration: {0}")]
    TomlSer(#[from] toml::ser::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

/// The directories AmericanM owns.
#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    /// `AMERICANM_HOME`, else `%LOCALAPPDATA%\AmericanM`.
    pub fn discover() -> Result<Self> {
        if let Some(home) = std::env::var_os("AMERICANM_HOME").filter(|v| !v.is_empty()) {
            return Ok(Self {
                root: PathBuf::from(home),
            });
        }
        let local = std::env::var_os("LOCALAPPDATA").ok_or(Error::NoHome)?;
        Ok(Self {
            root: PathBuf::from(local).join("AmericanM"),
        })
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("americanm.toml")
    }
    /// Versioned, immutable translation-layer installs: `layers\<id>\<tag>\`.
    pub fn layers(&self) -> PathBuf {
        self.root.join("layers")
    }
    /// Per-layer state that survives updates and rollbacks: saves, settings
    /// (`LARP_DATA_DIR`) and the shader cache (`LARP_CACHE_DIR`).
    pub fn layer_data(&self, layer_id: &str) -> PathBuf {
        self.root.join("layer-data").join(layer_id).join("data")
    }
    /// Multiplayer sessions' game data (`LARP_DATA_DIR`): starts empty and
    /// is never the player's single-player data, so a session cannot load,
    /// show or overwrite their saves.
    pub fn sandbox_data(&self, layer_id: &str) -> PathBuf {
        self.root.join("layer-data").join(layer_id).join("sandbox")
    }
    pub fn layer_cache(&self, layer_id: &str) -> PathBuf {
        self.root.join("layer-data").join(layer_id).join("cache")
    }
    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// Content-addressed resource files downloaded from servers.
    pub fn resource_cache(&self) -> PathBuf {
        self.root.join("cache").join("resources")
    }
    pub fn identity_file(&self) -> PathBuf {
        self.root.join("identity.key")
    }
    pub fn known_servers_file(&self) -> PathBuf {
        self.root.join("known_servers.toml")
    }
}

/// Which translation layer the user wants. `Auto` follows the GPU
/// recommendation; anything else is the user's choice and always wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LayerChoice {
    #[default]
    Auto,
    Amd,
    /// Also what a configuration saved with VODKA (no longer supported:
    /// larp is the stable one) reads as.
    #[serde(alias = "vodka")]
    Nvidia,
}

/// Which upstream releases may be installed without the user asking for a
/// specific tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    /// Only releases AmericanM has validated (see `am-translation`'s list).
    #[default]
    Validated,
    /// The newest upstream release, tested or not. The user opts in.
    Latest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ConsoleProfile {
    #[default]
    Auto,
    SeriesX,
    SeriesS,
}

/// `americanm.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub game_dir: Option<PathBuf>,
    pub layer: LayerChoice,
    pub update_channel: UpdateChannel,
    /// Check for layer updates when the launcher opens. Installing is
    /// still the user's decision.
    pub check_updates_on_start: bool,
    pub console: ConsoleProfile,
    pub player_name: Option<String>,
    pub favourites: Vec<String>,
    /// Most recent first, at most [`Config::RECENT_MAX`].
    pub recent: Vec<String>,
    /// A larp build the user runs themselves (e.g. a source build) instead
    /// of a managed install: `larp.exe` and the layer it belongs to.
    pub custom_layer_exe: Option<PathBuf>,
    /// The game's language for AmericanM sessions: a code such as `en` or
    /// `system`, put into the game's own language setting (see
    /// [`language`]). Unset: the game's setting is left as it is.
    pub language: Option<String>,
    /// Master list the menu and `americanm servers public` read public
    /// servers from (`host` or `host:port`); none: no public list.
    pub master: Option<String>,
}

impl Config {
    pub const RECENT_MAX: usize = 20;

    /// Missing file: defaults.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|source| Error::Toml {
                path: path.to_owned(),
                source,
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(Error::Io {
                path: path.to_owned(),
                source: e,
            }),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        fsx::write_atomic(path, text.as_bytes())
    }

    pub fn note_recent(&mut self, address: &str) {
        self.recent.retain(|a| a != address);
        self.recent.insert(0, address.to_owned());
        self.recent.truncate(Self::RECENT_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_is_default_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("americanm.toml");
        let mut cfg = Config::load(&path).unwrap();
        assert_eq!(cfg, Config::default());
        cfg.layer = LayerChoice::Nvidia;
        cfg.game_dir = Some(PathBuf::from(r"D:\Games\XboxGame"));
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), cfg);
    }

    #[test]
    fn a_vodka_config_now_means_larp_for_nvidia() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("americanm.toml");
        std::fs::write(&path, "layer = \"vodka\"\n").unwrap();
        assert_eq!(Config::load(&path).unwrap().layer, LayerChoice::Nvidia);
    }

    #[test]
    fn recent_servers_are_unique_newest_first_and_capped() {
        let mut cfg = Config::default();
        for i in 0..30 {
            cfg.note_recent(&format!("10.0.0.{i}:30120"));
        }
        cfg.note_recent("10.0.0.15:30120");
        assert_eq!(cfg.recent.len(), Config::RECENT_MAX);
        assert_eq!(cfg.recent[0], "10.0.0.15:30120");
        assert_eq!(
            cfg.recent
                .iter()
                .filter(|a| *a == "10.0.0.15:30120")
                .count(),
            1
        );
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.toml");
        std::fs::write(&path, "layr = \"amd\"\n").unwrap();
        assert!(Config::load(&path).is_err());
    }
}
