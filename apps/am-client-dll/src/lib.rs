//! The AmericanM client inside the game process.
//!
//! larp loads every DLL in its `mods\` folder into its own process before
//! the title starts (`apps/larp/src/mods.rs` in both larp variants). This
//! DLL does nothing unless the AmericanM launcher started the game
//! (`AMERICANM_SESSION=1`), so it is harmless in a shared mods folder.
//!
//! What it does today:
//! 1. waits for larp to map the title (`larp-image-<hash>.dll`) and logs
//!    where, refusing to go further on a build AmericanM does not know;
//! 2. joins the server given by the launcher and downloads its resources.
//!
//! What it does not do yet, because it needs the game reverse-engineered
//! first (docs/02-feasibility.md): read the player's position, start the
//! sandbox instead of the story, spawn other players, run client scripts.
//! Until then it sends no state at all rather than invented state.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(windows)]
mod probe;

/// larp's file name for its prepared copy of the title
/// (`larp_loader::PreparedImage::file_name`).
pub fn title_module_name(exe_blake3: &str) -> String {
    format!("larp-image-{}.dll", &exe_blake3[..16.min(exe_blake3.len())])
}

/// The base address of a loaded module, once it appears.
#[cfg(windows)]
pub fn wait_for_module(name: &str, timeout: Duration) -> Option<usize> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::core::HSTRING;
    let wide = HSTRING::from(name);
    let until = Instant::now() + timeout;
    loop {
        // SAFETY: a valid, NUL-terminated name; no reference is taken.
        if let Ok(h) = unsafe { GetModuleHandleW(&wide) } {
            return Some(h.0 as usize);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

struct Log(Option<std::fs::File>);

impl Log {
    fn open() -> Self {
        let dir = std::env::var_os("AMERICANM_HOME").map(|h| PathBuf::from(h).join("logs"));
        Self(dir.and_then(|d| {
            std::fs::create_dir_all(&d).ok()?;
            std::fs::File::create(d.join("client.log")).ok()
        }))
    }
    fn line(&mut self, text: &str) {
        if let Some(f) = &mut self.0 {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = writeln!(f, "{t} {text}");
            let _ = f.flush();
        }
    }
}

/// The client's whole life, on its own thread.
pub fn run() {
    let mut log = Log::open();
    log.line(&format!("AmericanM client {} loaded", am_shared::VERSION));
    let Some(build) = std::env::var("AMERICANM_GAME_BUILD").ok() else {
        log.line("no AMERICANM_GAME_BUILD from the launcher; stopping");
        return;
    };
    if am_game::identify(&build).is_none() {
        log.line("unknown game build: in-game features stay off");
        return;
    }
    let module = title_module_name(&build);
    #[cfg(windows)]
    match wait_for_module(&module, Duration::from_secs(300)) {
        Some(base) => log.line(&format!("title mapped: {module} at {base:#x}")),
        None => {
            log.line(&format!("{module} never appeared; stopping"));
            return;
        }
    }
    #[cfg(windows)]
    if std::env::var_os("AMERICANM_PROBE").is_some_and(|v| v == "1") {
        match (
            am_memscan::module_range(Some(&module)),
            std::env::var_os("AMERICANM_HOME"),
        ) {
            (Some(image), Some(home)) => {
                log.line(
                    "probe mode on: Ctrl+Shift+F1..F5 in the game window (see logs/probe.log)",
                );
                let home = PathBuf::from(home);
                let _ = std::thread::Builder::new()
                    .name("americanm-probe".into())
                    .spawn(move || probe::run(&home, image));
            }
            _ => log.line("probe mode asked for, but the title image or AMERICANM_HOME is missing"),
        }
    }
    let Some(server) = std::env::var("AMERICANM_SERVER").ok() else {
        log.line("no server given; sandbox without a connection");
        return;
    };
    if let Err(e) = session(&server, &mut log) {
        log.line(&format!("session ended: {e}"));
    }
}

fn session(server: &str, log: &mut Log) -> Result<(), Box<dyn std::error::Error>> {
    let home = PathBuf::from(std::env::var_os("AMERICANM_HOME").ok_or("no AMERICANM_HOME")?);
    let paths = am_shared::Paths::at(home);
    let addr: std::net::SocketAddr = server.parse()?;
    let identity = am_net::identity::Identity::load_or_create(&paths.identity_file())?;
    let mut known = am_net::known::KnownServers::load(&paths.known_servers_file())?;
    let name = std::env::var("AMERICANM_NAME").unwrap_or_else(|_| "Player".into());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let pinned = known.get(server);
        let mut s = am_client_core::join(
            &am_client_core::JoinOptions {
                addr,
                name,
                password: std::env::var("AMERICANM_PASSWORD").ok(),
                game_build: std::env::var("AMERICANM_GAME_BUILD").ok(),
                pinned,
            },
            &identity,
        )
        .await?;
        if s.connected.first_contact {
            known.pin(server, &s.connected.fingerprint)?;
        }
        log.line(&format!("joined {} as player {}", s.info.name, s.player_id));
        let n = s.sync_resources(&paths.resource_cache()).await?;
        log.line(&format!(
            "{} resources ready ({n} files downloaded)",
            s.resources.len()
        ));
        log.line("position sync is off: reading the game's player state is not implemented yet");
        while let Some(msg) = s.next().await? {
            log.line(&format!("{msg:?}"));
            if matches!(msg, am_protocol::ServerMsg::Kicked { .. }) {
                break;
            }
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    })
}

#[cfg(windows)]
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
extern "system" fn DllMain(
    _module: *mut core::ffi::c_void,
    reason: u32,
    _reserved: *mut core::ffi::c_void,
) -> i32 {
    use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
    // Only a thread start under the loader lock; the thread itself runs
    // once loading has finished.
    if reason == DLL_PROCESS_ATTACH
        && std::env::var_os("AMERICANM_SESSION").is_some_and(|v| v == "1")
    {
        let _ = std::thread::Builder::new()
            .name("americanm".into())
            .spawn(run);
    }
    1
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn module_name_matches_larp() {
        assert_eq!(
            title_module_name("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93"),
            "larp-image-b99f876b74d4a77f.dll"
        );
    }

    /// Stands in for larp's mapped title: a system DLL copied under the
    /// name larp would give it, then loaded.
    #[test]
    fn finds_the_title_once_mapped() {
        use windows::Win32::System::LibraryLoader::LoadLibraryW;
        let name = "larp-image-00112233aabbccdd.dll";
        assert!(wait_for_module(name, Duration::from_millis(10)).is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::copy(r"C:\Windows\System32\version.dll", &path).unwrap();
        // SAFETY: loading a copy of a system DLL.
        unsafe { LoadLibraryW(&windows::core::HSTRING::from(path.as_os_str())) }.unwrap();
        assert!(wait_for_module(name, Duration::from_secs(1)).is_some());
    }
}
