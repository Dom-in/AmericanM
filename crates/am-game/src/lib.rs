//! Finds and identifies the user's copy of the game. Read-only: nothing in
//! this crate opens a game file for writing.
//!
//! What is checked, and why:
//! * `MicrosoftGame.Config`: title id, package version and executable name.
//! * the executable's BLAKE3 hash, the same key larp uses to pick its
//!   per-build hook offsets (`larp_game::KNOWN_BUILDS`); an unknown hash
//!   means larp's and AmericanM's offsets do not apply.
//! * top-level `.rpf` archives start with the `RPF9` magic.
//! * files larp's troubleshooting guide names as often missing from
//!   incomplete copies.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

/// The title AmericanM targets.
pub const TITLE_ID: &str = "7952987A";
pub const EXECUTABLE: &str = "game_scarlett_master.exe";

/// Archive magic: `RPF9` as a little-endian u32 at offset 0.
pub const RPF9_MAGIC: [u8; 4] = *b"9FPR";

/// Builds whose executable AmericanM knows. The hash is the BLAKE3 of the
/// unmodified executable.
#[derive(Debug)]
pub struct KnownBuild {
    pub blake3: &'static str,
    pub label: &'static str,
    pub package_version: &'static str,
}

pub const KNOWN_BUILDS: &[KnownBuild] = &[KnownBuild {
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    label: "Xbox Series master",
    package_version: "1.0.2.1",
}];

pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}

/// Files whose absence larp's guide links to specific crashes, with the
/// size it gives where it gives one.
const EXPECTED_FILES: &[(&str, Option<u64>)] = &[
    ("script.rpf", None),
    ("common.rpf", None),
    ("data.rpf", None),
    ("levels.rpf", None),
    ("shaders.rpf", None),
    ("data/ttdb/graphics/ttdb_graphics.ttpf", Some(34_411_776)),
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} is not a directory")]
    NotADirectory(PathBuf),
    #[error("{0} has no MicrosoftGame.Config: not an unpacked Xbox title")]
    NoGameConfig(PathBuf),
    #[error("MicrosoftGame.Config: {0}")]
    BadGameConfig(String),
    #[error("this is title {found}, AmericanM supports {TITLE_ID}")]
    WrongTitle { found: String },
    #[error("{0} is missing")]
    MissingExecutable(PathBuf),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameConfig {
    pub title_id: String,
    pub package_version: String,
    pub display_name: String,
    pub executable: String,
}

