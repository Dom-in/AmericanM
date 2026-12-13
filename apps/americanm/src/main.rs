//! The AmericanM launcher, command-line edition. Every launcher function
//! lives here first; the graphical launcher (roadmap M3) calls the same
//! code. `americanm --help` lists everything.

mod bot;
mod load;
mod netem;

use std::io::BufRead;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};

use am_shared::{Config, ConsoleProfile, LayerChoice, Paths, UpdateChannel};
use am_translation::{LaunchPlan, LayerId, Manager};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

const DEFAULT_PORT: u16 = 30120;
const CLIENT_DLL: &str = "americanm_client.dll";

#[derive(Parser)]
#[command(version, about = "AmericanM launcher")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Find the game, the graphics card, and what to run on it.
    Detect {
        /// Game folder to inspect instead of the configured one.
        game_dir: Option<PathBuf>,
    },
    /// Change settings.
    Config {
        #[command(subcommand)]
        what: ConfigCmd,
    },
    /// Translation layers: versions, updates, install, rollback.
    Layer {
        #[command(subcommand)]
        what: LayerCmd,
    },
    /// Start the game through the selected layer.
    Launch {
        /// Join this server once the game is up (host[:port]).
        #[arg(long)]
        connect: Option<String>,
        /// Print what would run without starting anything.
        #[arg(long)]
        dry_run: bool,
        /// Plain single player with your own saves and no AmericanM client.
        /// Without it, the game starts as a sandbox session with an empty
        /// data folder of its own.
        #[arg(long, conflicts_with = "connect")]
        single_player: bool,
        /// Reverse-engineering aid: find the player's transform in memory
        /// (Ctrl+Shift+F1..F5 in game; see docs/m1-probe.md).
        #[arg(long, conflicts_with = "single_player")]
        probe: bool,
        /// The game's language (a code such as en, de, pl, or `system`),
        /// put into the game's own language setting. Saved in the
        /// launcher's configuration for the next launches.
        #[arg(long, conflicts_with = "single_player")]
        language: Option<String>,
    },
    /// Server browser: favourites, recent servers, queries.
    Servers {
        #[command(subcommand)]
        what: ServersCmd,
    },
    /// Join a server without the game (for testing servers and scripts):
    /// chat with stdin lines, `/command` for commands.
    Connect { address: String },
    /// Emulated second player for testing sync on one PC: joins with a
    /// throwaway key, walks a circle round `--around x,y,z`, then round the
    /// first other player it receives (unless `--fixed`), printing them.
    /// `--car <model>` drives a car of that model (name or 0x hash) instead,
    /// as a networked entity. `--speed` sets the metres a second: 1.5 on
    /// foot and 8 in a car when not given (the tour sets its own).
    Bot {
        address: String,
        #[arg(long, default_value = "Bot")]
        name: String,
        #[arg(long, default_value_t = 6.0)]
        radius: f32,
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
        around: [f32; 3],
        #[arg(long)]
        fixed: bool,
        #[arg(long, value_parser = parse_model)]
        car: Option<u32>,
        #[arg(long, conflicts_with = "tour", value_parser = parse_speed)]
        speed: Option<f32>,
        /// Two minutes of standing, turning, walking, jogging, sprinting
        /// and hopping round `--around` (printing when each starts), then
        /// leave. For testing sync between two PCs.
        #[arg(long, conflicts_with = "car")]
        tour: bool,
        /// Hop every this many seconds while walking, sending jump and
        /// landing actions (the tour sends them with its hops).
        #[arg(long, conflicts_with_all = ["tour", "car"], value_parser = parse_jump_every)]
        jump_every: Option<f32>,
        /// Die every this many seconds (lying still, health 0, for
        /// [`bot::DEAD_FOR`]), then come back: shows deaths in the games.
        #[arg(long, conflicts_with_all = ["tour", "car"], value_parser = parse_jump_every)]
        die_every: Option<f32>,
        /// Hold back each datagram the bot sends this many milliseconds.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(..=10_000))]
        delay: u32,
        /// Vary the delay by up to this many milliseconds either way.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(..=10_000))]
        jitter: u32,
        /// Drop this percent of the datagrams the bot sends.
        #[arg(long, default_value_t = 0.0, value_parser = parse_percent)]
        loss: f32,
        /// Hold this percent back 60 ms more, so later ones overtake them.
        #[arg(long, default_value_t = 0.0, value_parser = parse_percent)]
        reorder: f32,
        /// The same seed gives the same delays, losses and reorders.
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Write every other player's state received to this CSV file.
        #[arg(long)]
        log: Option<PathBuf>,
    },
    /// Many bots in one place, for measuring a server: each walks its own
    /// small circle within `--spread` metres of `--around`, sending 20
    /// states a second (through a bad network if asked). Prints what they
    /// received and, with `--metrics host:port`, the server's tick time,
    /// traffic and drops. Run it against your own server only.
    Load {
        address: String,
        #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u16).range(1..=1024))]
        bots: u16,
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
        around: [f32; 3],
        #[arg(long, default_value_t = 30.0)]
        spread: f32,
        /// Seconds to measure, after all bots joined.
        #[arg(long, default_value_t = 30)]
        secs: u64,
        /// The server's `[metrics]` address.
        #[arg(long)]
        metrics: Option<std::net::SocketAddr>,
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(..=10_000))]
        delay: u32,
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(..=10_000))]
        jitter: u32,
        #[arg(long, default_value_t = 0.0, value_parser = parse_percent)]
        loss: f32,
        #[arg(long, default_value_t = 0.0, value_parser = parse_percent)]
        reorder: f32,
        #[arg(long, default_value_t = 1)]
        seed: u64,
    },
    /// Run one server console command remotely (RCON) and print its output.
    /// The password comes from the AMERICANM_RCON_PASSWORD environment
    /// variable. Address: host[:port], port 30121 by default.
    Rcon {
        address: String,
        #[arg(required = true, num_args = 1.., trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Update AmericanM itself from its signed GitHub releases. Without
    /// `--install` it only says whether there is a newer version.
    Update {
        /// Download, verify and install the newer version.
        #[arg(long)]
        install: bool,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    Show,
    GameDir {
        dir: PathBuf,
    },
    /// auto (follow the GPU: VODKA on NVIDIA, larp on AMD), amd, nvidia (larp) or vodka.
    Layer {
        choice: String,
    },
    /// validated (default) or latest.
    Channel {
        channel: String,
    },
    /// auto, series-x or series-s.
    Console {
        console: String,
    },
    Name {
        name: String,
    },
    /// The game's language in AmericanM sessions: a code (en, de, fr, pl,
    /// ...), `system` to follow Windows' regional format, or `--clear` to
    /// leave the game's own setting alone.
    Language {
        language: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// Use a larp.exe you built or unpacked yourself (`--clear` to stop).
    CustomLarp {
        path: Option<PathBuf>,
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum LayerCmd {
    /// Installed and available versions of both layers, and upstream heads.
    Status {
        #[arg(long)]
        pre: bool,
    },
    /// Install a release (default: what the update channel offers).
    Install {
        #[arg(long)]
        layer: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        pre: bool,
    },
    /// Go back to the previously used version.
    Rollback {
        #[arg(long)]
        layer: Option<String>,
    },
}

#[derive(Subcommand)]
enum ServersCmd {
    /// Favourites and recent servers, queried now.
    List,
    /// Servers on the public master list, queried now.
    Public {
        /// Master list (`host` or `host:port`); saved as the default.
        #[arg(long)]
        master: Option<String>,
    },
    Query {
        address: String,
    },
    Add {
        address: String,
    },
    Remove {
        address: String,
    },
}

struct Ctx {
    paths: Paths,
    cfg: Config,
}

impl Ctx {
    fn load() -> Result<Self> {
        let paths = Paths::discover()?;
        let cfg = Config::load(&paths.config_file())?;
        Ok(Self { paths, cfg })
    }
    fn save(&self) -> Result<()> {
        Ok(self.cfg.save(&self.paths.config_file())?)
    }
    fn game(&self, dir: Option<&Path>) -> Result<am_game::GameInstall> {
        let dir = match dir
            .map(Path::to_owned)
            .or_else(|| self.cfg.game_dir.clone())
        {
            Some(d) => d,
            None => am_game::candidate_dirs()
                .into_iter()
                .next()
                .context("no game folder configured: `americanm config game-dir <folder>`")?,
        };
        Ok(am_game::GameInstall::inspect(
            &dir,
            Some(&self.paths.root.join("exe-hash.toml")),
        )?)
    }
    fn layer(
        &self,
        explicit: Option<&str>,
        rec: Option<&am_gpu::Recommendation>,
    ) -> Result<LayerId> {
        if let Some(s) = explicit {
            return LayerId::parse(s)
                .with_context(|| format!("unknown layer {s}: amd, nvidia or vodka"));
        }
        am_translation::resolve(self.cfg.layer, rec)
            .context("no layer selected and none recommended for this GPU: `americanm config layer amd|nvidia`")
    }
}

/// The folder AmericanM runs from (the launcher with the server, the
/// client DLL and `dotnet\`), which updates replace files in.
fn install_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_owned)
}

/// A build from a release, not from source: `cargo build` puts the
/// launcher under `target\`, which updates must never write into.
fn from_release(dir: &Path) -> bool {
    !dir.components().any(|c| c.as_os_str() == "target")
}

fn self_update(install: bool) -> Result<()> {
    use am_updater::selfupdate;
    let current = am_shared::VERSION;
    let Some(update) = selfupdate::check(current, selfupdate::RELEASE_KEYS)? else {
        println!("AmericanM {current} is the newest version.");
        return Ok(());
    };
    let m = &update.manifest;
    println!(
        "AmericanM {} is out (this is {current}): {}",
        m.version, update.page
    );
    let notes = update.notes.trim();
    if !notes.is_empty() {
        for line in notes.lines().take(20) {
            println!("  {line}");
        }
    }
    if !install {
        println!("`americanm update --install` installs it.");
        return Ok(());
    }
    let dir = install_dir().context("where AmericanM runs from is not known")?;
    if !from_release(&dir) {
        bail!(
            "this AmericanM was built from source ({}): update it with `git pull` and `cargo build --release`",
            dir.display()
        );
    }
    let mb = m.package.size as f64 / (1 << 20) as f64;
    println!("downloading {} ({mb:.1} MB)...", m.package.name);
    let files = selfupdate::install(&update, &dir, |_| {})?;
    println!(
        "AmericanM {} installed ({} files). Start it again to use it.",
        m.version,
        files.len()
    );
    Ok(())
}

fn gpu() -> (Vec<am_gpu::AdapterInfo>, Option<am_gpu::Recommendation>) {
    let list = am_gpu::enumerate().unwrap_or_default();
    let rec = am_gpu::recommend(&list);
    (list, rec)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // What the last update replaced (kept while it was running).
    if let Some(dir) = install_dir().filter(|d| from_release(d)) {
        am_updater::selfupdate::remove_old_files(&dir);
    }
    match &cli.cmd {
        Cmd::Rcon { address, command } => return rcon(address, command),
        Cmd::Update { install } => return self_update(*install),
        _ => {}
    }
    let mut ctx = Ctx::load()?;
    match cli.cmd {
        Cmd::Detect { game_dir } => detect(&ctx, game_dir.as_deref()),
        Cmd::Config { what } => config(&mut ctx, what),
        Cmd::Layer { what } => layer(&ctx, what),
        Cmd::Launch {
            connect,
            dry_run,
            single_player,
            probe,
            language,
        } => launch(&mut ctx, connect, dry_run, single_player, probe, language),
        Cmd::Servers { what } => servers(&mut ctx, what),
        Cmd::Connect { address } => connect(&mut ctx, &address),
        Cmd::Rcon { .. } | Cmd::Update { .. } => unreachable!("handled above"),
        Cmd::Load {
            address,
            bots,
            around,
            spread,
            secs,
            metrics,
            delay,
            jitter,
            loss,
            reorder,
            seed,
        } => {
            let sa = resolve(&address)?;
            let pinned =
                am_net::known::KnownServers::load(&ctx.paths.known_servers_file())?.get(&address);
            load::run(
                &runtime()?,
                sa,
                pinned,
                load::Options {
                    bots: usize::from(bots),
                    around,
                    spread,
                    secs,
                    impair: netem::Impair {
                        delay_ms: delay,
                        jitter_ms: jitter,
                        loss,
                        reorder,
                        seed,
                    },
                    metrics,
                },
            )
        }
        Cmd::Bot {
            address,
            name,
            radius,
            around,
            fixed,
            car,
            speed,
            tour,
            jump_every,
            die_every,
            delay,
            jitter,
            loss,
            reorder,
            seed,
            log,
        } => {
            let sa = resolve(&address)?;
            let pinned =
                am_net::known::KnownServers::load(&ctx.paths.known_servers_file())?.get(&address);
            bot::run(
                &runtime()?,
                sa,
                pinned,
                bot::Options {
                    name,
                    radius,
                    around,
                    fixed,
                    car,
                    speed,
                    tour,
                    jump_every,
                    die_every,
                    impair: netem::Impair {
                        delay_ms: delay,
                        jitter_ms: jitter,
                        loss,
                        reorder,
                        seed,
                    },
                    log,
                },
            )
        }
    }
}

fn detect(ctx: &Ctx, dir: Option<&Path>) -> Result<()> {
    match ctx.game(dir) {
        Ok(g) => {
            println!(
                "Game       {} {} ({})",
                g.config.display_name,
                g.config.package_version,
                g.dir.display()
            );
            match g.build {
                Some(b) => println!("Build      {} (known)", b.label),
                None => println!("Build      unknown {}", &g.exe_blake3[..16]),
            }
            for i in &g.issues {
                println!("  ! {i}");
            }
        }
        Err(e) => println!("Game       not found: {e}"),
    }
    let (list, rec) = gpu();
    for (i, a) in list.iter().enumerate() {
        let caps = a.caps.map_or("no D3D12 device".to_owned(), |c| {
            format!(
                "mesh tier {}, raytracing {}, SM {}.{}",
                c.mesh_shader_tier,
                c.raytracing_tier,
                c.shader_model >> 4,
                c.shader_model & 0xf
            )
        });
        println!(
            "GPU {i}      {} | {:.1} GB | driver {} | {caps}{}",
            a.name,
            a.vram_gib(),
            a.driver_version.as_deref().unwrap_or("?"),
            if a.software { " | software" } else { "" }
        );
    }
    match &rec {
        Some(r) => {
            println!(
                "Suggested  {} on GPU {} as {:?}{}",
                r.layer.map_or("none".into(), |l| format!("{l:?} layer")),
                r.adapter,
                r.console,
                if r.supported { "" } else { " (UNSUPPORTED)" }
            );
            for n in &r.notes {
                println!("  ! {n}");
            }
        }
        None => println!("Suggested  nothing: no hardware graphics adapter found"),
    }
    match am_translation::resolve(ctx.cfg.layer, rec.as_ref()) {
        Some(l) => {
            let how = if ctx.cfg.layer == LayerChoice::Auto {
                "automatic"
            } else {
                "chosen by you"
            };
            println!("Selected   {} ({how})", l.spec().name);
            if let Some(a) = rec.as_ref().and_then(|r| list.get(r.adapter)) {
                for n in am_translation::compatibility_notes(l, a) {
                    println!("  ! {n}");
                }
            }
        }
        None => println!("Selected   none"),
    }
    Ok(())
}

fn config(ctx: &mut Ctx, what: ConfigCmd) -> Result<()> {
    match what {
        ConfigCmd::Show => {
            println!("{}", ctx.paths.config_file().display());
            print!("{}", toml_show(&ctx.cfg));
            return Ok(());
        }
        ConfigCmd::GameDir { dir } => {
            let g =
                am_game::GameInstall::inspect(&dir, Some(&ctx.paths.root.join("exe-hash.toml")))?;
            println!("{} {}", g.config.display_name, g.config.package_version);
            ctx.cfg.game_dir = Some(dir);
        }
        ConfigCmd::Layer { choice } => {
            ctx.cfg.layer = match choice.to_ascii_lowercase().as_str() {
                "auto" => LayerChoice::Auto,
                s => match LayerId::parse(s) {
                    Some(LayerId::Amd) => LayerChoice::Amd,
                    Some(LayerId::Nvidia) => LayerChoice::Nvidia,
                    Some(LayerId::Vodka) => LayerChoice::Vodka,
                    None => bail!("auto, amd, nvidia or vodka"),
                },
            }
        }
        ConfigCmd::Channel { channel } => {
            ctx.cfg.update_channel = match channel.as_str() {
                "validated" => UpdateChannel::Validated,
                "latest" => UpdateChannel::Latest,
                _ => bail!("validated or latest"),
            }
        }
        ConfigCmd::Console { console } => {
            ctx.cfg.console = match console.as_str() {
                "auto" => ConsoleProfile::Auto,
                "series-x" => ConsoleProfile::SeriesX,
                "series-s" => ConsoleProfile::SeriesS,
                _ => bail!("auto, series-x or series-s"),
            }
        }
        ConfigCmd::Name { name } => {
            am_protocol::valid_name(&name)?;
            ctx.cfg.player_name = Some(name);
        }
        ConfigCmd::Language { language, clear } => {
            ctx.cfg.language = if clear {
                None
            } else {
                Some(parse_language(
                    &language.context("give a language code, `system`, or --clear")?,
                )?)
            };
        }
        ConfigCmd::CustomLarp { path, clear } => {
            if clear {
                ctx.cfg.custom_layer_exe = None;
            } else {
                let p = path.context("give the path to larp.exe, or --clear")?;
                anyhow::ensure!(p.is_file(), "{} does not exist", p.display());
                ctx.cfg.custom_layer_exe = Some(p);
            }
        }
    }
    ctx.save()?;
    println!("saved");
    Ok(())
}

fn toml_show(cfg: &Config) -> String {
    format!(
        "game_dir = {:?}\nlayer = {:?}\nupdate_channel = {:?}\nconsole = {:?}\nplayer_name = {:?}\nlanguage = {:?}\ncustom_layer_exe = {:?}\nfavourites = {:?}\n",
        cfg.game_dir,
        cfg.layer,
        cfg.update_channel,
        cfg.console,
        cfg.player_name,
        cfg.language,
        cfg.custom_layer_exe,
        cfg.favourites
    )
}

fn layer(ctx: &Ctx, what: LayerCmd) -> Result<()> {
    let m = Manager::new(ctx.paths.clone());
    match what {
        LayerCmd::Status { pre } => {
            for id in LayerId::ALL {
                let spec = id.spec();
                println!("{} — {}", spec.name, spec.upstream_url());
                let releases = am_updater::github::releases(spec.owner, spec.repo, 30)?;
                let s = m.update_status(id, &releases, ctx.cfg.update_channel, pre)?;
                println!(
                    "  installed        {}",
                    s.installed.as_deref().unwrap_or("-")
                );
                let show = |r: &Option<am_translation::ReleaseInfo>| {
                    r.as_ref().map_or("-".to_owned(), |r| {
                        format!(
                            "{} ({}, {:.0} MB{}{})",
                            r.tag,
                            r.published_at.as_deref().unwrap_or("?"),
                            r.size as f64 / 1e6,
                            if r.prerelease { ", pre-release" } else { "" },
                            if r.validated {
                                ", validated"
                            } else {
                                ", untested by AmericanM"
                            }
                        )
                    })
                };
                println!("  newest           {}", show(&s.newest));
                println!("  newest validated {}", show(&s.newest_validated));
                println!("  update offered   {}", show(&s.offer));
                if let Ok(c) = am_updater::github::head_commit(spec.owner, spec.repo, spec.branch) {
                    println!(
                        "  upstream head    {} {} {}",
                        &c.sha[..7],
                        c.date,
                        c.summary
                    );
                }
            }
            if let Some(p) = &ctx.cfg.custom_layer_exe {
                println!("custom larp.exe in use: {}", p.display());
            }
        }
        LayerCmd::Install { layer, tag, pre } => {
            let (_, rec) = gpu();
            let id = ctx.layer(layer.as_deref(), rec.as_ref())?;
            let spec = id.spec();
            let releases = am_updater::github::releases(spec.owner, spec.repo, 30)?;
            let release = match &tag {
                Some(t) => releases
                    .iter()
                    .find(|r| &r.tag_name == t)
                    .with_context(|| format!("{t} not found upstream"))?,
                None => {
                    let s = m.update_status(id, &releases, ctx.cfg.update_channel, pre)?;
                    let offer = s.offer.context(match ctx.cfg.update_channel {
                        UpdateChannel::Validated => {
                            "nothing to install on the validated channel (no newer validated release); \
                             pick a release with --tag, or `americanm config channel latest`"
                        }
                        UpdateChannel::Latest => "already up to date",
                    })?;
                    releases.iter().find(|r| r.tag_name == offer.tag).unwrap()
                }
            };
            let asset = spec
                .pick_asset(release)
                .context("release has no Windows package")?;
            if !am_translation::is_validated(id, &release.tag_name, asset.sha256()) {
                println!(
                    "note: {} has not been validated by AmericanM; your previous version stays installed for `layer rollback`.",
                    release.tag_name
                );
            }
            println!(
                "downloading {} ({:.0} MB)",
                asset.name,
                asset.size as f64 / 1e6
            );
            let total = asset.size.max(1);
            let mut last = 0;
            let inst = m.install(id, release, |done| {
                let pct = done * 100 / total;
                if pct >= last + 10 {
                    last = pct;
                    eprint!("{pct}% ");
                }
            })?;
            eprintln!();
            println!("installed {} at {}", release.tag_name, inst.root.display());
        }
        LayerCmd::Rollback { layer } => {
            let (_, rec) = gpu();
            let id = ctx.layer(layer.as_deref(), rec.as_ref())?;
            println!("now using {}", m.rollback(id)?);
        }
    }
    Ok(())
}

fn launch(
    ctx: &mut Ctx,
    connect: Option<String>,
    dry_run: bool,
    single_player: bool,
    probe: bool,
    language: Option<String>,
) -> Result<()> {
    if let Some(l) = language {
        ctx.cfg.language = Some(parse_language(&l)?);
        if !dry_run {
            ctx.save()?;
        }
    }
    let game = ctx.game(None)?;
    let (_, rec) = gpu();
    let id = ctx.layer(None, rec.as_ref())?;
    let m = Manager::new(ctx.paths.clone());
    let inst = match &ctx.cfg.custom_layer_exe {
        Some(p) => Manager::custom(id, p)?,
        None => m.installed(id)?.with_context(|| {
            format!(
                "{} is not installed: `americanm layer install`",
                id.spec().name
            )
        })?,
    };
    let console = am_translation::console_for(ctx.cfg.console, rec.as_ref());

    let mode = if single_player {
        am_translation::Mode::SinglePlayer
    } else {
        am_translation::Mode::Multiplayer
    };
    let mut session = Vec::new();
    let mut loading = None;
    if !single_player {
        // A session starts without story progress (see `clear_story_saves`).
        let sandbox = ctx.paths.sandbox_data(inst.layer.key());
        match am_translation::clear_story_saves(&sandbox) {
            Ok(0) => {}
            Ok(n) => println!("removed {n} story save(s) from the session data"),
            Err(e) => println!(
                "warning: could not clear story saves in {}: {e}",
                sandbox.display()
            ),
        }
        session.push(("AMERICANM_SESSION".to_owned(), "1".to_owned()));
        session.push((
            "AMERICANM_HOME".to_owned(),
            ctx.paths.root.display().to_string(),
        ));
        session.push(("AMERICANM_GAME_BUILD".to_owned(), game.exe_blake3.clone()));
        // The keys are the in-game client's (per situation, keybinds.txt);
        // the layer keeps the mouse camera and binds no key: a controls file
        // with every action unbound (LarpCity's larp), and for larp-amd
        // builds its bindings-only mode with an empty bindings file.
        std::fs::create_dir_all(ctx.paths.root.join("run"))?;
        let controls = ctx.paths.root.join("run").join("layer-controls.ini");
        std::fs::write(&controls, am_translation::UNBOUND_CONTROLS)?;
        session.push(("LARP_CONTROLS".to_owned(), "mnk".to_owned()));
        session.push((
            "LARP_CONTROLS_INI".to_owned(),
            controls.display().to_string(),
        ));
        let keys = ctx.paths.root.join("run").join("layer-keys.ini");
        std::fs::write(&keys, "# Keys are AmericanM's: see keybinds.txt.\n")?;
        session.push(("LARP_MNK".to_owned(), "1".to_owned()));
        session.push(("LARP_BINDINGS_ONLY".to_owned(), "1".to_owned()));
        session.push(("LARP_MNK_BINDINGS".to_owned(), keys.display().to_string()));
        if let Some(l) = &ctx.cfg.language {
            session.push((am_shared::language::ENV.to_owned(), l.clone()));
        }
        if let Some(m) = &ctx.cfg.master {
            session.push(("AMERICANM_MASTER".to_owned(), am_net::master::with_port(m)));
        }
        if probe {
            session.push(("AMERICANM_PROBE".to_owned(), "1".to_owned()));
        }
        let run_dir = ctx.paths.root.join("run");
        std::fs::create_dir_all(&run_dir)?;
        let file = run_dir.join("loading.txt");
        std::fs::write(&file, "")?;
        session.push((
            am_shared::loading::ENV.to_owned(),
            file.display().to_string(),
        ));
        loading = Some(file);
    }
    if let Some(addr) = &connect {
        let sa = resolve(addr)?;
        session.push(("AMERICANM_SERVER".into(), sa.to_string()));
        if let Some(n) = &ctx.cfg.player_name {
            session.push(("AMERICANM_NAME".into(), n.clone()));
        }
        ctx.cfg.note_recent(addr);
        ctx.save()?;
    }
    let mut plan = LaunchPlan::new(&inst, &ctx.paths, &game.executable, console, mode, session);
    // Short of commit memory, replaying every pipeline the layer ever made
    // can run Windows out of it and hang the graphics driver.
    let free = am_gpu::free_commit();
    if am_gpu::lazy_pipelines_advised(free) {
        println!(
            "note      only {:.1} GB of memory (RAM + pagefile) free: pipelines are built as they are used; a bigger pagefile avoids this",
            free.unwrap_or(0) as f64 / (1u64 << 30) as f64
        );
        plan.defaults
            .push(("LARP_LAZY_PIPELINES".into(), "1".into()));
    }

    // The in-game client ships beside this launcher.
    let dll = std::env::current_exe()?.with_file_name(CLIENT_DLL);
    let mods = inst.mods_dir();
    println!(
        "layer     {} {}",
        id.spec().name,
        inst.version
            .as_ref()
            .map_or("(custom build)", |v| v.tag.as_str())
    );
    println!("program   {}", plan.program.display());
    println!("args      {}", plan.args.join(" "));
    println!("mode      {mode:?}");
    for (k, v) in &plan.env {
        println!("env       {k}={v}");
    }
    for (k, v) in &plan.defaults {
        println!("env       {k}={v} (unless already set)");
    }
    println!("client    {} -> {}", dll.display(), mods.display());
    if dry_run {
        return Ok(());
    }
    if single_player {
        // The client in a shared mods folder stays inert without
        // AMERICANM_SESSION, so nothing needs removing.
    } else if dll.is_file() {
        std::fs::create_dir_all(&mods)?;
        let dest = mods.join(CLIENT_DLL);
        // A game already running (a second player on this PC) holds the
        // copy open; an identical one is left as it is.
        let same = std::fs::read(&dest).ok() == Some(std::fs::read(&dll)?);
        if !same {
            std::fs::copy(&dll, &dest).with_context(|| {
                format!(
                    "copying the client into {} (is another game still running an older client?)",
                    mods.display()
                )
            })?;
        }
    } else {
        println!(
            "warning: {CLIENT_DLL} not found beside the launcher; starting without the AmericanM client"
        );
    }
    let started_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut child = match &loading {
        Some(file) => spawn_reporting(&plan, file)?,
        None => plan.spawn()?,
    };
    println!("started (pid {}); waiting for the game to exit", child.id());
    let status = child.wait()?;
    println!("game exited: {status}");
    for report in am_shared::crash::since(&ctx.paths.root.join("logs"), started_at) {
        println!("crash report: {}", report.display());
    }
    Ok(())
}

fn parse_language(s: &str) -> Result<String> {
    am_shared::language::normalise(s)
        .with_context(|| format!("{s:?}: give a language code such as en, de, fr, pl, or `system`"))
}

fn resolve(addr: &str) -> Result<SocketAddr> {
    resolve_port(addr, DEFAULT_PORT)
}

fn resolve_port(addr: &str, port: u16) -> Result<SocketAddr> {
    let with_port = if addr
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        addr.to_owned()
    } else {
        format!("{addr}:{port}")
    };
    with_port
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("cannot resolve {addr}"))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn servers(ctx: &mut Ctx, what: ServersCmd) -> Result<()> {
    match what {
        ServersCmd::Add { address } => {
            resolve(&address)?;
            if !ctx.cfg.favourites.contains(&address) {
                ctx.cfg.favourites.push(address);
            }
            ctx.save()?;
        }
        ServersCmd::Remove { address } => {
            ctx.cfg.favourites.retain(|a| a != &address);
            ctx.save()?;
        }
        ServersCmd::Query { address } => list_servers(ctx, &[address])?,
        ServersCmd::Public { master } => {
            if let Some(m) = master {
                ctx.cfg.master = Some(m);
                ctx.save()?;
            }
            let Some(m) = ctx.cfg.master.as_deref().map(am_net::master::with_port) else {
                anyhow::bail!(
                    "no master list set: `americanm servers public --master <host[:port]>`"
                );
            };
            let found = runtime()?.block_on(am_net::master::list(&m))?;
            println!("{} server(s) on {m}", found.len());
            let addrs: Vec<String> = found.iter().map(ToString::to_string).collect();
            list_servers(ctx, &addrs)?;
        }
        ServersCmd::List => {
            let mut all = ctx.cfg.favourites.clone();
            all.extend(
                ctx.cfg
                    .recent
                    .iter()
                    .filter(|a| !ctx.cfg.favourites.contains(a))
                    .cloned(),
            );
            if all.is_empty() {
                println!("no favourite or recent servers: `americanm servers add <host[:port]>`");
            }
            list_servers(ctx, &all)?;
        }
    }
    Ok(())
}

fn list_servers(ctx: &Ctx, addrs: &[String]) -> Result<()> {
    let known = am_net::known::KnownServers::load(&ctx.paths.known_servers_file())?;
    let rt = runtime()?;
    rt.block_on(async {
        let mut tasks = Vec::new();
        for a in addrs {
            let pin = known.get(a);
            let a = a.clone();
            tasks.push(tokio::spawn(async move {
                let r = match resolve(&a) {
                    Ok(sa) => am_client_core::query(sa, pin)
                        .await
                        .map_err(anyhow::Error::from),
                    Err(e) => Err(e),
                };
                (a, r)
            }));
        }
        for t in tasks {
            let (a, r) = t.await?;
            let fav = if ctx.cfg.favourites.contains(&a) {
                "*"
            } else {
                " "
            };
            match r {
                Ok((i, _, rtt)) => println!(
                    "{fav} {a:<28} {:<32} {:>4}/{:<4} {:>4} ms{}",
                    i.name,
                    i.players,
                    i.max_players,
                    rtt.as_millis(),
                    if i.locked { "  locked" } else { "" }
                ),
                Err(e) => println!("{fav} {a:<28} unreachable: {e}"),
            }
        }
        Ok(())
    })
}

fn connect(ctx: &mut Ctx, address: &str) -> Result<()> {
    let name = ctx
        .cfg
        .player_name
        .clone()
        .context("set a name first: `americanm config name <name>`")?;
    let sa = resolve(address)?;
    let identity = am_net::identity::Identity::load_or_create(&ctx.paths.identity_file())?;
    let mut known = am_net::known::KnownServers::load(&ctx.paths.known_servers_file())?;
    let pinned = known.get(address);
    let rt = runtime()?;
    let password = std::env::var("AMERICANM_PASSWORD").ok();
    rt.block_on(async {
        let mut s = am_client_core::join_with(
            &am_client_core::JoinOptions { addr: sa, name, password, game_build: None, pinned },
            &identity,
            |text| println!("server: {text}"),
        )
        .await?;
        if s.connected.first_contact {
            known.pin(address, &s.connected.fingerprint)?;
            println!("first visit: pinned server certificate {}", hex::encode(&s.connected.fingerprint[..8]));
        }
        ctx.cfg.note_recent(address);
        ctx.save()?;
        println!("joined {} as player {} ({} others online)", s.info.name, s.player_id, s.players.len().saturating_sub(1));
        let n = s.sync_resources(&ctx.paths.resource_cache()).await?;
        println!("{} resources, {n} files downloaded", s.resources.len());

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut names: std::collections::HashMap<u32, String> = s.players.iter().map(|p| (p.id, p.name.clone())).collect();
        // Control messages are read in their own task and handed over on a
        // channel: a frame read is not cancel-safe, so it must never be a
        // `select!` branch that another branch can interrupt mid-frame.
        let control = s.control_sender();
        let conn = s.conn.clone();
        let (mtx, mut mrx) = tokio::sync::mpsc::unbounded_channel();
        let reader = tokio::spawn(async move {
            loop {
                let m = s.next().await;
                let last = !matches!(m, Ok(Some(_)));
                if mtx.send(m).is_err() || last {
                    break;
                }
            }
            s
        });
        loop {
            tokio::select! {
                line = rx.recv() => {
                    let Some(line) = line else { break };
                    let line = line.trim().to_owned();
                    if line.is_empty() { continue }
                    if line == "/quit" { break }
                    let msg = match line.strip_prefix('/') {
                        Some(cmd) => am_protocol::ClientMsg::Command { line: cmd.to_owned() },
                        None => am_protocol::ClientMsg::Chat { text: line },
                    };
                    control.send(&msg).await?;
                }
                msg = mrx.recv() => {
                    use am_protocol::ServerMsg as M;
                    let Some(msg) = msg else { println!("disconnected"); break };
                    match msg? {
                        None => { println!("disconnected"); break }
                        Some(M::Chat { from, text }) => {
                            let who = from.map_or("server".to_owned(), |id| names.get(&id).cloned().unwrap_or(id.to_string()));
                            println!("<{who}> {text}");
                        }
                        Some(M::PlayerJoined(p)) => { println!("* {} joined", p.name); names.insert(p.id, p.name); }
                        Some(M::PlayerLeft { id, reason }) => println!("* {} left ({reason})", names.remove(&id).unwrap_or(id.to_string())),
                        Some(M::Notify { text }) => println!("! {text}"),
                        Some(M::Kicked { reason }) => { println!("kicked: {reason}"); break }
                        Some(M::Event { name, args }) => println!("event {name} {:?}", am_protocol::value::decode_list(&args)),
                        Some(M::ResourceStarted(r)) => {
                            println!("resource {} started", r.name);
                            for f in &r.files {
                                am_client_core::fetch_file(&conn, &ctx.paths.resource_cache(), &f.blake3, f.size, &f.path).await?;
                            }
                        }
                        Some(M::ResourceStopped { name }) => println!("resource {name} stopped"),
                        Some(other) => println!("{other:?}"),
                    }
                }
            }
        }
        conn.close(0u32.into(), b"bye");
        if let Ok(s) = reader.await {
            s.close("bye").await;
        }
        Ok(())
    })
}

/// A model: its name, or its model key as `0x` hex.
fn parse_model(s: &str) -> std::result::Result<u32, String> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).map_err(|e| e.to_string()),
        None if !s.is_empty() => Ok(am_protocol::model_key(s)),
        None => Err("empty model".into()),
    }
}

