//! Loads the built `americanm_client.dll` the way larp does (LoadLibrary
//! from a mods folder), with a stand-in for larp's mapped title, and checks
//! it joins a real server and fetches resources. Everything but the game.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::core::HSTRING;

const KNOWN_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The newest `americanm_client.dll` under this profile's folder (cargo's
/// layout differs between versions: `<profile>\` or
/// `<profile>\build\am-client-dll\<hash>\out\`).
fn built_dll() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let profile = exe
        .ancestors()
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n == "debug" || n == "release")
        })
        .unwrap()
        .to_owned();
    let mut found = vec![profile.join("americanm_client.dll")];
    if let Ok(dirs) = std::fs::read_dir(profile.join("build").join("am-client-dll")) {
        found.extend(
            dirs.flatten()
                .map(|d| d.path().join("out").join("americanm_client.dll")),
        );
    }
    found
        .into_iter()
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .expect("americanm_client.dll not built")
}

fn load(path: &Path) {
    // SAFETY: loading a DLL by path; its DllMain only starts a thread.
    unsafe { LoadLibraryW(&HSTRING::from(path.as_os_str())) }.unwrap();
}

#[test]
fn client_dll_joins_a_server_from_inside_a_host_process() {
    let dll = built_dll();
    assert!(dll.is_file(), "{} not built", dll.display());

    let srv_dir = tempfile::tempdir().unwrap();
    let res = srv_dir.path().join("resources/hud");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(
        res.join("resource.toml"),
        "[client]\nscripts=[\"client.lua\"]\n",
    )
    .unwrap();
    std::fs::write(res.join("client.lua"), "-- hud\n").unwrap();
    let cfg = am_server::ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["hud".into()],
        ..Default::default()
    };
    let server = am_server::start(cfg, srv_dir.path()).unwrap();

    let home = tempfile::tempdir().unwrap();
    // SAFETY: set before any other thread of this test process reads them.
    unsafe {
        std::env::set_var("AMERICANM_SESSION", "1");
        std::env::set_var("AMERICANM_HOME", home.path());
        std::env::set_var("AMERICANM_GAME_BUILD", KNOWN_BUILD);
        std::env::set_var("AMERICANM_SERVER", server.addr.to_string());
        std::env::set_var("AMERICANM_NAME", "DllClient");
    }

    // The mods folder copy, as the launcher deploys it.
    let mods = tempfile::tempdir().unwrap();
    let deployed = mods.path().join("americanm_client.dll");
    std::fs::copy(&dll, &deployed).unwrap();
    load(&deployed);

    // larp maps the title a little later.
    std::thread::sleep(Duration::from_millis(500));
    let fake_title = mods
        .path()
        .join(format!("larp-image-{}.dll", &KNOWN_BUILD[..16]));
    std::fs::copy(r"C:\Windows\System32\version.dll", &fake_title).unwrap();
    load(&fake_title);

    let log = home.path().join("logs/client.log");
    let until = Instant::now() + Duration::from_secs(15);
    let text = loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("resources ready") || Instant::now() > until {
            break text;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        text.contains("title mapped: larp-image-b99f876b74d4a77f.dll"),
        "{text}"
    );
    assert!(
        text.contains("joined AmericanM server as player 1"),
        "{text}"
    );
    assert!(
        text.contains("1 resources ready (1 files downloaded)"),
        "{text}"
    );
    // The stand-in title has no player record: reads fail safely and
    // nothing is sent, but the process carries on.
    assert!(text.contains("position sync on"), "{text}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !std::fs::read_to_string(&log)
            .unwrap()
            .contains("player found")
    );
    server.shutdown();
}
