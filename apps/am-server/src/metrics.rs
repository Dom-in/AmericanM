//! The server's numbers for dashboards (`[metrics]` in `server.toml`): a
//! small read-only HTTP listener with
//!
//! * `GET /metrics`: Prometheus text format (for Prometheus or Grafana),
//! * `GET /metrics.json`: the same as JSON,
//! * `GET /`: a page of its own drawing them (no files from elsewhere).
//!
//! The simulation thread publishes a [`Snapshot`] about once a second; the
//! listener only reads the last one, so a dashboard never touches the
//! simulation. Counters only grow (`_total`); the console's `perf` and
//! `resmon` keep their own intervals.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{info, warn};

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ResourceStat {
    pub name: String,
    /// Lua and JavaScript heap, in bytes.
    pub memory_bytes: u64,
    /// Time its scripts ran, since the server started.
    pub script_seconds_total: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub version: String,
    pub uptime_seconds: f64,
    pub ticks_total: u64,
    pub tick_seconds_total: f64,
    /// The slowest tick since the snapshot before.
    pub tick_max_seconds: f64,
    pub tick_rate: u32,
    pub inbound_messages_total: u64,
    pub network_sent_bytes_total: u64,
    pub network_received_bytes_total: u64,
    /// Datagrams to players the server dropped (queue full or congested).
    pub datagrams_dropped_total: u64,
    pub players: u64,
    pub max_players: u64,
    pub resources: Vec<ResourceStat>,
    /// The server process's CPU time (user and kernel), where known.
    pub cpu_seconds_total: Option<f64>,
    /// Its memory in use (working set; resident set on Linux).
    pub memory_bytes: Option<u64>,
}

pub type SharedSnapshot = Arc<Mutex<Snapshot>>;

/// How often the simulation publishes.
pub const PUBLISH_EVERY: Duration = Duration::from_secs(1);

/// A label value, escaped as the text format asks.
fn label(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// `s` in Prometheus' text format.
pub fn prometheus(s: &Snapshot) -> String {
    let mut out = String::new();
    let mut metric = |name: &str, kind: &str, help: &str, rows: Vec<(String, String)>| {
        out.push_str(&format!("# HELP americanm_{name} {help}\n"));
        out.push_str(&format!("# TYPE americanm_{name} {kind}\n"));
        for (labels, value) in rows {
            out.push_str(&format!("americanm_{name}{labels} {value}\n"));
        }
    };
    let one = |v: String| vec![(String::new(), v)];
    metric(
        "info",
        "gauge",
        "The server's version.",
        vec![(format!("{{version=\"{}\"}}", label(&s.version)), "1".into())],
    );
    metric(
        "uptime_seconds",
        "gauge",
        "Seconds since the server started.",
        one(format!("{:.3}", s.uptime_seconds)),
    );
    metric(
        "ticks_total",
        "counter",
        "Simulation ticks run.",
        one(s.ticks_total.to_string()),
    );
    metric(
        "tick_seconds_total",
        "counter",
        "Time spent in simulation ticks.",
        one(format!("{:.6}", s.tick_seconds_total)),
    );
    metric(
        "tick_max_seconds",
        "gauge",
        "The slowest tick in the last second.",
        one(format!("{:.6}", s.tick_max_seconds)),
    );
    metric(
        "tick_rate",
        "gauge",
        "Ticks per second the server aims for.",
        one(s.tick_rate.to_string()),
    );
    metric(
        "inbound_messages_total",
        "counter",
        "Messages the simulation handled (players, console, RCON).",
        one(s.inbound_messages_total.to_string()),
    );
    metric(
        "network_sent_bytes_total",
        "counter",
        "UDP bytes sent to players.",
        one(s.network_sent_bytes_total.to_string()),
    );
    metric(
        "network_received_bytes_total",
        "counter",
        "UDP bytes received from players.",
        one(s.network_received_bytes_total.to_string()),
    );
    metric(
        "datagrams_dropped_total",
        "counter",
        "Datagrams to players dropped: their queue was full or the connection congested.",
        one(s.datagrams_dropped_total.to_string()),
    );
    metric(
        "players",
        "gauge",
        "Players on the server.",
        one(s.players.to_string()),
    );
    metric(
        "max_players",
        "gauge",
        "Players the server takes.",
        one(s.max_players.to_string()),
    );
    metric(
        "resources",
        "gauge",
        "Resources running.",
        one(s.resources.len().to_string()),
    );
    let per = |f: &dyn Fn(&ResourceStat) -> String| -> Vec<(String, String)> {
        s.resources
            .iter()
            .map(|r| (format!("{{resource=\"{}\"}}", label(&r.name)), f(r)))
            .collect()
    };
    metric(
        "resource_memory_bytes",
        "gauge",
        "A resource's Lua and JavaScript memory.",
        per(&|r| r.memory_bytes.to_string()),
    );
    metric(
        "resource_script_seconds_total",
        "counter",
        "Time a resource's scripts ran.",
        per(&|r| format!("{:.6}", r.script_seconds_total)),
    );
    if let Some(cpu) = s.cpu_seconds_total {
        metric(
            "process_cpu_seconds_total",
            "counter",
            "CPU time the server process used.",
            one(format!("{cpu:.3}")),
        );
    }
    if let Some(mem) = s.memory_bytes {
        metric(
            "process_memory_bytes",
            "gauge",
            "Memory the server process uses.",
            one(mem.to_string()),
        );
    }
    out
}

/// The page at `/`.
const PAGE: &str = include_str!("metrics.html");

/// The answer to one request line (`GET /path HTTP/1.1`): status, type,
/// body.
pub fn respond(request_line: &str, s: &Snapshot) -> (&'static str, &'static str, String) {
    let mut words = request_line.split_whitespace();
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = path.split('?').next().unwrap_or("");
    if method != "GET" && method != "HEAD" {
        return (
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "GET only\n".into(),
        );
    }
    match path {
        "/metrics" => (
            "200 OK",
            "text/plain; version=0.0.4; charset=utf-8",
            prometheus(s),
        ),
        "/metrics.json" => (
            "200 OK",
            "application/json",
            serde_json::to_string(s).unwrap_or_else(|_| "{}".into()),
        ),
        "/" => ("200 OK", "text/html; charset=utf-8", PAGE.into()),
        _ => (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found\n".into(),
        ),
    }
}

/// The most a request's head may be.
const HEAD_MAX: usize = 8 << 10;
/// Requests served at once; more wait for the listener.
const MAX_CONNECTIONS: usize = 16;

async fn serve(mut stream: tokio::net::TcpStream, snapshot: SharedSnapshot) {
    let mut head = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    // The head, up to its blank line, within a few seconds.
    let read = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let n = stream.read(&mut buf).await.ok()?;
            if n == 0 {
                return None;
            }
            head.extend_from_slice(&buf[..n]);
            if head.windows(4).any(|w| w == b"\r\n\r\n") || head.windows(2).any(|w| w == b"\n\n") {
                return Some(());
            }
            if head.len() > HEAD_MAX {
                return None;
            }
        }
    })
    .await;
    if !matches!(read, Ok(Some(()))) {
        return;
    }
    let text = String::from_utf8_lossy(&head);
    let line = text.lines().next().unwrap_or("");
    let s = snapshot.lock().map(|s| s.clone()).unwrap_or_default();
    let (status, kind, body) = respond(line, &s);
    let head_only = line.starts_with("HEAD ");
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    if !head_only {
        let _ = stream.write_all(body.as_bytes()).await;
    }
    let _ = stream.shutdown().await;
}