impl GameConfig {
    pub fn parse(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}'))
            .map_err(|e| Error::BadGameConfig(e.to_string()))?;
        let find = |tag: &str| doc.descendants().find(|n| n.has_tag_name(tag));
        let title_id = find("TitleId")
            .and_then(|n| n.text())
            .map(|t| t.trim().to_owned())
            .ok_or_else(|| Error::BadGameConfig("no TitleId".into()))?;
        let package_version = find("Identity")
            .and_then(|n| n.attribute("Version"))
            .unwrap_or_default()
            .to_owned();
        let display_name = find("ShellVisuals")
            .and_then(|n| n.attribute("DefaultDisplayName"))
            .unwrap_or_default()
            .to_owned();
        let executable = find("Executable")
            .and_then(|n| n.attribute("Name"))
            .ok_or_else(|| Error::BadGameConfig("no Executable".into()))?
            .to_owned();
        Ok(Self {
            title_id,
            package_version,
            display_name,
            executable,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    MissingFile(String),
    WrongSize {
        file: String,
        expected: u64,
        found: u64,
    },
    NotRpf9(String),
    UnknownBuild(String),
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Issue::MissingFile(p) => write!(f, "missing {p}"),
            Issue::WrongSize {
                file,
                expected,
                found,
            } => {
                write!(f, "{file} is {found} bytes, expected {expected}")
            }
            Issue::NotRpf9(p) => write!(f, "{p} does not start with the RPF9 magic"),
            Issue::UnknownBuild(h) => write!(
                f,
                "executable {} is not a build AmericanM knows; hooks are disabled",
                &h[..16.min(h.len())]
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GameInstall {
    pub dir: PathBuf,
    pub config: GameConfig,
    pub executable: PathBuf,
    pub exe_blake3: String,
    pub build: Option<&'static KnownBuild>,
    pub issues: Vec<Issue>,
}

impl GameInstall {
    /// Inspects `dir`. Hard errors mean "not the game"; soft problems go in
    /// `issues`. `cache` avoids re-hashing a 120 MB executable whose size
    /// and modification time have not changed.
    pub fn inspect(dir: &Path, cache: Option<&Path>) -> Result<Self> {
        if !dir.is_dir() {
            return Err(Error::NotADirectory(dir.to_owned()));
        }
        let cfg_path = dir.join("MicrosoftGame.Config");
        let xml = match std::fs::read_to_string(&cfg_path) {
            Ok(x) => x,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::NoGameConfig(dir.to_owned()));
            }
            Err(source) => {
                return Err(Error::Io {
                    path: cfg_path,
                    source,
                });
            }
        };
        let config = GameConfig::parse(&xml)?;
        if !config.title_id.eq_ignore_ascii_case(TITLE_ID) {
            return Err(Error::WrongTitle {
                found: config.title_id,
            });
        }
        let executable = dir.join(&config.executable);
        if !executable.is_file() {
            return Err(Error::MissingExecutable(executable));
        }
        let exe_blake3 = hash_cached(&executable, cache)?;
        let build = identify(&exe_blake3);

        let mut issues = Vec::new();
        if build.is_none() {
            issues.push(Issue::UnknownBuild(exe_blake3.clone()));
        }
        for (rel, size) in EXPECTED_FILES {
            let p = dir.join(rel);
            match std::fs::metadata(&p) {
                Err(_) => issues.push(Issue::MissingFile((*rel).to_owned())),
                Ok(m) => {
                    if let Some(expected) = *size
                        && m.len() != expected
                    {
                        issues.push(Issue::WrongSize {
                            file: (*rel).to_owned(),
                            expected,
                            found: m.len(),
                        });
                    }
                }
            }
        }
        issues.extend(check_archives(dir)?);
        Ok(Self {
            dir: dir.to_owned(),
            config,
            executable,
            exe_blake3,
            build,
            issues,
        })
    }
}

/// Every top-level `.rpf` whose first four bytes are not `RPF9`.
fn check_archives(dir: &Path) -> Result<Vec<Issue>> {
    let io = |source| Error::Io {
        path: dir.to_owned(),
        source,
    };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let path = entry.map_err(io)?.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rpf"))
        {
            continue;
        }
        let mut magic = [0u8; 4];
        let ok = File::open(&path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
            && magic == RPF9_MAGIC;
        if !ok {
            out.push(Issue::NotRpf9(
                path.file_name().unwrap().to_string_lossy().into_owned(),
            ));
        }
    }
    out.sort_by_key(|i| i.to_string());
    Ok(out)
}

pub fn hash_file(path: &Path) -> Result<String> {
    let io = |source| Error::Io {
        path: path.to_owned(),
        source,
    };
    let mut f = File::open(path).map_err(io)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct HashCacheEntry {
    path: PathBuf,
    len: u64,
    modified_ns: u128,
    blake3: String,
}

fn hash_cached(path: &Path, cache: Option<&Path>) -> Result<String> {
    let meta = std::fs::metadata(path).map_err(|source| Error::Io {
        path: path.to_owned(),
        source,
    })?;
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    if let Some(cache) = cache
        && let Ok(text) = std::fs::read_to_string(cache)
        && let Ok(entry) = toml::from_str::<HashCacheEntry>(&text)
        && entry.path == path
        && entry.len == meta.len()
        && entry.modified_ns == modified_ns
        && modified_ns != 0
    {
        return Ok(entry.blake3);
    }
    let blake3 = hash_file(path)?;
    if let Some(cache) = cache {
        let entry = HashCacheEntry {
            path: path.to_owned(),
            len: meta.len(),
            modified_ns,
            blake3: blake3.clone(),
        };
        // A cache that cannot be written only costs a re-hash next time.
        if let Ok(text) = toml::to_string(&entry) {
            let _ = am_shared::fsx::write_atomic(cache, text.as_bytes());
        }
    }
    Ok(blake3)
}

/// Common install locations to offer when nothing is configured.
pub fn candidate_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for drive in b'C'..=b'Z' {
        for sub in ["Games\\XboxGame", "XboxGames\\Grand Theft Auto VI\\Content"] {
            let p = PathBuf::from(format!("{}:\\{sub}", drive as char));
            if p.join("MicrosoftGame.Config").is_file() {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<Game configVersion=\"1\">
  <TitleId>7952987A</TitleId>
  <Identity Name=\"X\" Publisher=\"CN=Y\" Version=\"1.0.2.1\" />
  <ShellVisuals DefaultDisplayName=\"Test Title\" />
  <ExecutableList><Executable Name=\"game_scarlett_master.exe\" Id=\"A\" /></ExecutableList>
</Game>";

    #[test]
    fn parses_game_config() {
        let c = GameConfig::parse(CONFIG).unwrap();
        assert_eq!(c.title_id, "7952987A");
        assert_eq!(c.package_version, "1.0.2.1");
        assert_eq!(c.display_name, "Test Title");
        assert_eq!(c.executable, EXECUTABLE);
    }

    fn fake_install(dir: &Path) {
        std::fs::write(dir.join("MicrosoftGame.Config"), CONFIG).unwrap();
        std::fs::write(dir.join(EXECUTABLE), b"MZ not the real thing").unwrap();
        std::fs::write(dir.join("script.rpf"), b"9FPR....").unwrap();
        std::fs::write(dir.join("common.rpf"), b"RPF7....").unwrap();
    }

    #[test]
    fn reports_soft_issues_without_failing() {
        let dir = tempfile::tempdir().unwrap();
        fake_install(dir.path());
        let g = GameInstall::inspect(dir.path(), None).unwrap();
        assert!(g.build.is_none());
        assert!(g.issues.iter().any(|i| matches!(i, Issue::UnknownBuild(_))));
        assert!(g.issues.contains(&Issue::NotRpf9("common.rpf".into())));
        assert!(!g.issues.contains(&Issue::NotRpf9("script.rpf".into())));
        assert!(g.issues.contains(&Issue::MissingFile(
            "data/ttdb/graphics/ttdb_graphics.ttpf".into()
        )));
    }

    #[test]
    fn rejects_other_titles_and_plain_folders() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            GameInstall::inspect(dir.path(), None),
            Err(Error::NoGameConfig(_))
        ));
        std::fs::write(
            dir.path().join("MicrosoftGame.Config"),
            CONFIG.replace("7952987A", "12345678"),
        )
        .unwrap();
        assert!(matches!(
            GameInstall::inspect(dir.path(), None),
            Err(Error::WrongTitle { .. })
        ));
    }

    #[test]
    fn hash_cache_is_used_and_invalidated_by_size() {
        let dir = tempfile::tempdir().unwrap();
        fake_install(dir.path());
        let cache = dir.path().join("hash.toml");
        let exe = dir.path().join(EXECUTABLE);
        let first = hash_cached(&exe, Some(&cache)).unwrap();
        assert_eq!(first, hash_file(&exe).unwrap());
        // Poison the cached hash: same size and time, so it is trusted.
        let text = std::fs::read_to_string(&cache)
            .unwrap()
            .replace(&first, "cached");
        std::fs::write(&cache, text).unwrap();
        assert_eq!(hash_cached(&exe, Some(&cache)).unwrap(), "cached");
        std::fs::write(&exe, b"MZ a different length").unwrap();
        assert_eq!(
            hash_cached(&exe, Some(&cache)).unwrap(),
            hash_file(&exe).unwrap()
        );
    }
}
