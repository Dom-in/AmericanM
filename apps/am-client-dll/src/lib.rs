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
//! 2. joins the server given by the launcher and downloads its resources;
//! 3. on a build with a known layout ([`player`]), reads the local player's
//!    position 20 times a second and sends it as state datagrams.
//!
//! What it does not do yet, because it needs more of the game
//! reverse-engineered (docs/02-feasibility.md): start the sandbox instead
//! of the story, spawn other players, run client scripts.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use am_client_script::GameView;
use am_protocol::{ClientMsg, ServerMsg};
use scripts::Effect;

#[cfg(windows)]
mod action;
#[cfg(windows)]
mod anim;
#[cfg(windows)]
mod blips;
#[cfg(windows)]
pub mod boot;
#[cfg(windows)]
mod camera;
pub mod car;
#[cfg(windows)]
mod console;
mod crash;
#[cfg_attr(not(windows), allow(dead_code))]
mod death;
#[cfg(windows)]
mod debug;
#[cfg(windows)]
mod frontend;
pub mod game_state;
#[cfg(windows)]
mod health;
#[cfg(windows)]
pub mod hook;
#[cfg(windows)]
mod horn_find;
#[cfg(windows)]
mod hud;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
pub mod input;
#[cfg_attr(not(windows), allow(dead_code))]
mod interp;
#[cfg(windows)]
mod language;
#[cfg(windows)]
mod loading;
#[cfg(windows)]
mod map;
#[cfg_attr(not(windows), allow(dead_code))]
mod map_mouse;
#[cfg(windows)]
mod mapbar;
#[cfg(windows)]
mod mapcat;
#[cfg(windows)]
mod minimap;
#[cfg(windows)]
mod natives;
#[cfg(windows)]
mod npc;
#[cfg(windows)]
mod objects;
#[cfg(windows)]
mod pausemouse;
#[cfg(windows)]
mod peds;
pub mod player;
mod players;
#[cfg(windows)]
mod pmhook;
#[cfg(windows)]
mod popups;
#[cfg_attr(not(windows), allow(dead_code))]
mod postfx;
#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod remote;
mod screens;
pub mod scripts;
#[cfg(windows)]
mod settings;
mod text;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod vehicles;
#[cfg(windows)]
mod voice;
mod world;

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
        std::thread::sleep(Duration::from_millis(2));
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
    fn try_clone(&self) -> Self {
        Self(self.0.as_ref().and_then(|f| f.try_clone().ok()))
    }
    fn line(&mut self, text: &str) {
        if let Some(f) = &mut self.0 {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = writeln!(f, "{t} {text}");
            let _ = f.flush();
        }
        #[cfg(windows)]
        console::push(console::Kind::Log, text);
    }
}