/// Metres a second: above 0, at most 100.
fn parse_speed(s: &str) -> std::result::Result<f32, String> {
    match s.parse::<f32>() {
        Ok(v) if v > 0.0 && v <= 100.0 => Ok(v),
        Ok(_) => Err("a speed is above 0 and at most 100 m/s".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn parse_jump_every(s: &str) -> std::result::Result<f32, String> {
    match s.parse::<f32>() {
        Ok(v) if (1.0..=3600.0).contains(&v) => Ok(v),
        Ok(_) => Err("between 1 and 3600 seconds".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn parse_percent(s: &str) -> std::result::Result<f32, String> {
    match s.parse::<f32>() {
        Ok(v) if (0.0..=100.0).contains(&v) => Ok(v),
        Ok(_) => Err("a percent is from 0 to 100".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn parse_point(s: &str) -> std::result::Result<[f32; 3], String> {
    let v: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>().map_err(|e| e.to_string()))
        .collect::<std::result::Result<_, _>>()?;
    <[f32; 3]>::try_from(v).map_err(|_| "expected x,y,z".into())
}

/// Starts the game with the layer's output read by us: every line is
/// passed on to our own output unchanged, and the lines that mark a
/// loading step are appended to `file` for the loading screen.
fn spawn_reporting(plan: &LaunchPlan, file: &Path) -> Result<std::process::Child> {
    use std::process::Stdio;
    let mut child = plan
        .command()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", plan.program.display()))?;
    let out = std::sync::Arc::new(std::sync::Mutex::new(
        std::fs::OpenOptions::new().append(true).open(file)?,
    ));
    fn pump<R: std::io::Read + Send + 'static>(
        from: R,
        to_err: bool,
        out: std::sync::Arc<std::sync::Mutex<std::fs::File>>,
    ) {
        std::thread::spawn(move || {
            use std::io::Write;
            let mut r = std::io::BufReader::new(from);
            let mut raw = Vec::new();
            // Lines as bytes: the layer may print text that is not UTF-8.
            while r.read_until(b'\n', &mut raw).is_ok_and(|n| n > 0) {
                if to_err {
                    let _ = std::io::stderr().write_all(&raw);
                } else {
                    let _ = std::io::stdout().write_all(&raw);
                }
                if let Some(step) =
                    am_shared::loading::from_layer_line(&String::from_utf8_lossy(&raw))
                    && let Ok(mut f) = out.lock()
                {
                    let _ = writeln!(f, "{}", step.encode());
                }
                raw.clear();
            }
        });
    }
    if let Some(o) = child.stdout.take() {
        pump(o, false, out.clone());
    }
    if let Some(e) = child.stderr.take() {
        pump(e, true, out);
    }
    Ok(child)
}

const RCON_PORT: u16 = 30121;
const RCON_PASSWORD_ENV: &str = "AMERICANM_RCON_PASSWORD";

/// `americanm rcon`: one command, its output on stdout.
fn rcon(address: &str, command: &[String]) -> Result<()> {
    let password = std::env::var(RCON_PASSWORD_ENV)
        .ok()
        .filter(|p| !p.is_empty())
        .with_context(|| format!("set {RCON_PASSWORD_ENV} to the server's rcon password"))?;
    let addr = resolve_port(address, RCON_PORT)?;
    // Words with spaces stay one argument on the server, as typed.
    let line = command
        .iter()
        .map(|w| {
            if w.is_empty() || w.contains(char::is_whitespace) {
                format!("\"{w}\"")
            } else {
                w.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let (status, lines) = runtime()?.block_on(am_net::rcon::send(
        addr,
        &password,
        &line,
        std::time::Duration::from_secs(40),
    ))?;
    for l in &lines {
        println!("{l}");
    }
    match status {
        am_net::rcon::Status::Ok => Ok(()),
        s => bail!("rcon {}", s.as_str()),
    }
}