/// Binds the listener (inside the runtime) and serves it.
pub fn start(
    runtime: &tokio::runtime::Runtime,
    bind: SocketAddr,
    snapshot: SharedSnapshot,
) -> anyhow::Result<SocketAddr> {
    let listener = std::net::TcpListener::bind(bind)
        .and_then(|l| l.set_nonblocking(true).map(|()| l))
        .map_err(|e| anyhow::anyhow!("metrics bind {bind}: {e}"))?;
    let listener = {
        let _g = runtime.enter();
        tokio::net::TcpListener::from_std(listener)?
    };
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        warn!(%addr, "metrics listen beyond this PC: anyone who reaches the port sees them");
    }
    info!(%addr, "metrics listening (http://{addr}/)");
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    runtime.spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let snapshot = snapshot.clone();
            tokio::spawn(async move {
                serve(stream, snapshot).await;
                drop(slot);
            });
        }
    });
    Ok(addr)
}

/// The process's CPU time and memory in use, where the system says.
pub fn process() -> (Option<f64>, Option<u64>) {
    imp::process()
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn seconds(t: FILETIME) -> f64 {
        // 100 ns units.
        ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 1e7
    }

    pub fn process() -> (Option<f64>, Option<u64>) {
        // SAFETY: the pseudo handle of this process, and out structs that
        // live for the calls.
        unsafe {
            let me = GetCurrentProcess();
            let (mut created, mut exited, mut kernel, mut user) = Default::default();
            let cpu = GetProcessTimes(me, &mut created, &mut exited, &mut kernel, &mut user)
                .ok()
                .map(|()| seconds(kernel) + seconds(user));
            let mut mem = PROCESS_MEMORY_COUNTERS {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                ..Default::default()
            };
            let mem = GetProcessMemoryInfo(me, &mut mem, mem.cb)
                .ok()
                .map(|()| mem.WorkingSetSize as u64);
            (cpu, mem)
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub fn process() -> (Option<f64>, Option<u64>) {
        // Clock ticks per second and the page size: the usual values (no
        // libc here); right on the x86-64 and arm64 Linux servers run on.
        const TICKS: f64 = 100.0;
        const PAGE: u64 = 4096;
        let cpu = std::fs::read_to_string("/proc/self/stat")
            .ok()
            .and_then(|s| {
                // After the command name in brackets: field 3 on; utime and
                // stime are fields 14 and 15.
                let rest = &s[s.rfind(')')? + 2..];
                let f: Vec<&str> = rest.split_whitespace().collect();
                let user: f64 = f.get(11)?.parse().ok()?;
                let system: f64 = f.get(12)?.parse().ok()?;
                Some((user + system) / TICKS)
            });
        let mem = std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| {
                let pages: u64 = s.split_whitespace().nth(1)?.parse().ok()?;
                Some(pages * PAGE)
            });
        (cpu, mem)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn process() -> (Option<f64>, Option<u64>) {
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            version: "0.1.0".into(),
            uptime_seconds: 12.5,
            ticks_total: 250,
            tick_seconds_total: 0.25,
            tick_max_seconds: 0.004,
            tick_rate: 20,
            inbound_messages_total: 9,
            network_sent_bytes_total: 1000,
            network_received_bytes_total: 2000,
            datagrams_dropped_total: 3,
            players: 2,
            max_players: 32,
            resources: vec![ResourceStat {
                name: "chat\"x".into(),
                memory_bytes: 4096,
                script_seconds_total: 0.5,
            }],
            cpu_seconds_total: Some(1.5),
            memory_bytes: Some(10 << 20),
        }
    }

    #[test]
    fn the_text_format_has_every_metric_once_with_its_type() {
        let text = prometheus(&snapshot());
        for (name, value) in [
            ("americanm_ticks_total", "250"),
            ("americanm_players", "2"),
            ("americanm_network_sent_bytes_total", "1000"),
            ("americanm_datagrams_dropped_total", "3"),
            (
                "americanm_resource_memory_bytes{resource=\"chat\\\"x\"}",
                "4096",
            ),
            ("americanm_process_memory_bytes", "10485760"),
            ("americanm_info{version=\"0.1.0\"}", "1"),
        ] {
            assert!(
                text.lines().any(|l| l == format!("{name} {value}")),
                "{name} in\n{text}"
            );
        }
        // Every sample's metric has a TYPE line, and no TYPE comes twice.
        let types: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("# TYPE "))
            .map(|l| l.split(' ').next().unwrap())
            .collect();
        let mut unique = types.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), types.len());
        for l in text.lines().filter(|l| !l.starts_with('#')) {
            let name = l.split(['{', ' ']).next().unwrap();
            assert!(types.contains(&name), "{name}");
        }
        // Unknown process numbers are left out, not zero.
        let mut s = snapshot();
        s.cpu_seconds_total = None;
        assert!(!prometheus(&s).contains("process_cpu"));
    }

    #[test]
    fn requests_are_routed() {
        let s = snapshot();
        assert_eq!(respond("GET /metrics HTTP/1.1", &s).0, "200 OK");
        let (_, kind, body) = respond("GET /metrics.json?x=1 HTTP/1.1", &s);
        assert_eq!(kind, "application/json");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["resources"][0]["memory_bytes"], 4096);
        assert!(respond("GET / HTTP/1.1", &s).2.contains("<html"));
        assert_eq!(respond("GET /nope HTTP/1.1", &s).0, "404 Not Found");
        assert_eq!(
            respond("POST /metrics HTTP/1.1", &s).0,
            "405 Method Not Allowed"
        );
        assert_eq!(respond("", &s).0, "405 Method Not Allowed");
    }

    #[test]
    fn the_process_numbers_are_there_where_the_system_has_them() {
        let (cpu, mem) = process();
        if cfg!(any(windows, target_os = "linux")) {
            assert!(cpu.is_some_and(|c| c >= 0.0));
            assert!(mem.is_some_and(|m| m > 1 << 20));
        }
    }

    #[test]
    fn it_answers_over_http() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let shared: SharedSnapshot = Arc::new(Mutex::new(snapshot()));
        let addr = start(&runtime, "127.0.0.1:0".parse().unwrap(), shared.clone()).unwrap();
        let get = |path: &str| {
            use std::io::{Read, Write};
            let mut c = std::net::TcpStream::connect(addr).unwrap();
            write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out
        };
        let reply = get("/metrics");
        assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"), "{reply}");
        assert!(reply.contains("\r\n\r\n# HELP americanm_info"));
        shared.lock().unwrap().players = 7;
        assert!(get("/metrics").contains("\namericanm_players 7\n"));
        assert!(get("/x").starts_with("HTTP/1.1 404"));
    }
}
