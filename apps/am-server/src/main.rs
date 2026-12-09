//! `americanm-server [--dir <folder>] [--init]`
//!
//! Reads `<folder>\server.toml`, starts, and reads console commands from
//! standard input (`help` lists them).

use std::io::BufRead;
use std::path::PathBuf;

use am_server::{Inbound, ServerConfig, config};
use clap::Parser;

#[derive(Parser)]
#[command(version, about = "AmericanM dedicated server")]
struct Args {
    /// Server folder: server.toml, resources, certificate, bans.
    #[arg(long, default_value = ".")]
    dir: PathBuf,
    /// Write an example server.toml and `hello` resource, then exit.
    #[arg(long)]
    init: bool,
}

const HELLO_MANIFEST: &str = "version = \"1.0.0\"\ndescription = \"The first resource\"\n\n[server]\nscripts = [\"server.lua\"]\n";
const HELLO_SERVER: &str = r#"RegisterCommand("hello", function(source, args)
    print("Hello from AmericanM!")
    if source ~= 0 then
        SendChatMessage(source, "Hello, " .. GetPlayerName(source) .. "!")
    end
end)

AddEventHandler("playerJoining", function()
    SendChatMessage(-1, GetPlayerName(source) .. " joined")
end)
"#;

fn main() -> anyhow::Result<()> {
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    // The console log as always, plus a copy of each RCON command's lines
    // for its reply.
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        ))
        .with(am_server::capture::layer())
        .init();
    let args = Args::parse();
    let cfg_path = args.dir.join("server.toml");
    am_shared::crash::install_panic_hook("AmericanM server", args.dir.join("logs"));
    if args.init {
        anyhow::ensure!(!cfg_path.exists(), "{} already exists", cfg_path.display());
        std::fs::create_dir_all(args.dir.join("resources/hello"))?;
        std::fs::write(&cfg_path, config::EXAMPLE)?;
        std::fs::write(
            args.dir.join("resources/hello/resource.toml"),
            HELLO_MANIFEST,
        )?;
        std::fs::write(args.dir.join("resources/hello/server.lua"), HELLO_SERVER)?;
        println!(
            "Wrote {} and resources/hello. Edit it, then start without --init.",
            cfg_path.display()
        );
        return Ok(());
    }
    let cfg = ServerConfig::load(&cfg_path)?;
    let server = am_server::start(cfg, &args.dir)?;
    let console = server.inbound.clone();
    std::thread::Builder::new()
        .name("console".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if console.send(Inbound::Console(line)).is_err() {
                    break;
                }
            }
        })?;
    server.wait();
    Ok(())
}