/// Logs the session's boot as it goes: state changes, what [`boot`] did,
/// and (a reverse-engineering aid) changes of the 8-byte globals listed in
/// `AMERICANM_BOOT_WATCH` as hex RVAs, for ten minutes.
#[cfg(windows)]
fn boot_watch(log: &mut Log, image: usize) {
    use am_memscan::Memory;
    let watch: Vec<usize> = std::env::var("AMERICANM_BOOT_WATCH")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        .collect();
    let mut seen: Vec<Option<u64>> = vec![None; watch.len()];
    let t0 = Instant::now();
    let mut last = (u32::MAX, u32::MAX, false, false);
    let mut paired = 0;
    let mut spawns = 0;
    let mut moves = 0;
    let mut spied = None;
    let mut load_seen = false;
    let mut load_last = u32::MAX;
    // Ten minutes, and on until the world is ready: a first start that
    // builds a layer's shader cache can take longer, and the session waits
    // for the ready this loop sees.
    while t0.elapsed() < Duration::from_secs(600) || !loading::is_ready() {
        let (session, run) = boot::states();
        let (signal, started, ticks) = boot::status();
        let now = (session, run, signal, started);
        if now != last {
            log.line(&format!(
                "boot {:.1} s: session state {session}, run state {run}, UI signal {signal}, world running {started} ({ticks} ticks)",
                t0.elapsed().as_secs_f32()
            ));
            if let Some(text) = boot_step(session, run, started) {
                loading::step(if started { "world" } else { "session" }, text);
            }
            last = now;
        }
        if boot::spied_caller() != spied {
            spied = boot::spied_caller();
            if let Some(at) = spied {
                log.line(&format!(
                    "boot {:.1} s: spied function called from {at:#x}",
                    t0.elapsed().as_secs_f32()
                ));
            }
        }
        if boot::script_moves() != moves {
            moves = boot::script_moves();
            log.line(&format!(
                "boot {:.1} s: player moved by a resource ({moves} times)",
                t0.elapsed().as_secs_f32()
            ));
        }
        if boot::spawns().0 != spawns {
            let (n, off, [x, y, z]) = boot::spawns();
            spawns = n;
            log.line(&format!(
                "boot {:.1} s: player put at the spawn ({n} times; it was {off:.1} m away, at ({x:.1}, {y:.1}, {z:.1}))",
                t0.elapsed().as_secs_f32()
            ));
        }
        if let Some([x, y, z]) = boot::take_pinned() {
            log.line(&format!(
                "boot {:.1} s: the title keeps the player at ({x:.1}, {y:.1}, {z:.1}), off the resource's spot: they stay there",
                t0.elapsed().as_secs_f32()
            ));
        }
        if boot::pads_paired() != paired {
            paired = boot::pads_paired();
            log.line(&format!(
                "boot {:.1} s: pad paired with the player ({paired} so far)",
                t0.elapsed().as_secs_f32()
            ));
        }
        let load = boot::load_screen();
        if load != load_last {
            log.line(&format!(
                "boot {:.1} s: game loading screen type {load}",
                t0.elapsed().as_secs_f32()
            ));
            load_last = load;
            load_seen |= load != 0;
        }
        if started && load_seen && load == 0 {
            loading::world_ready();
        }
        for (hash, allowed) in boot::take_script_requests() {
            log.line(&format!(
                "boot {:.1} s: script {hash:#010x} {}",
                t0.elapsed().as_secs_f32(),
                if allowed { "started" } else { "blocked" }
            ));
        }
        for (rva, old) in watch.iter().zip(seen.iter_mut()) {
            let mut b = [0u8; 8];
            let v = am_memscan::SelfProcess
                .read(image + rva, &mut b)
                .then(|| u64::from_le_bytes(b));
            if v != *old {
                log.line(&format!(
                    "boot {:.1} s: [{rva:#x}] = {}",
                    t0.elapsed().as_secs_f32(),
                    v.map_or("unreadable".into(), |v| format!("{v:#x}"))
                ));
                *old = v;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Reverse-engineering aid (`AMERICANM_HUD_DUMP=1`): every HUD component and
/// its state to `logs/hud.txt`, named where a string in the title's image
/// hashes to it; written every 20 s so states can be compared.
#[cfg(windows)]
fn hud_dump(home: PathBuf, base: usize) {
    use am_memscan::Memory;
    use std::collections::HashMap;
    use std::io::Write;
    let mem = am_memscan::SelfProcess;
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut scanned = false;
    let mut last: HashMap<u32, (u32, u8, u16)> = HashMap::new();
    let t0 = Instant::now();
    let mut changes = std::fs::File::create(home.join("logs").join("hud-changes.txt")).ok();
    for round in 0.. {
        std::thread::sleep(Duration::from_secs(2));
        let comps = game_state::hud_components(&mem, base);
        if comps.is_empty() {
            continue;
        }
        if !scanned {
            scanned = true;
            let wanted: std::collections::HashSet<u32> = comps.iter().map(|c| c.hash).collect();
            let mut pe = [0u8; 0x400];
            let size = mem
                .read(base, &mut pe)
                .then(|| u32::from_le_bytes(pe[0x3c..0x40].try_into().unwrap()) as usize)
                .filter(|&nt| nt + 0x54 <= pe.len())
                .map_or(0, |nt| {
                    u32::from_le_bytes(pe[nt + 0x50..nt + 0x54].try_into().unwrap())
                });
            let mut chunk = vec![0u8; 1 << 20];
            let mut at = 0usize;
            while at < size as usize {
                let n = chunk.len().min(size as usize - at);
                if mem.read(base + at, &mut chunk[..n]) {
                    let ident = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
                    let mut start = None;
                    for (i, &b) in chunk[..n].iter().enumerate() {
                        match (ident(b), start) {
                            (true, None) => start = Some(i),
                            (false, Some(s)) => {
                                if (3..=48).contains(&(i - s)) {
                                    let w = std::str::from_utf8(&chunk[s..i]).unwrap_or("");
                                    let h = world::joaat(w);
                                    if wanted.contains(&h) {
                                        names.entry(h).or_insert_with(|| w.to_owned());
                                    }
                                }
                                start = None;
                            }
                            _ => {}
                        }
                    }
                }
                at += n;
            }
        }
        // What changed since the last look, timed.
        if let Some(cf) = changes.as_mut() {
            for c in &comps {
                let now = (c.flags, c.state, c.word);
                if last.insert(c.hash, now) != Some(now) {
                    let _ = writeln!(
                        cf,
                        "{:.0}\t{:08x}\t{}\t{:#x}\t{}\t{}",
                        t0.elapsed().as_secs_f32(),
                        c.hash,
                        names.get(&c.hash).map_or("?", String::as_str),
                        c.flags,
                        c.state,
                        c.word
                    );
                }
            }
        }
        let Ok(mut f) = std::fs::File::create(home.join("logs").join("hud.txt")) else {
            return;
        };
        let _ = writeln!(
            f,
            "round {round}: {} components (hash name std flags state word)",
            comps.len()
        );
        for c in &comps {
            let _ = writeln!(
                f,
                "{:08x}\t{}\t{}\t{:#x}\t{}\t{}",
                c.hash,
                names.get(&c.hash).map_or("?", String::as_str),
                c.standard,
                c.flags,
                c.state,
                c.word
            );
        }
    }
}

/// Reverse-engineering aid (`AMERICANM_NATIVE_CALL`, see
/// [`natives::parse_calls`]): our own native calls, made on a script thread
/// 20 s after the world is ready, each result logged.
#[cfg(windows)]
fn native_experiment(base: usize, build: &str, spec: &str, log: &mut Log) {
    let calls = natives::parse_calls(spec);
    if calls.is_empty() {
        log.line("native call experiment: nothing to call (bad AMERICANM_NATIVE_CALL)");
        return;
    }
    while !loading::is_ready() {
        std::thread::sleep(Duration::from_millis(500));
    }
    std::thread::sleep(Duration::from_secs(20));
    let pos = player::layout_for(build)
        .and_then(|l| player::read(&am_memscan::SelfProcess, base, &l))
        .map_or([0.0; 3], |r| r.pos);
    log.line(&format!(
        "native call experiment at ({:.1}, {:.1}, {:.1})",
        pos[0], pos[1], pos[2]
    ));
    // Which models are what: the first argument of a create is often one.
    let census = remote::model_census(base);
    let mut by_type = [0usize; 8];
    for (_, t, _) in &census {
        by_type[usize::from(*t)] += 1;
    }
    let vehicles: Vec<String> = census
        .iter()
        .filter(|(_, t, _)| *t == remote::MODEL_TYPE_VEHICLE)
        .map(|(h, _, _)| format!("{h:08x}"))
        .collect();
    log.line(&format!(
        "models: {} by type {by_type:?}; vehicles: {}",
        census.len(),
        vehicles.join(" ")
    ));
    for (_, args) in &calls {
        if let Some(natives::Arg::Raw(h)) = args.first()
            && let Some((_, t, i)) = census.iter().find(|(n, _, _)| u64::from(*n) == *h)
        {
            log.line(&format!("model {h:#x}: type {t}, index {i}"));
        }
    }
    for (rva, args) in calls {
        // RVA 0: a pause (milliseconds), e.g. while a model loads.
        if rva == 0 {
            let ms = match args.first() {
                Some(natives::Arg::Raw(v)) => *v,
                _ => 1000,
            };
            std::thread::sleep(Duration::from_millis(ms));
            continue;
        }
        // RVA 1: move the player to (x, y, z) (floats).
        if rva == 1 {
            let p = natives::slots(&args, pos);
            let f = |i: usize| p.get(i).map_or(0.0, |v| f32::from_bits(*v as u32));
            boot::request_teleport([f(0), f(1), f(2)]);
            log.line(&format!(
                "experiment: teleport to ({}, {}, {})",
                f(0),
                f(1),
                f(2)
            ));
            continue;
        }
        // RVA 2: (buffer, word, value) sets a word of one of our buffers,
        // for natives that read a struct behind a pointer argument.
        if rva == 2 {
            let p = natives::slots(&args, pos);
            if let [b, w, v, ..] = p[..] {
                natives::set_buf_word(b as usize, w as usize, v);
            }
            continue;
        }
        let slots = natives::slots(&args, pos);
        match natives::call(rva, &slots) {
            Some(r) => log.line(&format!(
                "native {rva:#x}({}) -> {:#x} {:#x}; buf0 {:x?}; buf1 {:x?}",
                slots
                    .iter()
                    .map(|s| format!("{s:#x}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                r[0],
                r[1],
                natives::buf_words(0, 6),
                natives::buf_words(1, 6)
            )),
            None => log.line(&format!("native {rva:#x}: no script ran it within 2 s")),
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// `AMERICANM_INPUT_TRACE=1`: ten times a second, the situation, the pad
/// buttons the title got (keys included), the actions held and where the
/// player is, to see what a button does in game (a jump lifts z, a sprint
/// covers more ground).
#[cfg(windows)]
fn input_trace(log: &mut Log, base: usize) {
    let t0 = std::time::Instant::now();
    loop {
        let pos = player::read(&am_memscan::SelfProcess, base, &player::B99F876B)
            .map_or("-".to_owned(), |r| {
                format!("{:.2} {:.2} {:.2}", r.pos[0], r.pos[1], r.pos[2])
            });
        log.line(&format!(
            "input t={} {:?} pad={:#06x} keys={:?} pos={pos}",
            t0.elapsed().as_millis(),
            input::context(),
            input::last_buttons(),
            input::pressed(),
        ));
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `AMERICANM_KEY_SCRIPT=<file>` (for runs nobody plays: nothing can type
/// into the game then): once the player has been in the world for 3 s,
/// holds the script's keys and pad buttons at their times. A key goes
/// through the bindings like a real one.
#[cfg(windows)]
fn play_key_script(log: &mut Log, base: usize, steps: Vec<input::ScriptStep>) {
    let mut in_world = None;
    loop {
        let here = player::read(&am_memscan::SelfProcess, base, &player::B99F876B).is_some()
            && input::context() != input::Context::Menu;
        match (here, in_world) {
            (false, _) => in_world = None,
            (true, None) => in_world = Some(std::time::Instant::now()),
            (true, Some(t)) if t.elapsed() >= Duration::from_secs(3) => break,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    log.line("key script: the player is in the world, starting");
    let t0 = std::time::Instant::now();
    for s in steps {
        let at = Duration::from_secs_f32(s.at.max(0.0));
        if let Some(wait) = at.checked_sub(t0.elapsed()) {
            std::thread::sleep(wait);
        }
        log.line(&format!("key script: {:?} for {} ms", s.what, s.ms));
        input::hold_scripted(s.what, s.ms);
    }
}

/// Our keyboard controls: bindings from `keybinds.txt` (written with every
/// action commented out when missing or unchanged), the pad hook, and the horn finder
/// when asked for.
#[cfg(windows)]
fn install_input(log: &mut Log, base: usize) {
    let home = std::env::var_os("AMERICANM_HOME").map(PathBuf::from);
    if let Some(home) = &home {
        let file = home.join("keybinds.txt");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        // Missing, or nothing changed in it: the current defaults, so the
        // comments list the keys that are really in use.
        if !input::has_bindings(&text) && text != input::reference() {
            let _ = std::fs::write(&file, input::reference());
        }
        for p in input::load_bindings(&text) {
            log.line(&format!("keybinds.txt {p}"));
        }
    }
    match input::install(base) {
        Ok(()) => {
            log.line("keyboard controls on (keybinds.txt)");
            let mut l = log.try_clone();
            let _ = std::thread::Builder::new()
                .name("americanm-input-log".into())
                .spawn(move || {
                    // Proof the hook is live: pad readings pass through it.
                    std::thread::sleep(Duration::from_secs(30));
                    l.line(&format!("pad readings so far: {}", input::readings()));
                });
            let _ = std::thread::Builder::new()
                .name("americanm-input".into())
                .spawn(move || input::track(base));
            if let Some(path) = std::env::var_os("AMERICANM_KEY_SCRIPT") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                match input::parse_key_script(&text) {
                    Ok(steps) => {
                        log.line(&format!("key script: {} steps", steps.len()));
                        let mut l = log.try_clone();
                        let _ = std::thread::Builder::new()
                            .name("americanm-key-script".into())
                            .spawn(move || play_key_script(&mut l, base, steps));
                    }
                    Err(e) => log.line(&format!("key script refused: {e}")),
                }
            }
            if std::env::var_os("AMERICANM_INPUT_TRACE").is_some_and(|v| v == "1") {
                log.line("input trace on (AMERICANM_INPUT_TRACE)");
                let mut l = log.try_clone();
                let _ = std::thread::Builder::new()
                    .name("americanm-input-trace".into())
                    .spawn(move || input_trace(&mut l, base));
            }
        }
        Err(e) => log.line(&format!("keyboard controls off: {e}")),
    }
    if let Some(home) = home.clone()
        && std::env::var_os("AMERICANM_HUD_DUMP").is_some_and(|v| v == "1")
    {
        log.line("HUD dump on (logs/hud.txt every 20 s)");
        let _ = std::thread::Builder::new()
            .name("americanm-hud-dump".into())
            .spawn(move || hud_dump(home, base));
    }
    // The game's pause menu with the map and settings entries only
    // (AMERICANM_PAUSE_MENU_AS_GAME=1 keeps all of the game's entries), the
    // map without its place categories and story tabs
    // (AMERICANM_MAP_AS_GAME=1 keeps them).
    let as_game = |name: &str| std::env::var_os(name).is_some_and(|v| v == "1");
    let menu = !as_game("AMERICANM_PAUSE_MENU_AS_GAME");
    let map_only = !as_game("AMERICANM_MAP_AS_GAME");
    // Also hides the game's death screen until a script wants it.
    match pmhook::install(base, menu, map_only) {
        Ok(n) => log.line(&format!(
            "game screens trimmed: pause menu {menu}, map only {map_only}, no death screen ({n} calls watched)"
        )),
        Err(e) => log.line(&format!("game screens as they are: {e}")),
    }
    // The map's category bar with the personal category only
    // (AMERICANM_MAP_PERSONAL=0 hides the whole bar, as before).
    if map_only && std::env::var_os("AMERICANM_MAP_PERSONAL").is_none_or(|v| v != "0") {
        mapbar::set_on(true);
        log.line("map: category bar with the personal category only");
        if mapbar::init_trace() {
            log.line("map: row trace on (once, after the first selection)");
        }
    }
    // A read-only look at the map's category bar (#98); off by default.
    if mapcat::init() {
        let mut l = log.try_clone();
        let _ = std::thread::Builder::new()
            .name("americanm-map-categories".into())
            .spawn(move || mapcat::run(base, move |s| l.line(&s)));
    }
    // The settings without the account tab.
    match settings::install(base) {
        Ok(()) => {
            log.line("settings: no account tab; AmericanM's tabs added");
            let mut l = log.try_clone();
            let _ = std::thread::Builder::new()
                .name("americanm-settings-voice".into())
                .spawn(move || settings::voice_page::run(move |s| l.line(&s)));
            let mut b = log.try_clone();
            let _ = std::thread::Builder::new()
                .name("americanm-settings-binds".into())
                .spawn(move || settings::binds_page::run(move |s| b.line(&s)));
        }
        Err(e) => log.line(&format!("settings as they are: {e}")),
    }
    if let Some(home) = home.clone()
        && std::env::var_os("AMERICANM_PAD_TAPS").is_some_and(|v| v == "1")
    {
        log.line("pad taps on (pad-taps.txt)");
        let _ = std::thread::Builder::new()
            .name("americanm-pad-taps".into())
            .spawn(move || input::tap_file_loop(home));
    }
    if let Some(home) = home
        && std::env::var_os("AMERICANM_HORN_FIND").is_some_and(|v| v == "1")
    {
        log.line("horn finder on: drive and honk with H a few times (logs/horn-find.txt)");
        let _ = std::thread::Builder::new()
            .name("americanm-horn-find".into())
            .spawn(move || horn_find::run(&home, base));
    }
}

/// Writes the recorded native calls to logs/natives.log, one per line:
/// seconds, hash, handler RVA, argument count, arguments (hex).
#[cfg(windows)]
fn native_log() {
    use std::collections::HashMap;
    use std::io::Write;
    let Some(home) = std::env::var_os("AMERICANM_HOME") else {
        return;
    };
    let Ok(mut f) = std::fs::File::create(PathBuf::from(home).join("logs").join("natives.log"))
    else {
        return;
    };
    let t0 = Instant::now();
    let mut hashes: HashMap<usize, Option<u64>> = HashMap::new();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let calls = natives::take();
        let t = t0.elapsed().as_secs_f32();
        for c in calls {
            let h = *hashes
                .entry(c.handler)
                .or_insert_with(|| natives::hash_at(c.handler));
            let args: Vec<String> = c.args.iter().map(|a| format!("{a:x}")).collect();
            let _ = writeln!(
                f,
                "{t:.1}	{}	{:#x}	{}	{}",
                h.map_or("?".into(), |h| format!("{h:016x}")),
                c.handler,
                c.argc,
                args.join(" ")
            );
            if let Some(r) = c.ret {
                let _ = writeln!(f, "\t-> {r:x}");
            }
            for (i, b) in &c.derefs {
                for (row, chunk) in b.chunks(16).enumerate() {
                    let hex: Vec<String> = chunk.iter().map(|x| format!("{x:02x}")).collect();
                    let _ = writeln!(f, "\t*{i}+{:02x}: {}", row * 16, hex.join(" "));
                }
            }
        }
    }
}

/// What the loading screen says for a boot state, if anything.
#[cfg(windows)]
fn boot_step(session: u32, run: u32, started: bool) -> Option<&'static str> {
    Some(match (session, run, started) {
        (_, _, true) => "Loading the world",
        (1, _, _) => "Starting the game session",
        (3, _, _) => "Signing in the local profile",
        (6, _, _) => "Loading the profile",
        (13, _, _) => "Running the game's startup checks",
        (0, 1, _) => "Preparing the world",
        _ => return None,
    })
}

/// The client's whole life, on its own thread.
pub fn run() {
    let mut log = Log::open();
    log.line(&format!("AmericanM client {} loaded", am_shared::VERSION));
    if let Some(home) = std::env::var_os("AMERICANM_HOME") {
        crash::install(PathBuf::from(home).join("logs"));
    }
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
    let image = match wait_for_module(&module, Duration::from_secs(300)) {
        Some(base) => {
            log.line(&format!("title mapped: {module} at {base:#x}"));
            if boot::supported(&build)
                && std::env::var_os("AMERICANM_BOOT_SCREENS").is_none_or(|v| v != "1")
            {
                // With a menu the world waits for a connect (AMERICANM_HOME:
                // the menu's files; without it nothing would release it).
                if std::env::var_os("AMERICANM_HOME").is_some()
                    && std::env::var_os("AMERICANM_WORLD_AT_START").is_none_or(|v| v != "1")
                {
                    boot::hold();
                }
                match boot::install(base) {
                    Ok(()) => {
                        log.line("boot screens off: the world starts directly");
                        remote::install(base);
                        log.line(&vehicles::install(base));
                        install_input(&mut log, base);
                        let mut notes_log = log.try_clone();
                        let _ = std::thread::Builder::new()
                            .name("americanm-remote-log".into())
                            .spawn(move || {
                                loop {
                                    for n in remote::take_notes() {
                                        notes_log.line(&format!("remote: {n}"));
                                    }
                                    for n in vehicles::take_notes() {
                                        notes_log.line(&format!("vehicles: {n}"));
                                    }
                                    for n in action::take_notes() {
                                        notes_log.line(&format!("action: {n}"));
                                    }
                                    for n in objects::take_notes() {
                                        notes_log.line(&format!("objects: {n}"));
                                    }
                                    for n in peds::take_notes() {
                                        notes_log.line(&format!("peds: {n}"));
                                    }
                                    for n in blips::take_notes() {
                                        notes_log.line(&format!("blips: {n}"));
                                    }
                                    for n in world::take_notes() {
                                        notes_log.line(&format!("world: {n}"));
                                    }
                                    for n in postfx::take_notes() {
                                        notes_log.line(&format!("screen effects: {n}"));
                                    }
                                    for n in debug::take_notes() {
                                        notes_log.line(&format!("debug menu: {n}"));
                                    }
                                    for n in frontend::take_notes() {
                                        notes_log.line(&format!("main menu: {n}"));
                                    }
                                    for n in language::take_notes() {
                                        notes_log.line(&format!("language: {n}"));
                                    }
                                    for n in mapbar::take_notes() {
                                        notes_log.line(&format!("map: {n}"));
                                    }
                                    if let Some(n) = minimap::take_note() {
                                        notes_log.line(&format!("minimap: {n}"));
                                    }
                                    for n in hud::take_notes() {
                                        notes_log.line(&format!("hud: {n}"));
                                    }
                                    for n in input::take_notes() {
                                        notes_log.line(&format!("map mouse: {n}"));
                                    }
                                    std::thread::sleep(Duration::from_millis(500));
                                }
                            });
                        let log_mode = std::env::var("AMERICANM_NATIVE_LOG").unwrap_or_default();
                        let firsts_only = log_mode == "new";
                        let record = log_mode == "1" || firsts_only;
                        let force = std::env::var("AMERICANM_NATIVE_FORCE")
                            .map(|s| natives::parse_force(&s))
                            .unwrap_or_default();
                        let skip: Vec<usize> = std::env::var("AMERICANM_NATIVE_SKIP")
                            .map(|s| {
                                s.split(',')
                                    .filter_map(|r| {
                                        let r = r.trim();
                                        usize::from_str_radix(r.strip_prefix("0x").unwrap_or(r), 16)
                                            .ok()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let watch: Vec<usize> = std::env::var("AMERICANM_NATIVE_WATCH")
                            .map(|s| {
                                s.split(',')
                                    .filter_map(|r| {
                                        let r = r.trim();
                                        usize::from_str_radix(r.strip_prefix("0x").unwrap_or(r), 16)
                                            .ok()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let by_arg: std::collections::HashSet<u32> =
                            std::env::var("AMERICANM_NATIVE_ARGS")
                                .map(|s| {
                                    s.split(',')
                                        .filter_map(|r| {
                                            let r = r.trim();
                                            u32::from_str_radix(
                                                r.strip_prefix("0x").unwrap_or(r),
                                                16,
                                            )
                                            .ok()
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                        let watching = !watch.is_empty() || !by_arg.is_empty();
                        if !by_arg.is_empty() {
                            log.line(&format!(
                                "native experiment: calls with {} given arguments",
                                by_arg.len()
                            ));
                            let _ = natives::ARGS.set(by_arg);
                        }
                        if !watch.is_empty() {
                            log.line(&format!("native experiment: watching {watch:x?}"));
                            let _ = natives::WATCH.set(watch);
                        }
                        if !skip.is_empty() {
                            log.line(&format!(
                                "native experiment: {} handlers skipped",
                                skip.len()
                            ));
                            let _ = natives::SKIP.set(skip);
                        }
                        // Always in: it is also how our own native calls run on a
                        // script thread.
                        {
                            let n = force.len();
                            match natives::install(base, record, firsts_only, force) {
                                Ok(()) => {
                                    if n > 0 {
                                        log.line(&format!(
                                            "native experiment: {n} first arguments forced"
                                        ));
                                    }
                                    // No story messages and hints either
                                    // (AMERICANM_GAME_POPUPS=1 keeps them).
                                    if std::env::var_os("AMERICANM_GAME_POPUPS")
                                        .is_none_or(|v| v != "1")
                                    {
                                        log.line(&popups::off());
                                    }
                                    // A sandbox shows the whole map, not the
                                    // story's explored part
                                    // (AMERICANM_MAP_AS_GAME=1 keeps the game's).
                                    if std::env::var_os("AMERICANM_MAP_AS_GAME")
                                        .is_none_or(|v| v != "1")
                                    {
                                        let mut l = log.try_clone();
                                        let _ = std::thread::Builder::new()
                                            .name("americanm-map".into())
                                            .spawn(move || {
                                                while !loading::is_ready() {
                                                    std::thread::sleep(Duration::from_millis(500));
                                                }
                                                std::thread::sleep(Duration::from_secs(3));
                                                map::keep_open(base, |s| l.line(&s));
                                            });
                                        // The player's marker says "Player".
                                        let mut l = log.try_clone();
                                        let _ = std::thread::Builder::new()
                                            .name("americanm-text".into())
                                            .spawn(move || {
                                                while !loading::is_ready() {
                                                    std::thread::sleep(Duration::from_millis(500));
                                                }
                                                // The game set its crash handler by now;
                                                // ours goes first again.
                                                crash::filter();
                                                text::keep(base, |s| l.line(&s));
                                            });
                                        // No game icons on it either: only
                                        // the player and the waypoint.
                                        let mut l = log.try_clone();
                                        let _ = std::thread::Builder::new()
                                            .name("americanm-map-icons".into())
                                            .spawn(move || {
                                                // Once the world is in: the
                                                // styles are long loaded then,
                                                // and the scan costs nothing
                                                // while the game starts.
                                                while !loading::is_ready() {
                                                    std::thread::sleep(Duration::from_millis(500));
                                                }
                                                l.line(&icons::hide_all(base))
                                            });
                                    }
                                    if let Ok(spec) = std::env::var("AMERICANM_NATIVE_CALL") {
                                        let mut l = log.try_clone();
                                        let build = build.clone();
                                        let _ = std::thread::Builder::new()
                                            .name("americanm-native-call".into())
                                            .spawn(move || {
                                                native_experiment(base, &build, &spec, &mut l)
                                            });
                                    }
                                    if record || watching {
                                        log.line("native calls logged to logs/natives.log");
                                        let _ = std::thread::Builder::new()
                                            .name("americanm-natives".into())
                                            .spawn(native_log);
                                    }
                                }
                                Err(e) => log.line(&format!("native hook off: {e}")),
                            }
                        }
                        if let Some(home) = std::env::var_os("AMERICANM_HOME") {
                            let dir = PathBuf::from(home).join("nui");
                            let mut l = log.try_clone();
                            let _ = std::thread::Builder::new()
                                .name("americanm-loading".into())
                                .spawn(move || {
                                    loading::run(&mut l, dir, || {
                                        // After a connect lets the world load:
                                        // the menu comes first.
                                        boot::released()
                                            && boot::states().0 != 0
                                            && game_window().is_some()
                                    })
                                });
                        }
                        let mut boot_log = log.try_clone();
                        let _ = std::thread::Builder::new()
                            .name("americanm-boot".into())
                            .spawn(move || boot_watch(&mut boot_log, base));
                    }
                    Err(e) => log.line(&format!("boot screens stay: {e}")),
                }
            }
            Some(base)
        }
        None => {
            log.line(&format!("{module} never appeared; stopping"));
            return;
        }
    };
    #[cfg(not(windows))]
    let image: Option<usize> = None;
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
    #[cfg(windows)]
    front(&mut log, image, &build);
    #[cfg(not(windows))]
    if let Some(server) = std::env::var("AMERICANM_SERVER").ok() {
        let _ = session(&server, &mut log, image, &build);
    }
}

/// The main menu and the sessions it starts, for the rest of the game's
/// life: the server the launcher gave first (if any), then whatever the
/// player picks; every session's end brings the menu back with why.
#[cfg(windows)]
fn front(log: &mut Log, image: Option<usize>, build: &str) {
    use frontend::{End, Request, Screen};
    // Without the title (a test host) there is no window for a menu: just
    // join the server the launcher gave, once.
    if !boot::installed() {
        if let Ok(server) = std::env::var("AMERICANM_SERVER") {
            let _ = session(&server, log, image, build);
        }
        return;
    }
    let Some(home) = std::env::var_os("AMERICANM_HOME").map(PathBuf::from) else {
        log.line("no AMERICANM_HOME: no menu");
        boot::release();
        return;
    };
    // The menu comes once the title's window is up and its boot waits for
    // us (or, with the world let start, once the loading screen is gone).
    log.line("main menu: waiting for the title");
    while !(boot::released() && loading::is_ready()
        || !boot::released() && boot::waiting() && game_window().is_some())
    {
        std::thread::sleep(Duration::from_millis(200));
    }
    log.line("main menu: shown");
    if boot::released() {
        std::thread::sleep(Duration::from_millis(1600));
    }
    {
        let dir = home.join("nui");
        let _ = std::thread::Builder::new()
            .name("americanm-front".into())
            .spawn(move || frontend::ui_loop(dir, am_shared::VERSION));
    }
    let mut next = std::env::var("AMERICANM_SERVER").ok();
    loop {
        let server = match next.take() {
            Some(s) => s,
            None => {
                frontend::with(|f| f.show(Screen::Menu));
                frontend::refresh();
                let mut asked = Instant::now();
                loop {
                    match frontend::with(|f| f.next_request()) {
                        Some(Request::Connect(a)) => break a,
                        Some(Request::Refresh) => {
                            frontend::refresh();
                            asked = Instant::now();
                        }
                        Some(Request::Quit) => quit(log),
                        Some(_) => {}
                        None => {
                            if asked.elapsed() >= Duration::from_secs(30) {
                                frontend::refresh();
                                asked = Instant::now();
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            }
        };
        frontend::with(|f| {
            f.show(Screen::Connecting {
                server: server.clone(),
                step: "Connecting".into(),
                files: None,
            })
        });
        let end = match session(&server, log, image, build) {
            Ok((end, then)) => {
                next = then;
                end
            }
            Err(e) => End::Failed(e.to_string()),
        };
        frontend::CONNECTED.store(false, std::sync::atomic::Ordering::Relaxed);
        frontend::JOINING.store(false, std::sync::atomic::Ordering::Relaxed);
        // Commands typed while joining a server that never let us in.
        if let Ok(mut q) = frontend::SERVER_COMMANDS.lock() {
            q.clear();
        }
        log.line(&format!("session ended: {end:?}"));
        // Nobody left in the world from that server.
        remote::clear();
        world::clear();
        frontend::with(|f| {
            if let Some((title, text)) = frontend::ended_popup(&end)
                && next.is_none()
            {
                f.popup(title, &text);
            }
        });
    }
}

#[cfg(windows)]
fn quit(log: &mut Log) -> ! {
    log.line("quit from the menu");
    std::process::exit(0)
}

fn session(
    server: &str,
    log: &mut Log,
    image: Option<usize>,
    build: &str,
) -> Result<(SessionEnd, Option<String>), Box<dyn std::error::Error>> {
    let home = PathBuf::from(std::env::var_os("AMERICANM_HOME").ok_or("no AMERICANM_HOME")?);
    let paths = am_shared::Paths::at(home);
    let addr: std::net::SocketAddr = {
        use std::net::ToSocketAddrs;
        server
            .to_socket_addrs()
            .map_err(|e| format!("{server}: {e}"))?
            .next()
            .ok_or_else(|| format!("{server}: no address"))?
    };
    let identity = am_net::identity::Identity::load_or_create(&paths.identity_file())?;
    let mut known = am_net::known::KnownServers::load(&paths.known_servers_file())?;
    let fallback = std::env::var("AMERICANM_NAME").unwrap_or_else(|_| "Player".into());
    #[cfg(windows)]
    let name = frontend::with(|f| f.name_or(&fallback).to_owned());
    #[cfg(not(windows))]
    let name = fallback;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        #[cfg(windows)]
        {
            frontend::JOINING.store(true, std::sync::atomic::Ordering::Relaxed);
            loading::step("server", format!("Connecting to {server}"));
        }
        let pinned = known.get(server);
        let mut s = am_client_core::join_with(
            &am_client_core::JoinOptions {
                addr,
                name,
                password: std::env::var("AMERICANM_PASSWORD").ok(),
                game_build: std::env::var("AMERICANM_GAME_BUILD").ok(),
                pinned,
            },
            &identity,
            // The server's resources hold the join (deferrals) and say why.
            |text| {
                log.line(&format!("server: {text}"));
                #[cfg(windows)]
                {
                    loading::step("server", text.to_owned());
                    frontend::with(|f| {
                        f.show(frontend::Screen::Connecting {
                            server: server.to_owned(),
                            step: text.to_owned(),
                            files: None,
                        })
                    });
                }
            },
        )
        .await?;
        if s.connected.first_contact {
            known.pin(server, &s.connected.fingerprint)?;
        }
        log.line(&format!("joined {} as player {}", s.info.name, s.player_id));
        #[cfg(windows)]
        boot::set_spawn_slot(s.player_id as usize);
        #[cfg(windows)]
        loading::server(&s.info.name);
        #[cfg(windows)]
        loading::step(
            "server",
            format!("Joined {}; downloading resources", s.info.name),
        );
        #[cfg(windows)]
        frontend::with(|f| f.joined(server, &s.info.name));
        // Every file of every resource, from the cache or the server.
        let total: usize = s.resources.iter().map(|r| r.files.len()).sum();
        let mut n = 0;
        let mut done = 0;
        for r in &s.resources {
            for f in &r.files {
                #[cfg(windows)]
                frontend::with(|fr| {
                    fr.show(frontend::Screen::Connecting {
                        server: s.info.name.clone(),
                        step: format!("Downloading {} ({})", r.name, f.path),
                        files: Some((done as u32, total as u32)),
                    })
                });
                let label = format!("{}/{}", r.name, f.path);
                if am_client_core::fetch_file(&s.conn, &paths.resource_cache(), &f.blake3, f.size, &label)
                    .await?
                {
                    n += 1;
                }
                done += 1;
                #[cfg(windows)]
                if left_by_request() {
                    return Ok((SessionEnd::Left, None));
                }
            }
        }
        #[cfg(windows)]
        frontend::with(|fr| {
            fr.show(frontend::Screen::Connecting {
                server: s.info.name.clone(),
                step: "Starting resources".into(),
                files: Some((done as u32, total as u32)),
            })
        });
        log.line(&format!(
            "{} resources ready ({n} files downloaded)",
            s.resources.len()
        ));
        #[cfg(windows)]
        loading::step(
            "resources",
            format!(
                "{} resources ready ({n} files downloaded)",
                s.resources.len()
            ),
        );
        let files = scripts::FileIndex::default();
        for r in &s.resources {
            scripts::index(&files, r);
        }
        #[cfg(windows)]
        {
            let (cache, f) = (paths.resource_cache(), files.clone());
            ui::set_resource_files(Arc::new(move |res, path| {
                scripts::Host::read(&cache, &f, res, path)
            }));
            if let Some((r, page)) = s
                .resources
                .iter()
                .find_map(|r| Some((r, r.loadscreen.as_ref()?)))
            {
                log.line(&format!("loading screen from resource {}", r.name));
                loading::use_page(&r.name, page, r.loadscreen_manual_shutdown);
            }
            // The first connect starts the world, under the server's loading
            // screen; the session goes on once it is ready.
            if !boot::released() {
                log.line("starting the world");
                loading::step("game", "Loading the world");
                frontend::with(|f| f.show(frontend::Screen::Hidden));
                boot::release();
            }
            while boot::installed() && !loading::is_ready() {
                if left_by_request() {
                    return Ok((SessionEnd::Left, None));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        // The server's entities in this player's scope (OneSync-like), for
        // client scripts now and the game once entities can be spawned.
        let mirror: scripts::SharedMirror = Arc::new(Mutex::new(
            am_client_core::entities::EntityMirror::new(s.player_id),
        ));
        // Other players' state, logged every 2 s until they can be shown in
        // the game (needs ped spawning, M3).
        let conn = s.conn.clone();
        let me = s.player_id;
        let datagram_mirror = mirror.clone();
        let mut others_log = log.try_clone();
        tokio::spawn(async move {
            let mut last_log = Instant::now() - Duration::from_secs(2);
            while let Ok(d) = conn.read_datagram().await {
                let players = match am_protocol::decode(&d) {
                    Ok(am_protocol::ServerDatagram::States { players, .. }) => players,
                    #[cfg(windows)]
                    Ok(am_protocol::ServerDatagram::Voice { from, target, frame }) => {
                        voice::received(from, target, frame);
                        continue;
                    }
                    Ok(am_protocol::ServerDatagram::Entities { entities, .. }) => {
                        if let Ok(mut m) = datagram_mirror.lock() {
                            m.states(&entities);
                        }
                        continue;
                    }
                    _ => continue,
                };
                players::seen(players.iter().map(|(id, st)| (*id, st.pos, st.heading)));
                #[cfg(windows)]
                {
                    voice::positions(players.iter().map(|(id, st)| (*id, st.pos)));
                    remote::states(players.iter().filter(|(id, _)| *id != me).map(|(id, st)| {
                        (
                            *id,
                            st.time_ms,
                            remote::Target {
                                pos: st.pos,
                                vel: st.vel,
                                heading: st.heading,
                            },
                        )
                    }));
                    remote::moves(
                        players
                            .iter()
                            .filter(|(id, _)| *id != me)
                            .map(|(id, st)| (*id, st)),
                    );
                }
                if last_log.elapsed() >= Duration::from_secs(2) {
                    last_log = Instant::now();
                    let text: Vec<String> = players
                        .iter()
                        .filter(|(id, _)| *id != me)
                        .map(|(id, st)| {
                            format!(
                                "{id} at ({:.1}, {:.1}, {:.1})",
                                st.pos[0], st.pos[1], st.pos[2]
                            )
                        })
                        .collect();
                    if !text.is_empty() {
                        others_log.line(&format!("others: {}", text.join(", ")));
                    }
                }
            }
        });
        world::set(s.world.clone());
        let (outbox, mut outgoing) = tokio::sync::mpsc::unbounded_channel::<ClientMsg>();
        let car_control = outbox.clone();
        #[cfg(windows)]
        vehicles::set_session(Some((mirror.clone(), s.player_id)));
        peds::set_session(Some((mirror.clone(), s.player_id)));
        #[cfg(windows)]
        objects::set_session(Some((mirror.clone(), s.player_id)));
        let view = Arc::new(Mutex::new(GameView {
            server_id: s.player_id,
            ..Default::default()
        }));
        match (image, player::layout_for(build)) {
            #[cfg(windows)]
            (Some(image), Some(layout)) => {
                let sender = s.state_sender();
                let car_outbox = outbox.clone();
                let car_mirror = mirror.clone();
                let mut sync_log = log.try_clone();
                let view = view.clone();
                log.line("position sync on (experimental, build b99f876b layout)");
                let _ = std::thread::Builder::new()
                    .name("americanm-sync".into())
                    .spawn(move || {
                        sync(
                            &sender,
                            image,
                            &layout,
                            &view,
                            &car_outbox,
                            &car_mirror,
                            &mut sync_log,
                        )
                    });
            }
            _ => log.line("position sync is off: no player layout for this build"),
        }
        // Voice chat for as long as the connection lasts.
        #[cfg(windows)]
        voice::start(s.state_sender(), s.player_id, &paths.root, log.try_clone());

        // Client scripts run on their own thread; what they send to the
        // server comes back through `outbox`.
        let (to_scripts, inbox) = std::sync::mpsc::channel::<ToScripts>();
        if let Ok(mut t) = TO_SCRIPTS.lock() {
            *t = Some(to_scripts.clone());
        }
        for r in &s.resources {
            let _ = to_scripts.send(ToScripts::Start(r.clone()));
        }
        // Who is on the server: who was here on joining, then who joins.
        players::reset(
            s.player_id,
            s.players.iter().map(|p| (p.id, p.name.clone())),
        );
        let ctl = s.control_sender();
        tokio::spawn(async move {
            while let Some(m) = outgoing.recv().await {
                if ctl.send(&m).await.is_err() {
                    break;
                }
            }
        });
        {
            let mut host = scripts::Host::with_files(paths.resource_cache(), files);
            host.set_entities(Arc::new(scripts::MirrorHost(mirror.clone())));
            // The player's picks on this server's settings tabs.
            #[cfg(windows)]
            let saved = {
                let file = settings::server_tabs::saved_file(&paths.root, server);
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                let values: am_client_script::tabs::SavedTabs = Arc::new(Mutex::new(
                    am_client_script::tabs::SavedValues::parse(&text),
                ));
                host.set_saved_tabs(values.clone());
                (file, values)
            };
            let ui_dir = paths.root.join("nui");
            let view = view.clone();
            let mut script_log = log.try_clone();
            let _ = std::thread::Builder::new()
                .name("americanm-scripts".into())
                .spawn(move || {
                    script_loop(
                        host,
                        ui_dir,
                        &inbox,
                        &outbox,
                        &view,
                        #[cfg(windows)]
                        &saved,
                        &mut script_log,
                    )
                });
        }

        #[cfg(windows)]
        {
            frontend::CONNECTED.store(true, std::sync::atomic::Ordering::Relaxed);
            frontend::JOINING.store(false, std::sync::atomic::Ordering::Relaxed);
            frontend::with(|f| f.show(frontend::Screen::Hidden));
        }
        let cache = paths.resource_cache();
        let conn = s.conn.clone();
        // Control messages are read in their own task: a frame read is not
        // cancel-safe, so it is never a `select!` branch.
        let (mtx, mut mrx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let m = s.next().await;
                let last = !matches!(m, Ok(Some(_)));
                if mtx.send(m).is_err() || last {
                    break;
                }
            }
        });
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let mut then = None;
        let end = loop {
            let msg = tokio::select! {
                m = mrx.recv() => match m {
                    Some(Ok(Some(msg))) => msg,
                    Some(Ok(None)) | None => break SessionEnd::Closed,
                    Some(Err(e)) => {
                        log.line(&format!("connection: {e}"));
                        break SessionEnd::Lost;
                    }
                },
                _ = tick.tick() => {
                    #[cfg(windows)]
                    {
                        let cmds = std::mem::take(
                            &mut *frontend::SERVER_COMMANDS.lock().unwrap_or_else(|e| e.into_inner()),
                        );
                        for line in cmds {
                            let _ = to_scripts.send(ToScripts::Command(line));
                        }
                        match frontend::with(|f| f.next_request()) {
                            Some(frontend::Request::Disconnect) => break SessionEnd::Left,
                            Some(frontend::Request::Connect(a)) => {
                                then = Some(a);
                                break SessionEnd::Left;
                            }
                            Some(frontend::Request::Quit) => quit(log),
                            _ => {}
                        }
                    }
                    continue;
                }
            };
            match msg {
                ServerMsg::Event { name, args } => match am_protocol::value::decode_list(&args) {
                    Ok(args) => {
                        let _ = to_scripts.send(ToScripts::Event { name, args });
                    }
                    Err(e) => log.line(&format!("event {name}: bad arguments: {e}")),
                },
                ServerMsg::ResourceStarted(r) => {
                    log.line(&format!("resource {} started on the server", r.name));
                    let mut ok = true;
                    for f in &r.files {
                        let label = format!("{}/{}", r.name, f.path);
                        if let Err(e) =
                            am_client_core::fetch_file(&conn, &cache, &f.blake3, f.size, &label)
                                .await
                        {
                            log.line(&format!("{label}: {e}"));
                            ok = false;
                        }
                    }
                    if ok {
                        let _ = to_scripts.send(ToScripts::Start(r));
                    }
                }
                ServerMsg::ResourceStopped { name } => {
                    log.line(&format!("resource {name} stopped on the server"));
                    let _ = to_scripts.send(ToScripts::Stop(name));
                }
                ServerMsg::World(w) => world::set(w),
                ServerMsg::Convars(list) => {
                    #[cfg(windows)]
                    voice::convars(&list);
                    let _ = to_scripts.send(ToScripts::Convars(list));
                }
                ServerMsg::StateBag { bag, key, value } => {
                    match am_protocol::value::decode_list(&value).map(|mut v| v.pop()) {
                        Ok(Some(value)) => {
                            let _ = to_scripts.send(ToScripts::State { bag, key, value });
                        }
                        _ => log.line(&format!("state {bag}.{key}: bad value")),
                    }
                }
                ServerMsg::PlayerJoined(p) => {
                    log.line(&format!("player {} joined: {}", p.id, p.name));
                    players::joined(p.id, p.name);
                }
                ServerMsg::Chat { from, text } => {
                    let author = from.and_then(players::name).unwrap_or_default();
                    log.line(&format!("chat {author}: {text}"));
                    let _ = to_scripts.send(ToScripts::Local {
                        name: "chatMessage".into(),
                        args: chat_event_args(author, text),
                    });
                }
                ServerMsg::PlayerVitals { id, vitals } => {
                    #[cfg(windows)]
                    remote::vitals(id, vitals.dead);
                    players::vitals_changed(id, vitals);
                }
                ServerMsg::PlayerLeft { id, reason } => {
                    players::left(id);
                    #[cfg(windows)]
                    remote::left(id);
                    #[cfg(windows)]
                    voice::player_left(id);
                    log.line(&format!("player {id} left: {reason}"));
                    let _ = to_scripts.send(ToScripts::PlayerLeft(id));
                }
                ServerMsg::EntityCreated(info) => {
                    log.line(&format!(
                        "entity {} in scope: {:?} {:08x} at ({:.1}, {:.1}, {:.1}), owner {:?}",
                        info.id,
                        info.kind,
                        info.model,
                        info.state.pos[0],
                        info.state.pos[1],
                        info.state.pos[2],
                        info.owner
                    ));
                    if let Ok(mut m) = mirror.lock() {
                        m.created(info);
                    }
                }
                ServerMsg::EntityRemoved { id } => {
                    log.line(&format!("entity {id} out of scope"));
                    #[cfg(windows)]
                    vehicles::removed(id);
                    if let Ok(mut m) = mirror.lock() {
                        m.removed(id);
                    }
                }
                ServerMsg::EntityOwner { id, owner } => {
                    log.line(&format!("entity {id} owner now {owner:?}"));
                    #[cfg(windows)]
                    vehicles::owner_changed(id, owner == Some(me));
                    if let Ok(mut m) = mirror.lock() {
                        m.owner(id, owner);
                    }
                }
                ServerMsg::EntityMade { token, id } => match id {
                    Some(id) => {
                        log.line(&format!("car of ours is entity {id}"));
                        #[cfg(windows)]
                        if !vehicles::accepted(token, id) {
                            let _ = car_control.send(ClientMsg::DeleteEntity { id });
                        }
                    }
                    None => log.line(&format!("the server refused car {token}")),
                },
                ServerMsg::Kicked { reason } => {
                    log.line(&format!("kicked: {reason}"));
                    break SessionEnd::Kicked(reason);
                }
                ServerMsg::Teleport { pos } => {
                    log.line(&format!("the server moves us to {pos:?}"));
                    boot::request_teleport(pos);
                }
                #[cfg(windows)]
                ServerMsg::MoveEntity { id, pos } => vehicles::move_own(id, pos),
                other => log.line(&format!("{other:?}")),
            }
        };
        // Closed for every thread that holds it (state sending ends too).
        #[cfg(windows)]
        vehicles::set_session(None);
        peds::set_session(None);
        #[cfg(windows)]
        objects::set_session(None);
        conn.close(0u32.into(), b"left");
        Ok::<_, Box<dyn std::error::Error>>((end, then))
    })
}

/// Whether the player asked to leave (menu Cancel, console `disconnect`)
/// while joining; a connect request is put back for the menu.
#[cfg(windows)]
fn left_by_request() -> bool {
    frontend::with(|f| match f.next_request() {
        Some(frontend::Request::Disconnect) => true,
        Some(frontend::Request::Connect(a)) => {
            f.request(frontend::Request::Connect(a));
            true
        }
        _ => false,
    })
}

/// How a session ended.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEnd {
    /// The player left (menu, console).
    Left,
    Kicked(String),
    /// The server ended it cleanly.
    Closed,
    /// The connection timed out or broke.
    Lost,
    /// It never got going.
    Failed(String),
}

/// A chat line as FiveM's client `chatMessage(author, color, text)`: the
/// author is empty for the server's own lines.
fn chat_event_args(author: String, text: String) -> Vec<am_protocol::Value> {
    use am_protocol::Value;
    let white = Value::List(vec![Value::Int(255); 3]);
    vec![Value::Str(author), white, Value::Str(text)]
}

enum ToScripts {
    Start(am_protocol::ClientResource),
    Stop(String),
    Event {
        name: String,
        args: Vec<am_protocol::Value>,
    },
    /// An event from this client, not the server (no `RegisterNetEvent`).
    Local {
        name: String,
        args: Vec<am_protocol::Value>,
    },
    Convars(Vec<(String, String)>),
    State {
        bag: String,
        key: String,
        value: am_protocol::Value,
    },
    PlayerLeft(am_protocol::PlayerId),
    /// A console line: a client resource's command, or else the server's.
    Command(String),
    /// A resource's page called back (`RegisterNUICallback`).
    Nui {
        resource: String,
        name: String,
        data: String,
        id: u64,
    },
}

/// The running session's way to its client scripts, for the overlay's
/// page calls (none between sessions).
static TO_SCRIPTS: Mutex<Option<std::sync::mpsc::Sender<ToScripts>>> = Mutex::new(None);

/// A call from `resource`'s page to its scripts; false when no session
/// runs them.
pub(crate) fn page_call(resource: &str, name: String, data: String, id: u64) -> bool {
    TO_SCRIPTS
        .lock()
        .ok()
        .and_then(|t| t.clone())
        .is_some_and(|t| {
            t.send(ToScripts::Nui {
                resource: resource.to_owned(),
                name,
                data,
                id,
            })
            .is_ok()
        })
}

/// Client `TriggerEvent`s carried to the next tick, at most.
const LOCAL_EVENTS_MAX: usize = 256;

/// Ticks every resource's scripts about 100 times a second and carries out
/// what they ask for; ends when the session does.
fn script_loop(
    mut host: scripts::Host,
    ui_dir: PathBuf,
    inbox: &std::sync::mpsc::Receiver<ToScripts>,
    outbox: &tokio::sync::mpsc::UnboundedSender<ClientMsg>,
    view: &Mutex<GameView>,
    #[cfg(windows)] saved: &(PathBuf, am_client_script::tabs::SavedTabs),
    log: &mut Log,
) {
    use std::sync::mpsc::TryRecvError;
    const PERIOD: Duration = Duration::from_millis(10);
    let mut ui = Overlay::new(ui_dir);
    // Client `TriggerEvent`s, run a tick later (a handler triggering its own
    // event cannot loop within one tick).
    let mut local_events: Vec<(String, Vec<am_protocol::Value>)> = Vec::new();
    #[cfg(windows)]
    let mut respawns = boot::game_respawns();
    loop {
        let now = Instant::now();
        let mut fx = Vec::new();
        // The game respawned the player (after a death): client resources
        // hear it as `americanm:gameRespawned` with where the game put them.
        #[cfg(windows)]
        if boot::game_respawns() != respawns {
            respawns = boot::game_respawns();
            let pos = view.lock().ok().and_then(|v| v.pos);
            let args = pos.map_or_else(Vec::new, |[x, y, z]| {
                use am_protocol::Value;
                vec![Value::Map(
                    [("x", x), ("y", y), ("z", z)]
                        .into_iter()
                        .map(|(k, v)| (Value::Str(k.into()), Value::Float(f64::from(v))))
                        .collect(),
                )]
            });
            log.line(&format!("the game respawned the player at {pos:?}"));
            local_events.push(("americanm:gameRespawned".into(), args));
        }
        for (name, args) in std::mem::take(&mut local_events) {
            fx.extend(host.local_event(&name, &args));
        }
        loop {
            match inbox.try_recv() {
                Ok(ToScripts::Start(r)) => fx.extend(host.start(&r)),
                Ok(ToScripts::Stop(name)) => fx.extend(host.stop(&name)),
                Ok(ToScripts::Event { name, args }) => fx.extend(host.event(&name, &args)),
                Ok(ToScripts::Local { name, args }) => fx.extend(host.local_event(&name, &args)),
                Ok(ToScripts::Convars(list)) => host.convars(&list),
                Ok(ToScripts::State { bag, key, value }) => {
                    fx.extend(host.state(&bag, &key, value))
                }
                Ok(ToScripts::PlayerLeft(id)) => host.player_left(id),
                Ok(ToScripts::Nui {
                    resource,
                    name,
                    data,
                    id,
                }) => fx.extend(host.nui_callback(&resource, &name, &data, id)),
                Ok(ToScripts::Command(line)) => match host.command(&line) {
                    Some(f) => fx.extend(f),
                    None => {
                        if outbox.send(ClientMsg::Command { line }).is_err() {
                            return;
                        }
                    }
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The session ended: its pages go with it.
                    for e in host.stop_all() {
                        ui.apply(e, log);
                    }
                    return;
                }
            }
        }
        if let Ok(mut v) = view.lock() {
            #[cfg(windows)]
            {
                v.pressed = input::pressed().into_iter().map(str::to_owned).collect();
                v.voice = voice::view();
                v.camera = camera::read(boot::image());
            }
            v.players = players::active(Instant::now());
            v.places = players::places(Instant::now());
            v.vitals = players::vitals();
        }
        // The player's changes on resources' settings tabs, saved for this
        // server.
        #[cfg(windows)]
        {
            for (res, tab, row, value) in settings::server_tabs::poll() {
                fx.extend(host.settings_changed(&res, &tab, &row, value));
            }
            let text = saved
                .1
                .lock()
                .ok()
                .and_then(|mut s| s.take_dirty().then(|| s.to_text()));
            if let Some(text) = text
                && let Err(e) = am_shared::fsx::write_atomic(&saved.0, text.as_bytes())
            {
                log.line(&format!("settings: {} not saved: {e}", saved.0.display()));
            }
        }
        let v = view.lock().map(|v| v.clone()).unwrap_or_default();
        fx.extend(host.tick(now, &v));
        for e in fx {
            match e {
                Effect::ServerEvent { name, args } => {
                    let args = am_protocol::value::encode_list(&args);
                    if args.len() > am_protocol::limits::EVENT_ARGS_MAX {
                        log.line(&format!("event {name}: arguments too large, not sent"));
                    } else if outbox.send(ClientMsg::Event { name, args }).is_err() {
                        return;
                    }
                }
                Effect::LocalEvent { name, args } => {
                    if local_events.len() < LOCAL_EVENTS_MAX {
                        local_events.push((name, args));
                    } else {
                        log.line(&format!("event {name}: too many events this tick, dropped"));
                    }
                }
                Effect::Log(text) => log.line(&text),
                other => ui.apply(other, log),
            }
        }
        std::thread::sleep(PERIOD.saturating_sub(now.elapsed()));
    }
}

/// Resource UI pages over the game window, through the shared overlay
/// ([`ui`]), started with the first page (`AMERICANM_NUI=0` turns it off).
struct Overlay {
    #[cfg_attr(not(windows), allow(dead_code))]
    dir: PathBuf,
    off: bool,
}

impl Overlay {
    fn new(dir: PathBuf) -> Self {
        Self { dir, off: false }
    }

    #[cfg(not(windows))]
    fn apply(&mut self, _e: Effect, _log: &mut Log) {}

    #[cfg(windows)]
    fn apply(&mut self, e: Effect, log: &mut Log) {
        use am_nui::Command;
        match &e {
            Effect::Control {
                resource,
                name,
                enabled,
            } => {
                if !input::set_enabled(resource, name, *enabled) {
                    log.line(&format!("{resource}: no control {name:?}"));
                }
                return;
            }
            Effect::Health(h) => {
                health::set(*h);
                return;
            }
            Effect::Blip { resource, op } => {
                use am_client_script::BlipOp;
                blips::request(match op {
                    BlipOp::Add { id, pos } => blips::Request::Add {
                        resource: resource.clone(),
                        id: *id,
                        pos: *pos,
                    },
                    BlipOp::Sprite { id, style } => blips::Request::Style {
                        id: *id,
                        style: *style,
                    },
                    BlipOp::Colour { id, rgb } => blips::Request::Colour { id: *id, rgb: *rgb },
                    BlipOp::Scale { id, scale } => blips::Request::Scale {
                        id: *id,
                        scale: *scale,
                    },
                    BlipOp::Coords { id, pos } => blips::Request::Move { id: *id, pos: *pos },
                    BlipOp::Remove { id } => blips::Request::Remove { id: *id },
                    BlipOp::Name { id, name } => blips::Request::Name {
                        id: *id,
                        name: name.clone(),
                    },
                    BlipOp::ShortRange { id, on } => {
                        blips::Request::ShortRange { id: *id, on: *on }
                    }
                    BlipOp::Alpha { id, alpha } => blips::Request::Alpha {
                        id: *id,
                        alpha: *alpha,
                    },
                });
                return;
            }
            Effect::Revive { pos, heading } => {
                health::revive(*pos, *heading);
                return;
            }
            Effect::AutoRespawn { resource, on } => {
                health::want_auto_respawn(resource, *on);
                log.line(&format!(
                    "{resource}: automatic respawn {}",
                    if *on { "on" } else { "off" }
                ));
                return;
            }
            Effect::DisplayHud { resource, on } => {
                hud::display_hud(resource, *on);
                log.line(&format!(
                    "{resource}: HUD {}",
                    if *on { "on" } else { "off" }
                ));
                return;
            }
            Effect::DisplayRadar { resource, on } => {
                hud::display_radar(resource, *on);
                log.line(&format!(
                    "{resource}: radar {}",
                    if *on { "on" } else { "off" }
                ));
                return;
            }
            Effect::DeathScreen { resource, on } => {
                pmhook::want_death_screen(resource, *on);
                log.line(&format!(
                    "{resource}: game death screen {}",
                    if *on { "on" } else { "off" }
                ));
                return;
            }
            Effect::ControlsReset { resource } => {
                input::resource_stopped(resource);
                pmhook::want_death_screen(resource, false);
                health::want_auto_respawn(resource, true);
                hud::resource_stopped(resource);
                blips::request(blips::Request::RemoveAll {
                    resource: resource.clone(),
                });
                frontend::set_script_focus(resource, false);
                if let Ok(mut k) = frontend::KEY_MAPS.lock() {
                    k.remove_resource(resource);
                }
                settings::server_tabs::resource_stopped(resource);
                return;
            }
            Effect::Tab { resource, op } => {
                settings::server_tabs::apply(resource, op);
                return;
            }
            Effect::Command(line) => {
                // Run as a typed line on the next tick: a client resource's
                // command, or else the server's.
                if let Ok(mut q) = frontend::SERVER_COMMANDS.lock() {
                    q.push(line.clone());
                }
                return;
            }
            Effect::KeyMapping {
                resource,
                command,
                description,
                key,
            } => {
                let ok = frontend::KEY_MAPS
                    .lock()
                    .map(|mut k| k.add(resource, command, description, key))
                    .unwrap_or(false);
                if !ok {
                    log.line(&format!("{resource}: no key {key:?} for {command}"));
                }
                return;
            }
            #[cfg(windows)]
            Effect::Teleport(p) => {
                boot::request_teleport(*p);
                return;
            }
            Effect::LoadingShutdown => {
                loading::shutdown();
                return;
            }
            Effect::Voice(req) => {
                voice::apply(req.clone());
                return;
            }
            Effect::Focus { resource, on } => {
                frontend::set_script_focus(resource, *on);
                return;
            }
            Effect::NuiReply { resource, id, json } => {
                ui::send(Command::Message {
                    resource: resource.clone(),
                    json: format!("{{\"__nuiReply\":{id},\"data\":{json}}}"),
                });
                return;
            }
            Effect::LoadingMessage(json) => {
                // Dropped once the page is gone, as FiveM does.
                loading::send_to_page(json.clone());
                return;
            }
            _ => {}
        }
        if self.off {
            return;
        }
        let c = match e {
            Effect::OpenUi { resource, path } => {
                if let Err(err) = ui::start(self.dir.clone()) {
                    log.line(&format!("resource pages off: {err}"));
                    self.off = true;
                    return;
                }
                Command::Open { resource, path }
            }
            Effect::CloseUi { resource } => Command::Close { resource },
            Effect::Ui { resource, json } => Command::Message { resource, json },
            _ => return,
        };
        // A message before any page opened has nowhere to go.
        let _ = ui::send(c);
    }
}

/// This process's main game window: the largest visible top-level window
/// it owns, leaving out tool windows (the overlay is one).
#[cfg(windows)]
pub(crate) fn game_window() -> Option<isize> {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClientRect, GetWindowLongPtrW, GetWindowThreadProcessId,
        IsWindowVisible, WS_EX_TOOLWINDOW,
    };
    struct Best {
        pid: u32,
        found: Option<(isize, i64)>,
    }
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: `data` is the `Best` passed to `EnumWindows` below, alive
        // for the whole enumeration; the rest are queries on `h`.
        unsafe {
            let best = &mut *(data.0 as *mut Best);
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == best.pid
                && IsWindowVisible(h).as_bool()
                && GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
            {
                let mut r = RECT::default();
                if GetClientRect(h, &mut r).is_ok() {
                    let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
                    if area > 0 && best.found.is_none_or(|(_, a)| area > a) {
                        best.found = Some((h.0 as isize, area));
                    }
                }
            }
        }
        true.into()
    }
    let mut best = Best {
        // SAFETY: no arguments.
        pid: unsafe { GetCurrentProcessId() },
        found: None,
    };
    // SAFETY: `each` only uses `best` during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut best as *mut Best as isize)) };
    best.found.map(|(h, _)| h)
}

/// Reads the player 20 times a second and sends what it finds; sends
/// nothing while there is no player (loading, menus). Also keeps the view
/// scripts read up to date.
#[cfg(windows)]
fn sync(
    sender: &am_client_core::StateSender,
    image: usize,
    layout: &player::Layout,
    view: &Mutex<GameView>,
    outbox: &tokio::sync::mpsc::UnboundedSender<ClientMsg>,
    mirror: &scripts::SharedMirror,
    log: &mut Log,
) {
    const PERIOD: Duration = Duration::from_millis(50);
    let mem = &am_memscan::SelfProcess;
    let mut last: Option<(player::Reading, Instant)> = None;
    let mut found = false;
    let mut seat = None;
    let mut speed = 0.0f32;
    let mut dead = false;
    let mut dead_flag = death::Debounce::default();
    // What killed the player, while dead.
    let mut killer: Option<am_client_script::Killer> = None;
    // The cause of death (a weapon hash), while dead, when known.
    let mut cause: Option<u32> = None;
    let mut sent = 0u64;
    let mut health_seen: Option<f32> = None;
    let mut dead_since: Option<Instant> = None;
    let mut vitals_sent: Option<(am_protocol::Vitals, Instant)> = None;
    while !sender.closed() {
        let now = Instant::now();
        let reading = player::read(mem, image, layout);
        if reading.is_some() != found {
            found = reading.is_some();
            log.line(
                match reading {
                    Some(r) => format!(
                        "player found at ({:.1}, {:.1}, {:.1})",
                        r.pos[0], r.pos[1], r.pos[2]
                    ),
                    None => "player not found (loading or menu); not sending".into(),
                }
                .as_str(),
            );
        }
        let health = health::get();
        if std::env::var_os("AMERICANM_HEALTH_LOG").is_some()
            && health.map(|h| (h * 10.0).round()) != health_seen.map(|h| (h * 10.0).round())
        {
            log.line(&format!("health {health_seen:?} -> {health:?}"));
            health_seen = health;
        }
        let paused = game_state::paused(mem, image);
        let now_seat = reading.and_then(|_| game_state::seat(mem, image));
        if now_seat != seat {
            seat = now_seat;
            log.line(&format!("vehicle seat: {seat:?}"));
        }
        let flag = reading.is_some_and(|_| death::dead(mem, image).unwrap_or(false));
        if let Some(now_dead) = dead_flag.update(flag, now) {
            dead = now_dead;
            postfx::player_dead(dead);
            killer = None;
            cause = None;
            match reading.filter(|_| dead) {
                Some(r) => {
                    let source = death::damage_source(mem, image);
                    let k = death::killer(
                        source,
                        death::own_handle(mem, image),
                        &remote::handles(),
                        &vehicles::shown_handles(),
                    );
                    killer = Some(k);
                    cause = death::cause(mem, image);
                    log.line(&format!(
                        "the player died at ({:.1}, {:.1}, {:.1}); killed by {k:?} (handle {source:x?}), cause {cause:x?}",
                        r.pos[0], r.pos[1], r.pos[2]
                    ));
                    // What else the game keeps about the death, for
                    // tests (+0x440 and +0x4d0 change with each death).
                    log.line(&format!(
                        "death record: {}",
                        death::damage_dump(mem, image).unwrap_or_else(|| "unreadable".into())
                    ));
                }
                None => {
                    log.line("the player is no longer dead");
                    if reading.is_some() {
                        // The title brought them back (it doesn't always say
                        // so otherwise): `americanm:gameRespawned`.
                        boot::player_revived();
                    }
                }
            }
        }
        // Sessions keep no saves, and the game brings a dead player back
        // only in a session started from one: unless a resource handles
        // death itself, the player comes back at the spawn point.
        if !dead {
            dead_since = None;
        } else if let Some(t) = dead_since {
            if now.duration_since(t) >= health::AUTO_RESPAWN_AFTER && health::auto_respawn() {
                log.line("the player is brought back at the spawn point");
                let (pos, heading) = boot::respawn_point();
                health::revive(pos, heading);
                // Again later if it did not take.
                dead_since = Some(now);
            }
        } else {
            dead_since = Some(now);
        }
        // Health, death and killer for the server: when they change, at
        // most four times a second while health runs down (a death at once).
        if reading.is_some() {
            // Jumps, climbs and falls on foot (a car's bumps are none).
            let (started, moving) = action::take();
            let on_foot = seat.is_none() && !dead;
            for a in started.into_iter().filter(|_| on_foot) {
                sender.act(a);
            }
            sender.set_pose(if dead {
                am_protocol::pose::DEAD
            } else if on_foot {
                moving
            } else {
                0
            });
            let vitals = am_protocol::Vitals {
                health: health.map_or(0, |h| {
                    h.round().clamp(0.0, f32::from(am_protocol::Vitals::MAX)) as u16
                }),
                armour: 0,
                dead,
                killer: match killer {
                    Some(am_client_script::Killer::Player { id, .. }) if dead => Some(id),
                    _ => None,
                },
            };
            let due = match vitals_sent {
                None => true,
                Some((v, at)) => {
                    v != vitals
                        && (v.dead != vitals.dead
                            || now.duration_since(at) >= Duration::from_millis(250))
                }
            };
            if due {
                vitals_sent = Some((vitals, now));
                let _ = outbox.send(ClientMsg::Vitals(vitals));
            }
        }
        if let Some(r) = reading {
            let vel = match last {
                // A teleport or a cell change mid-read is not speed.
                Some((p, t)) => {
                    let dt = now.duration_since(t).as_secs_f32().max(0.001);
                    std::array::from_fn(|i| (r.pos[i] - p.pos[i]) / dt)
                }
                None => [0.0; 3],
            };
            let v = (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]).sqrt();
            if v <= am_protocol::limits::MAX_SPEED {
                // Smooth the 20 Hz differences a little for the HUD.
                speed += (v - speed) * 0.35;
            }
            sender.send(r.pos, vel, r.heading);
            for a in vehicles::own_step(image) {
                match a {
                    car::Action::Create {
                        token,
                        model,
                        state,
                    } => {
                        log.line(&format!(
                            "car of ours: model {model:08x} at ({:.1}, {:.1}, {:.1}), registering",
                            state.pos[0], state.pos[1], state.pos[2]
                        ));
                        let _ = outbox.send(ClientMsg::CreateEntity {
                            token,
                            kind: am_protocol::EntityKind::Vehicle,
                            model,
                            state,
                        });
                    }
                    car::Action::State(id, state) => {
                        sender.send_entity(id, state);
                        if let Ok(mut m) = mirror.lock() {
                            m.update_own(id, state);
                        }
                    }
                    car::Action::Delete(id) => {
                        log.line(&format!("car of ours {id} gone; deleting it"));
                        let _ = outbox.send(ClientMsg::DeleteEntity { id });
                    }
                }
            }
            sent += 1;
            if sent.is_multiple_of(1200) {
                log.line(&format!(
                    "sync: {sent} states sent; now ({:.1}, {:.1}, {:.1})",
                    r.pos[0], r.pos[1], r.pos[2]
                ));
            }
            last = Some((r, now));
        } else {
            last = None;
            speed = 0.0;
        }
        voice::set_listener(reading.map(|r| r.pos));
        voice::set_paused(paused);
        let menus = screens::names(&screens::open());
        if let Ok(mut v) = view.lock() {
            if v.menus != menus {
                log.line(&format!("menus open: {menus:?}"));
                v.menus = menus;
            }
            v.pos = reading.map(|r| r.pos);
            v.heading = reading.map_or(0.0, |r| r.heading);
            v.speed = speed;
            v.paused = paused;
            v.dead = dead;
            v.killer = killer;
            v.cause = cause;
            v.clock = world::clock(mem, image);
            v.weather = world::weather();
            v.health = health;
            v.seat = seat.map(|s| match s {
                game_state::Seat::Driver => am_client_script::Seat::Driver,
                game_state::Seat::Pilot => am_client_script::Seat::Pilot,
                game_state::Seat::Passenger => am_client_script::Seat::Passenger,
            });
        }
        std::thread::sleep(PERIOD.saturating_sub(now.elapsed()));
    }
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
