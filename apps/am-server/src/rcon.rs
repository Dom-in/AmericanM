//! The remote console listener (`docs/rcon.md`). Wire format and client:
//! [`am_net::rcon`].
//!
//! Safety: off without a password; the password never crosses the wire
//! (keyed BLAKE3 over a per-connection nonce) and tags are compared in
//! constant time; addresses with too many failures are locked out for a
//! while; few connections at once; size limits and timeouts on every read;
//! every attempt goes to the audit log, the password never does.

use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use am_net::rcon::{MAGIC, MAX_COMMAND, MAX_REPLY, Status, verify};
use rand::RngCore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

use crate::Inbound;

/// Failures from one address within [`WINDOW`] before it is locked out.
pub const MAX_FAILURES: u32 = 5;
/// How long failures count, and how long a lockout lasts.
pub const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Connections handled at once; more are closed straight away.
const MAX_CONNECTIONS: usize = 4;
/// Time a client has to send its command.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Time a command has to run on the simulation thread.
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
/// Wait before answering a wrong password, to slow guessing.
const FAIL_DELAY: Duration = Duration::from_millis(500);
/// Addresses the limiter remembers at most.
const MAX_TRACKED: usize = 10_000;
/// The audit log, in the server folder.
pub const AUDIT_FILE: &str = "rcon-audit.log";

/// Failed attempts per address.
#[derive(Default)]
pub struct Limiter {
    seen: HashMap<IpAddr, Strikes>,
}

struct Strikes {
    count: u32,
    first: Instant,
}

impl Limiter {
    /// Whether `ip` is locked out at `now`.
    pub fn locked(&mut self, ip: IpAddr, now: Instant) -> bool {
        match self.seen.get(&ip) {
            Some(s) if now.duration_since(s.first) >= WINDOW => {
                self.seen.remove(&ip);
                false
            }
            Some(s) => s.count >= MAX_FAILURES,
            None => false,
        }
    }

    /// Counts a failure; true if it just locked the address.
    pub fn fail(&mut self, ip: IpAddr, now: Instant) -> bool {
        if self.seen.len() >= MAX_TRACKED {
            self.seen
                .retain(|_, s| now.duration_since(s.first) < WINDOW);
        }
        if self.seen.len() >= MAX_TRACKED && !self.seen.contains_key(&ip) {
            return false;
        }
        let s = self.seen.entry(ip).or_insert(Strikes {
            count: 0,
            first: now,
        });
        s.count += 1;
        s.count == MAX_FAILURES
    }

    pub fn succeed(&mut self, ip: IpAddr) {
        self.seen.remove(&ip);
    }
}

/// Appends to the audit log.
pub struct Audit {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Audit {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    /// `2026-12-09 12:00:00Z 203.0.113.5:51234 ok "status"`. The command is
    /// quoted and escaped, so it cannot fake lines.
    pub fn record(&self, from: SocketAddr, status: Status, command: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let t = am_protocol::DateTime::from_seconds(now);
        let line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z {from} {} {command:?}\n",
            t.year,
            t.month,
            t.day,
            t.hour,
            t.minute,
            t.second,
            status.as_str().replace(' ', "-"),
        );
        let _g = self.lock.lock().unwrap();
        let r = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut f| f.write_all(line.as_bytes()));
        if let Err(e) = r {
            warn!("rcon audit log {}: {e}", self.path.display());
        }
    }
}

struct State {
    key: [u8; 32],
    limiter: Mutex<Limiter>,
    audit: Audit,
    slots: Arc<tokio::sync::Semaphore>,
    sim: std::sync::mpsc::Sender<Inbound>,
}

/// Binds the listener (inside the runtime) and serves it.
pub fn start(
    runtime: &tokio::runtime::Runtime,
    bind: SocketAddr,
    password: &str,
    audit: PathBuf,
    sim: std::sync::mpsc::Sender<Inbound>,
) -> anyhow::Result<SocketAddr> {
    // Bound without block_on: start() may be called from async code.
    let listener = std::net::TcpListener::bind(bind)
        .and_then(|l| l.set_nonblocking(true).map(|()| l))
        .map_err(|e| anyhow::anyhow!("rcon bind {bind}: {e}"))?;
    let listener = {
        let _g = runtime.enter();
        TcpListener::from_std(listener)?
    };
    let addr = listener.local_addr()?;
    let state = Arc::new(State {
        key: am_net::rcon::key(password),
        limiter: Mutex::default(),
        audit: Audit::new(audit),
        slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS)),
        sim,
    });
    if !addr.ip().is_loopback() {
        warn!(%addr, "rcon listens beyond this PC: commands are not encrypted, firewall the port");
    }
    info!(%addr, "rcon listening");
    runtime.spawn(async move {
        loop {
            let Ok((stream, from)) = listener.accept().await else {
                continue;
            };
            let Ok(slot) = state.slots.clone().try_acquire_owned() else {
                // Busy: drop the connection without reading anything.
                continue;
            };
            let state = state.clone();
            tokio::spawn(async move {
                let _slot = slot;
                if let Err(e) = serve(stream, from, &state).await {
                    tracing::debug!(%from, "rcon connection: {e}");
                }
            });
        }
    });
    Ok(addr)
}

