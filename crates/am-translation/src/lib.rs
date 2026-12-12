//! One interface over two separately maintained translation layers.
//!
//! The layers are kept apart, exactly as upstream ships them: AmericanM
//! never patches either one. What they share, and what AmericanM relies on,
//! is the contract of larp's command line and folders:
//!
//! * `bin\larp.exe run --execute --console series-x|series-s <game exe>`
//! * `LARP_GAME_DIR`, `LARP_DATA_DIR`, `LARP_CACHE_DIR`
//! * `<root>\mods\*.dll`, loaded into larp's process before the title runs
//!   (how AmericanM's in-game client gets in).
//!
//! Anything layer-specific (which repository, which release asset, notes
//! about cards) lives in [`LayerSpec`].

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use am_gpu::{AdapterInfo, Console, Recommendation, SuggestedLayer, Vendor};
use am_shared::{ConsoleProfile, LayerChoice, Paths, UpdateChannel};
use am_updater::github::{Asset, Release};
use am_updater::store::{self, InstalledVersion, Source, Store};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum LayerId {
    Amd,
    Nvidia,
    Vodka,
}

impl LayerId {
    pub const ALL: [LayerId; 3] = [LayerId::Amd, LayerId::Nvidia, LayerId::Vodka];

    pub fn key(self) -> &'static str {
        match self {
            LayerId::Amd => "amd",
            LayerId::Nvidia => "nvidia",
            LayerId::Vodka => "vodka",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "amd" | "larp-amd" => Some(Self::Amd),
            "nvidia" | "larp" | "nv" => Some(Self::Nvidia),
            "vodka" => Some(Self::Vodka),
            _ => None,
        }
    }

    pub fn spec(self) -> &'static LayerSpec {
        match self {
            LayerId::Amd => &AMD,
            LayerId::Nvidia => &NVIDIA,
            LayerId::Vodka => &VODKA,
        }
    }
}

pub struct LayerSpec {
    pub id: LayerId,
    pub name: &'static str,
    pub owner: &'static str,
    pub repo: &'static str,
    pub branch: &'static str,
    /// Which asset of a release is the full Windows package.
    pub asset: fn(&str) -> bool,
    /// The layer's program, from the package's root folder.
    pub exe: &'static str,
    /// Runtimes the package does not carry, fetched at install by its own
    /// `scripts\get-runtimes.ps1 -Components ...` (pinned and checked by
    /// SHA-256 there); empty: none.
    pub runtimes: &'static str,
}

/// Both layers come from LarpCity's larp: one release holds a Windows
/// package for each vendor (since v1.3.0).
pub static AMD: LayerSpec = LayerSpec {
    id: LayerId::Amd,
    name: "larp (AMD)",
    owner: "larpcity",
    repo: "larp",
    branch: "main",
    asset: |n| n.ends_with("-windows-amd-FULL.zip"),
    exe: "bin/larp.exe",
    runtimes: "",
};

pub static NVIDIA: LayerSpec = LayerSpec {
    id: LayerId::Nvidia,
    name: "larp (NVIDIA)",
    owner: "larpcity",
    repo: "larp",
    branch: "main",
    asset: |n| n.ends_with("-windows-FULL.zip"),
    exe: "bin/larp.exe",
    runtimes: "",
};

/// skuza's VODKA: a fork of larp for NVIDIA RTX cards, faster and with
/// its own keyboard and mouse controls. Same command line, data folders
/// and `mods` folder; `vodka.exe` sits at the package's root, and the
/// D3D12 Agility SDK comes beside it at install.
pub static VODKA: LayerSpec = LayerSpec {
    id: LayerId::Vodka,
    name: "VODKA",
    owner: "skuza-oss",
    repo: "vodka",
    branch: "main",
    asset: |n| n == "vodka-win64.zip",
    exe: "vodka.exe",
    runtimes: "D3D12",
};

impl LayerSpec {
    pub fn upstream_url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.repo)
    }

    pub fn pick_asset<'a>(&self, r: &'a Release) -> Option<&'a Asset> {
        r.assets.iter().find(|a| (self.asset)(&a.name))
    }
}

