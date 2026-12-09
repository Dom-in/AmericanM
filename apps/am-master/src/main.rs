//! `americanm-master`: the public server list (`am_net::master`).
//!
//! Servers send a heartbeat every 30 s; a new address is listed once it
//! answers a game-protocol query; the menu fetches the list and asks each
//! server for its details itself.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use am_net::master::{self, Beat, Registry, Request};
use clap::Parser;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

#[derive(Parser)]
#[command(version, about = "AmericanM master server list")]
struct Args {
    /// TCP address to listen on.
    #[arg(long, default_value = "0.0.0.0:30110")]
    bind: SocketAddr,
}

/// Connections served at once; more wait.
const CONNECTIONS: usize = 256;
/// New servers checked at once.
const CHECKS: usize = 32;
/// Time a client has to send its request.
const READ_TIME: Duration = Duration::from_secs(5);

struct State {
    registry: Mutex<Registry>,
    checks: Semaphore,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();
    let listener = TcpListener::bind(args.bind).await?;
    tracing::info!("master list on {}", args.bind);
    let state = Arc::new(State {
        registry: Mutex::new(Registry::default()),
        checks: Semaphore::new(CHECKS),
    });
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let (sock, peer) = listener.accept().await?;
        let Ok(slot) = slots.clone().acquire_owned().await else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = serve(sock, peer, &state).await {
                tracing::debug!("{peer}: {e}");
            }
            drop(slot);
        });
    }
}

async fn serve(sock: TcpStream, peer: SocketAddr, state: &Arc<State>) -> std::io::Result<()> {
    let (r, mut w) = sock.into_split();
    let mut line = String::new();
    let mut reader = BufReader::new(r.take(master::MAX_LINE as u64 + 1));
    let read = reader.read_line(&mut line);
    let request = match tokio::time::timeout(READ_TIME, read).await {
        Ok(Ok(_)) if line.len() <= master::MAX_LINE => master::parse(line.trim_end()),
        _ => None,
    };
    let answer = match request {
        None => "ERR bad request\n".to_owned(),
        Some(Request::List) => {
            let list = state.registry.lock().unwrap().list(Instant::now());
            list.iter().map(|a| format!("{a}\n")).collect()
        }
        Some(Request::Heartbeat(port)) => {
            let addr = SocketAddr::new(peer.ip(), port);
            let beat = state
                .registry
                .lock()
                .unwrap()
                .heartbeat(addr, Instant::now());
            match beat {
                Ok(beat) => {
                    if beat == Beat::New {
                        check(addr, state.clone());
                    }
                    format!("OK {}\n", master::INTERVAL.as_secs())
                }
                Err(e) => format!("ERR {}\n", e.as_str()),
            }
        }
    };
    w.write_all(answer.as_bytes()).await?;
    w.shutdown().await
}

/// Lists `addr` if it answers a query as an AmericanM server.
fn check(addr: SocketAddr, state: Arc<State>) {
    tokio::spawn(async move {
        let Ok(_permit) = state.checks.try_acquire() else {
            tracing::debug!("{addr}: busy, checked at its next heartbeat");
            return;
        };
        let answer =
            tokio::time::timeout(Duration::from_secs(5), am_client_core::query(addr, None)).await;
        match answer {
            Ok(Ok((info, _, _))) => {
                let listed = state.registry.lock().unwrap().confirm(addr, Instant::now());
                match listed {
                    Ok(()) => tracing::info!("listed {addr} ({:?})", info.name),
                    Err(e) => tracing::info!("{addr} not listed: {}", e.as_str()),
                }
            }
            _ => tracing::info!("{addr} sent a heartbeat but does not answer queries"),
        }
    });
}