async fn serve(mut s: TcpStream, from: SocketAddr, state: &State) -> std::io::Result<()> {
    let mut nonce = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut hello = [0u8; 40];
    hello[..8].copy_from_slice(MAGIC);
    hello[8..].copy_from_slice(&nonce);
    s.write_all(&hello).await?;

    let request = async {
        let len = s.read_u16().await? as usize;
        let mut tag = [0u8; 32];
        s.read_exact(&mut tag).await?;
        if len == 0 || len > MAX_COMMAND {
            return Ok(None);
        }
        let mut cmd = vec![0u8; len];
        s.read_exact(&mut cmd).await?;
        Ok::<_, std::io::Error>(Some((tag, cmd)))
    };
    let req = tokio::time::timeout(READ_TIMEOUT, request)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "no command in time"))??;

    let Some((tag, cmd)) = req else {
        state.audit.record(from, Status::BadRequest, "");
        return reply(&mut s, Status::BadRequest, "command must be 1-1024 bytes").await;
    };
    let text = String::from_utf8_lossy(&cmd).into_owned();
    let ip = from.ip();
    let now = Instant::now();
    if state.limiter.lock().unwrap().locked(ip, now) {
        // Not audited each time: the lockout was, once.
        return reply(
            &mut s,
            Status::Locked,
            "too many failed attempts; try later",
        )
        .await;
    }
    if !verify(&state.key, &nonce, &cmd, &tag) {
        let locked = state.limiter.lock().unwrap().fail(ip, now);
        state.audit.record(from, Status::Denied, &text);
        if locked {
            state.audit.record(from, Status::Locked, "");
            warn!(%from, "rcon: address locked out after {MAX_FAILURES} wrong passwords");
        }
        warn!(%from, "rcon: wrong password");
        tokio::time::sleep(FAIL_DELAY).await;
        return reply(&mut s, Status::Denied, "wrong password").await;
    }
    state.limiter.lock().unwrap().succeed(ip);
    let Ok(line) = String::from_utf8(cmd) else {
        state.audit.record(from, Status::BadRequest, &text);
        return reply(&mut s, Status::BadRequest, "command is not UTF-8").await;
    };
    if line.contains(['\n', '\r', '\0']) {
        state.audit.record(from, Status::BadRequest, &line);
        return reply(&mut s, Status::BadRequest, "one line only").await;
    }
    state.audit.record(from, Status::Ok, &line);
    info!(%from, command = %line, "rcon");
    let (tx, rx) = tokio::sync::oneshot::channel();
    if state.sim.send(Inbound::Rcon { line, reply: tx }).is_err() {
        return reply(&mut s, Status::Failed, "server is shutting down").await;
    }
    match tokio::time::timeout(RUN_TIMEOUT, rx).await {
        Ok(Ok(lines)) => reply(&mut s, Status::Ok, &lines.join("\n")).await,
        _ => reply(&mut s, Status::Failed, "no answer from the server").await,
    }
}

async fn reply(s: &mut TcpStream, status: Status, text: &str) -> std::io::Result<()> {
    let mut end = text.len().min(MAX_REPLY);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text.as_bytes()[..end];
    let mut out = Vec::with_capacity(5 + text.len());
    out.push(status as u8);
    out.extend_from_slice(&(text.len() as u32).to_be_bytes());
    out.extend_from_slice(text);
    s.write_all(&out).await?;
    s.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_locks_after_failures_and_forgets_later() {
        let mut l = Limiter::default();
        let ip: IpAddr = "203.0.113.5".parse().unwrap();
        let other: IpAddr = "203.0.113.6".parse().unwrap();
        let t = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            assert!(!l.fail(ip, t));
        }
        assert!(!l.locked(ip, t));
        assert!(l.fail(ip, t), "the last failure locks");
        assert!(l.locked(ip, t));
        assert!(!l.fail(ip, t), "reported once");
        assert!(!l.locked(other, t), "only that address");
        assert!(!l.locked(ip, t + WINDOW), "lockout ends");
        l.fail(other, t);
        l.succeed(other);
        assert!(l.seen.is_empty());
    }

    #[test]
    fn audit_lines_cannot_be_forged() {
        let dir = tempfile::tempdir().unwrap();
        let a = Audit::new(dir.path().join(AUDIT_FILE));
        let from: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        a.record(from, Status::Ok, "status");
        a.record(
            from,
            Status::Denied,
            "x\n2026-01-01 00:00:00Z 1.2.3.4:1 ok \"quit\"",
        );
        let text = std::fs::read_to_string(dir.path().join(AUDIT_FILE)).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("127.0.0.1:5000 ok \"status\""));
        assert!(lines[1].contains(" denied \"x\\n2026"));
    }
}