/// LarpCity's larp controls file (`LARP_CONTROLS_INI`) with every key
/// action unbound: the keys are the AmericanM client's.
pub const UNBOUND_CONTROLS: &str = concat!(
    "; Written by AmericanM at each launch: its client maps the keys, so larp
",
    "; binds none and keeps only the mouse camera.
",
    "profile = custom
",
    "keyboard_driving = 0
",
    "move_up = none
",
    "move_down = none
",
    "move_left = none
",
    "move_right = none
",
    "sprint = none
",
    "confirm = none
",
    "jump = none
",
    "reload = none
",
    "cancel = none
",
    "enter_vehicle = none
",
    "interact = none
",
    "weapon_wheel = none
",
    "cover = none
",
    "crouch = none
",
    "look_behind = none
",
    "focus = none
",
    "view = none
",
    "menu = none
",
    "pause = none
",
    "map = none
",
    "right_stick_mouse = none
",
    "handbrake = none
",
    "aim_key = none
",
    "shoot_key = none
",
    "dpad_up = none
",
    "dpad_down = none
",
    "dpad_left = none
",
    "dpad_right = none
",
    "horn = none
",
    "radio_wheel = none
",
    "headlights = none
",
    "walk = none
",
    "left_stick_drag = none
",
    "right_stick_drag = none
",
);

/// Releases AmericanM has installed, launched into the world and played
/// with its client loaded, by layer, tag and archive hash. The `Validated`
/// channel installs only these; see `docs/04-roadmap-and-risks.md`
/// ("Validating a layer release").
pub const VALIDATED: &[(LayerId, &str, &str)] = &[
    // 2026-12-12, RTX card, 16 GB RAM: world loaded, joined a server,
    // resources, chat, another player drawn; a 15-minute session.
    (
        LayerId::Vodka,
        "v0.6.3",
        "648141989cbd35a587e784c62411f35020a91a6a2b477e69dbe3951f2b952786",
    ),
];

pub fn is_validated(layer: LayerId, tag: &str, sha256: Option<&str>) -> bool {
    VALIDATED.iter().any(|(l, t, h)| {
        *l == layer && *t == tag && sha256.is_some_and(|s| s.eq_ignore_ascii_case(h))
    })
}

/// What `Auto` means on this PC; an explicit choice is returned as is.
pub fn resolve(choice: LayerChoice, rec: Option<&Recommendation>) -> Option<LayerId> {
    match choice {
        LayerChoice::Amd => Some(LayerId::Amd),
        LayerChoice::Nvidia => Some(LayerId::Nvidia),
        LayerChoice::Vodka => Some(LayerId::Vodka),
        // On NVIDIA, VODKA: the faster of the two made for those cards.
        LayerChoice::Auto => rec.and_then(|r| r.layer).map(|l| match l {
            SuggestedLayer::Amd => LayerId::Amd,
            SuggestedLayer::Nvidia => LayerId::Vodka,
        }),
    }
}

/// What the user should know before running `layer` on `adapter`. Empty:
/// the layer is made for this card.
pub fn compatibility_notes(layer: LayerId, adapter: &AdapterInfo) -> Vec<String> {
    let mut out = Vec::new();
    match (layer, adapter.vendor()) {
        (LayerId::Amd, Vendor::Amd) | (LayerId::Nvidia | LayerId::Vodka, Vendor::Nvidia) => {}
        (LayerId::Vodka, Vendor::Amd | Vendor::Intel) => out.push(
            "VODKA is made and tested for NVIDIA RTX cards only; on this card use larp's AMD build.".into(),
        ),
        (LayerId::Amd, Vendor::Nvidia | Vendor::Intel) => out.push(
            "larp's AMD build is made for Radeon cards; on this card use its NVIDIA build.".into(),
        ),
        (LayerId::Nvidia, Vendor::Amd | Vendor::Intel) => out.push(
            "larp's NVIDIA build is made for GeForce cards; on this card use its AMD build.".into(),
        ),
        (_, Vendor::Other(id)) => out.push(format!("Unknown GPU vendor {id:#06x}.")),
    }
    if layer == LayerId::Nvidia && adapter.vendor() == Vendor::Nvidia {
        out.push("Set the NVIDIA shader heap once: `larp.exe nv-profile --mb 2048` (1024 on 8 GB cards), as Administrator.".into());
    }
    if adapter.caps.is_some_and(|c| c.mesh_shader_tier == 0) {
        out.push("This card has no mesh shaders; neither layer can run on it.".into());
    }
    out
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Update(#[from] am_updater::Error),
    #[error("{0}")]
    NotInstalled(String),
    #[error("release {0} has no Windows package this layer recognises")]
    NoAsset(String),
    #[error("starting {path}: {source}")]
    Spawn {
        path: PathBuf,
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// A runnable larp: a managed install, or a build the user points at.
#[derive(Debug, Clone)]
pub struct Installation {
    pub layer: LayerId,
    pub root: PathBuf,
    pub larp_exe: PathBuf,
    /// `None` for a custom build.
    pub version: Option<InstalledVersion>,
}

impl Installation {
    /// For a custom build, `%LOCALAPPDATA%\larp\mods`, which every larp
    /// variant also reads; AmericanM's client there stays inert unless the
    /// launcher started the game.
    pub fn mods_dir(&self) -> PathBuf {
        // VODKA reads only the folder beside it (and `LARP_MODS_DIR`).
        if self.version.is_some() || self.layer == LayerId::Vodka {
            return self.root.join("mods");
        }
        std::env::var_os("LOCALAPPDATA")
            .map(|l| PathBuf::from(l).join("larp").join("mods"))
            .unwrap_or_else(|| self.root.join("mods"))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub layer: LayerId,
    pub installed: Option<String>,
    pub newest: Option<ReleaseInfo>,
    pub newest_validated: Option<ReleaseInfo>,
    /// What the configured channel would install, if it differs from what
    /// is installed.
    pub offer: Option<ReleaseInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub validated: bool,
    pub asset: String,
    pub size: u64,
}

pub struct Manager {
    paths: Paths,
}

impl Manager {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn store(&self, layer: LayerId) -> Store {
        Store::open(self.paths.layers().join(layer.key()))
    }

    pub fn installed(&self, layer: LayerId) -> Result<Option<Installation>> {
        Ok(self.store(layer).current()?.map(|(v, root)| Installation {
            layer,
            larp_exe: root.join(layer.spec().exe),
            root,
            version: Some(v),
        }))
    }

    /// A larp the user built or unpacked themselves.
    pub fn custom(layer: LayerId, larp_exe: &Path) -> Result<Installation> {
        if !larp_exe.is_file() {
            return Err(Error::NotInstalled(format!(
                "{} does not exist",
                larp_exe.display()
            )));
        }
        // The package root: the program's folder, or above `bin`.
        let up = layer.spec().exe.matches('/').count();
        let mut root = larp_exe.parent().unwrap_or(Path::new("."));
        for _ in 0..up {
            root = root.parent().unwrap_or(root);
        }
        let root = root.to_owned();
        Ok(Installation {
            layer,
            root,
            larp_exe: larp_exe.to_owned(),
            version: None,
        })
    }

    pub fn update_status(
        &self,
        layer: LayerId,
        releases: &[Release],
        channel: UpdateChannel,
        prereleases: bool,
    ) -> Result<UpdateStatus> {
        let spec = layer.spec();
        let info = |r: &Release| -> Option<ReleaseInfo> {
            let a = spec.pick_asset(r)?;
            Some(ReleaseInfo {
                tag: r.tag_name.clone(),
                published_at: r.published_at.clone(),
                prerelease: r.prerelease,
                validated: is_validated(layer, &r.tag_name, a.sha256()),
                asset: a.name.clone(),
                size: a.size,
            })
        };
        let eligible: Vec<ReleaseInfo> = releases
            .iter()
            .filter(|r| prereleases || !r.prerelease)
            .filter_map(info)
            .collect();
        let newest = eligible.first().cloned();
        let newest_validated = eligible.iter().find(|r| r.validated).cloned();
        let installed = self.store(layer).current()?.map(|(v, _)| v);
        let candidate = match channel {
            UpdateChannel::Validated => newest_validated.clone(),
            UpdateChannel::Latest => newest.clone(),
        };
        let offer = candidate.filter(|c| match &installed {
            None => true,
            Some(v) if v.tag == c.tag => false,
            // Only forward: a release published before the installed one
            // is not an update.
            Some(v) => match (&v.published_at, &c.published_at) {
                (Some(have), Some(new)) => new > have,
                _ => true,
            },
        });
        Ok(UpdateStatus {
            layer,
            installed: installed.map(|v| v.tag),
            newest,
            newest_validated,
            offer,
        })
    }

    /// Downloads, verifies and installs `release`, then makes it current.
    /// The previous version stays installed for [`Manager::rollback`].
    pub fn install(
        &self,
        layer: LayerId,
        release: &Release,
        progress: impl FnMut(u64),
    ) -> Result<Installation> {
        let asset = layer
            .spec()
            .pick_asset(release)
            .ok_or_else(|| Error::NoAsset(release.tag_name.clone()))?;
        let (zip, sha) =
            am_updater::download::fetch_asset(asset, &self.paths.downloads(), false, progress)?;
        let st = self.store(layer);
        st.install_zip(
            &zip,
            Source {
                tag: &release.tag_name,
                published_at: release.published_at.as_deref(),
                sha256: Some(&sha),
            },
            |dir| store::find_containing(dir, layer.spec().exe, 3),
        )?;
        st.activate(&release.tag_name)?;
        if let Some(inst) = self.installed(layer)? {
            fetch_runtimes(layer.spec(), &inst.root)?;
        }
        // The archive is kept only until the install is known good.
        let _ = std::fs::remove_file(&zip);
        let _ = st.prune(2);
        self.installed(layer)?
            .ok_or_else(|| Error::NotInstalled("install vanished".into()))
    }

    pub fn rollback(&self, layer: LayerId) -> Result<String> {
        Ok(self.store(layer).rollback()?)
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }
}

/// Fetches the runtimes `spec` needs beside its program (see
/// [`LayerSpec::runtimes`]) with the package's own script, which checks
/// every file's SHA-256; nothing when they are there already.
pub fn fetch_runtimes(spec: &LayerSpec, root: &Path) -> Result<()> {
    if spec.runtimes.is_empty() || root.join("D3D12").join("D3D12Core.dll").is_file() {
        return Ok(());
    }
    let script = root.join("scripts").join("get-runtimes.ps1");
    // Windows PowerShell leaves the script's own folder out of its
    // defaults: the destination is given.
    let status = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .args(["-Components", spec.runtimes, "-Destination"])
        .arg(root)
        .current_dir(root)
        .status()
        .map_err(|source| Error::Spawn {
            path: script.clone(),
            source,
        })?;
    if !status.success() || !root.join("D3D12").join("D3D12Core.dll").is_file() {
        return Err(Error::NotInstalled(format!(
            "{} could not fetch its runtimes ({}); run {} -Components {} -Destination {}",
            spec.name,
            status,
            script.display(),
            spec.runtimes,
            root.display()
        )));
    }
    Ok(())
}

/// Single player with the user's own data, or an AmericanM session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    SinglePlayer,
    /// Sandbox: the session's own empty data folder, whatever the layer or
    /// the user's environment says, so no save is loaded or written over.
    Multiplayer,
}

/// Everything needed to start the game through a layer.
#[derive(Debug, Clone)]
pub struct LaunchPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Always set.
    pub env: Vec<(String, String)>,
    /// Set only where the user's environment has no value.
    pub defaults: Vec<(String, String)>,
    pub cwd: PathBuf,
}

pub fn console_for(profile: ConsoleProfile, rec: Option<&Recommendation>) -> &'static str {
    match profile {
        ConsoleProfile::SeriesX => "series-x",
        ConsoleProfile::SeriesS => "series-s",
        ConsoleProfile::Auto => match rec.map(|r| r.console) {
            Some(Console::SeriesS) => "series-s",
            _ => "series-x",
        },
    }
}

impl LaunchPlan {
    /// `session_env`: AmericanM's own variables for its in-game client
    /// (server address, session token); empty for a plain single-player
    /// start.
    pub fn new(
        inst: &Installation,
        paths: &Paths,
        game_exe: &Path,
        console: &str,
        mode: Mode,
        session_env: Vec<(String, String)>,
    ) -> Self {
        let key = inst.layer.key();
        let mut env = vec![(
            "LARP_GAME_DIR".to_owned(),
            game_exe
                .parent()
                .unwrap_or(Path::new("."))
                .display()
                .to_string(),
        )];
        // Managed installs keep saves and the shader cache outside the
        // versioned folder, so updates and rollbacks keep both. A custom
        // build keeps whatever the user's own environment says.
        let mut defaults = Vec::new();
        if inst.version.is_some() {
            defaults.push((
                "LARP_DATA_DIR".into(),
                paths.layer_data(key).display().to_string(),
            ));
            defaults.push((
                "LARP_CACHE_DIR".into(),
                paths.layer_cache(key).display().to_string(),
            ));
        }
        if mode == Mode::Multiplayer {
            defaults.retain(|(k, _)| k != "LARP_DATA_DIR");
            env.push((
                "LARP_DATA_DIR".into(),
                paths.sandbox_data(key).display().to_string(),
            ));
        }
        env.extend(session_env);
        Self {
            program: inst.larp_exe.clone(),
            args: vec![
                "run".into(),
                "--execute".into(),
                "--console".into(),
                console.into(),
                game_exe.display().to_string(),
            ],
            env,
            defaults,
            cwd: inst.root.clone(),
        }
    }

    pub fn spawn(&self) -> Result<Child> {
        let mut cmd = self.command();
        cmd.spawn().map_err(|source| Error::Spawn {
            path: self.program.clone(),
            source,
        })
    }

    /// The command [`Self::spawn`] runs, for callers that set up its
    /// input and output themselves.
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args).current_dir(&self.cwd);
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        for (k, v) in &self.defaults {
            if std::env::var_os(k).is_none() {
                cmd.env(k, v);
            }
        }
        cmd
    }
}

/// Removes the game's story saves from a multiplayer session's data folder
/// ([`Paths::sandbox_data`]) and returns how many it removed.
///
/// A session is map and players only, but the game still autosaves its
/// story progress there, and loads it at the next start. A story save from
/// one session can then leave the next one in a story state, for example
/// with the pause map locked. The game names these saves `SARC…`; its
/// profile (`Player~…`: settings, language, controls) is kept. Only the
/// sandbox folder is touched: the player's single-player saves live
/// elsewhere ([`Paths::layer_data`]) and are never read here.
pub fn clear_story_saves(sandbox: &Path) -> std::io::Result<usize> {
    fn walk(dir: &Path, in_saves: bool, removed: &mut usize) -> std::io::Result<()> {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            // Never follow links out of the sandbox folder.
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            if in_saves
                && name
                    .get(..4)
                    .is_some_and(|p| p.eq_ignore_ascii_case("SARC"))
            {
                std::fs::remove_dir_all(&path)?;
                *removed += 1;
            } else {
                walk(
                    &path,
                    in_saves || name.eq_ignore_ascii_case("saves"),
                    removed,
                )?;
            }
        }
        Ok(())
    }
    let mut removed = 0;
    walk(sandbox, false, &mut removed)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_gpu::Caps;

    #[test]
    fn story_saves_go_and_the_profile_stays() {
        let d = tempfile::tempdir().unwrap();
        let user = d.path().join("7952987A/saves/0009000000000001/user");
        let story = user.join("SARC0015~f3ad35e1a05a7da0/v398");
        let profile = user.join("Player~333dc56ddffd8ea0/v3");
        // A SARC-named folder outside `saves` is not a save.
        let other = d.path().join("7952987A/temp/SARC-notes");
        for p in [&story, &profile, &other] {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("0"), b"x").unwrap();
        }
        assert_eq!(clear_story_saves(d.path()).unwrap(), 1);
        assert!(!user.join("SARC0015~f3ad35e1a05a7da0").exists());
        assert!(profile.join("0").exists());
        assert!(other.join("0").exists());
        // Nothing left to do, and a missing folder is fine.
        assert_eq!(clear_story_saves(d.path()).unwrap(), 0);
        assert_eq!(clear_story_saves(&d.path().join("none")).unwrap(), 0);
    }

    fn rel(tag: &str, date: &str, pre: bool, asset: &str) -> Release {
        Release {
            tag_name: tag.into(),
            name: None,
            prerelease: pre,
            draft: false,
            published_at: Some(date.into()),
            body: None,
            assets: vec![Asset {
                name: asset.into(),
                size: 1,
                url: "u".into(),
                digest: Some("sha256:00".into()),
            }],
            html_url: "h".into(),
        }
    }

    #[test]
    fn explicit_choice_beats_the_recommendation() {
        let rec = Recommendation {
            adapter: 0,
            layer: Some(SuggestedLayer::Amd),
            console: Console::SeriesX,
            supported: true,
            notes: vec![],
        };
        assert_eq!(resolve(LayerChoice::Auto, Some(&rec)), Some(LayerId::Amd));
        assert_eq!(
            resolve(LayerChoice::Nvidia, Some(&rec)),
            Some(LayerId::Nvidia)
        );
        assert_eq!(resolve(LayerChoice::Auto, None), None);
        assert_eq!(
            resolve(LayerChoice::Vodka, Some(&rec)),
            Some(LayerId::Vodka)
        );
    }

    #[test]
    fn auto_on_nvidia_is_vodka() {
        let rec = Recommendation {
            adapter: 0,
            layer: Some(SuggestedLayer::Nvidia),
            console: Console::SeriesX,
            supported: true,
            notes: vec![],
        };
        assert_eq!(resolve(LayerChoice::Auto, Some(&rec)), Some(LayerId::Vodka));
        assert_eq!(
            resolve(LayerChoice::Nvidia, Some(&rec)),
            Some(LayerId::Nvidia)
        );
        assert_eq!(LayerId::parse("vodka"), Some(LayerId::Vodka));
        let v = rel("v0.6.3", "2026-12-10", false, "vodka-win64.zip");
        assert_eq!(VODKA.pick_asset(&v).unwrap().name, "vodka-win64.zip");
        assert!(NVIDIA.pick_asset(&v).is_none());
        assert_eq!(VODKA.exe, "vodka.exe");
        assert_eq!(VODKA.runtimes, "D3D12");
    }

    #[test]
    fn assets_are_picked_per_layer() {
        let nv = rel("v1.2.5", "2026-12-08", true, "larp-v1.2.5-windows-FULL.zip");
        let mut nv2 = nv.clone();
        nv2.assets.insert(
            0,
            Asset {
                name: "larp-v1.2.5-windows-UPDATE.zip".into(),
                size: 1,
                url: "u".into(),
                digest: None,
            },
        );
        assert_eq!(
            NVIDIA.pick_asset(&nv2).unwrap().name,
            "larp-v1.2.5-windows-FULL.zip"
        );
        assert!(AMD.pick_asset(&nv).is_none());
        // v1.3.0: one release, a package per vendor.
        let mut both = rel(
            "v1.3.0",
            "2026-12-09",
            false,
            "larp-v1.3.0-amd-windows-amd-FULL.zip",
        );
        for n in [
            "larp-v1.3.0-amd-windows-amd-UPDATE.zip",
            "larp-v1.3.0-linux-linux-FULL.zip",
            "larp-v1.3.0-windows-FULL.zip",
            "larp-v1.3.0-windows-UPDATE.zip",
        ] {
            both.assets.push(Asset {
                name: n.into(),
                size: 1,
                url: "u".into(),
                digest: None,
            });
        }
        assert_eq!(
            AMD.pick_asset(&both).unwrap().name,
            "larp-v1.3.0-amd-windows-amd-FULL.zip"
        );
        assert_eq!(
            NVIDIA.pick_asset(&both).unwrap().name,
            "larp-v1.3.0-windows-FULL.zip"
        );
    }

    #[test]
    fn the_validated_channel_offers_nothing_untested() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Manager::new(Paths::at(tmp.path()));
        let list = [rel(
            "v1.3.0",
            "2026-12-07T19:55:07Z",
            false,
            "larp-v1.3.0-amd-windows-amd-FULL.zip",
        )];
        let s = m
            .update_status(LayerId::Amd, &list, UpdateChannel::Validated, false)
            .unwrap();
        assert!(s.offer.is_none());
        assert_eq!(s.newest.unwrap().tag, "v1.3.0");
        let s = m
            .update_status(LayerId::Amd, &list, UpdateChannel::Latest, false)
            .unwrap();
        assert_eq!(s.offer.unwrap().tag, "v1.3.0");
    }

    #[test]
    fn prereleases_only_on_request() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Manager::new(Paths::at(tmp.path()));
        let list = [
            rel(
                "v1.2.6-rc.1",
                "2026-12-08T05:44:22Z",
                true,
                "larp-v1.2.6-windows-FULL.zip",
            ),
            rel(
                "v1.2.4",
                "2026-12-01T00:00:00Z",
                false,
                "larp-v1.2.4-windows-FULL.zip",
            ),
        ];
        let s = m
            .update_status(LayerId::Nvidia, &list, UpdateChannel::Latest, false)
            .unwrap();
        assert_eq!(s.newest.unwrap().tag, "v1.2.4");
        let s = m
            .update_status(LayerId::Nvidia, &list, UpdateChannel::Latest, true)
            .unwrap();
        assert_eq!(s.newest.unwrap().tag, "v1.2.6-rc.1");
    }

    #[test]
    fn launch_plan_keeps_user_data_outside_versioned_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::at(tmp.path());
        let inst = Installation {
            layer: LayerId::Amd,
            root: tmp.path().join("layers/amd/amd-4.6"),
            larp_exe: tmp.path().join("layers/amd/amd-4.6/bin/larp.exe"),
            version: Some(InstalledVersion {
                tag: "amd-4.6".into(),
                dir: "amd-4.6".into(),
                root: String::new(),
                published_at: None,
                sha256: None,
                installed_unix: 0,
            }),
        };
        let exe = Path::new(r"D:\Games\XboxGame\game_scarlett_master.exe");
        let get = |v: &[(String, String)], key: &str| {
            v.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };

        let sp = LaunchPlan::new(&inst, &paths, exe, "series-x", Mode::SinglePlayer, vec![]);
        assert_eq!(sp.args[..4], ["run", "--execute", "--console", "series-x"]);
        assert!(
            Path::new(&get(&sp.defaults, "LARP_DATA_DIR").unwrap())
                .ends_with("layer-data/amd/data")
        );
        assert!(get(&sp.env, "LARP_DATA_DIR").is_none());
        assert_eq!(inst.mods_dir(), inst.root.join("mods"));

        // A session always gets the empty sandbox folder, as a forced value,
        // so a LARP_DATA_DIR in the user's environment (their saves) loses.
        let mp = LaunchPlan::new(&inst, &paths, exe, "series-x", Mode::Multiplayer, vec![]);
        assert!(
            Path::new(&get(&mp.env, "LARP_DATA_DIR").unwrap()).ends_with("layer-data/amd/sandbox")
        );
        assert!(get(&mp.defaults, "LARP_DATA_DIR").is_none());
        assert!(
            get(&mp.defaults, "LARP_CACHE_DIR").is_some(),
            "the shader cache is still shared"
        );

        // Same for a custom build, which otherwise sets no data folder.
        let custom = Installation {
            version: None,
            ..inst.clone()
        };
        let mp = LaunchPlan::new(&custom, &paths, exe, "series-x", Mode::Multiplayer, vec![]);
        assert!(get(&mp.env, "LARP_DATA_DIR").is_some());
        let sp = LaunchPlan::new(&custom, &paths, exe, "series-x", Mode::SinglePlayer, vec![]);
        assert!(
            get(&sp.env, "LARP_DATA_DIR").is_none() && get(&sp.defaults, "LARP_DATA_DIR").is_none()
        );
    }

    #[test]
    fn cross_vendor_notes() {
        let card = |vendor_id, device_id| AdapterInfo {
            name: "x".into(),
            vendor_id,
            device_id,
            dedicated_vram: 16 << 30,
            software: false,
            driver_version: None,
            caps: Some(Caps {
                mesh_shader_tier: 10,
                raytracing_tier: 11,
                shader_model: 0x66,
            }),
        };
        // An RX 9000 card needs no note of its own any more.
        assert!(compatibility_notes(LayerId::Amd, &card(0x1002, 0x7550)).is_empty());
        assert!(compatibility_notes(LayerId::Amd, &card(0x1002, 0x73bf)).is_empty());
        assert_eq!(
            compatibility_notes(LayerId::Nvidia, &card(0x1002, 0x73bf)).len(),
            1
        );
    }
}
