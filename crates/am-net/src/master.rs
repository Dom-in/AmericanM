//! Master server list: where public servers announce themselves and the
//! menu finds them.
//!
//! One request per TCP connection, one line each way (ASCII, `\n`):
//!
//! - `HEARTBEAT <port>`: a server says it is up on `<port>` of the address
//!   the connection comes from. The answer is `OK <seconds>` (send the next
//!   heartbeat within that many seconds) or `ERR <reason>`.
//! - `LIST`: the answer is one `ip:port` line per listed server, then the
//!   connection closes.
//!
//! The list holds addresses only. The menu asks each server itself for its
//! name and player count, so a listing cannot claim anything about a
//! server; and since TCP needs a full handshake, a server can only list the
//! address it really connects from. The master also asks a new address
//! over the game protocol before listing it (see `am-master`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Default TCP port of a master.
pub const PORT: u16 = 30110;
/// How often servers send a heartbeat.
pub const INTERVAL: Duration = Duration::from_secs(30);
/// A server missing heartbeats this long is dropped.
pub const EXPIRY: Duration = Duration::from_secs(90);
/// Listed servers per IP address (several servers can share a host).
pub const PER_IP: usize = 8;
/// Listed servers in all.
pub const MAX_SERVERS: usize = 20_000;
/// Longest request line, in bytes.
pub const MAX_LINE: usize = 64;
/// Heartbeats from one server closer than this are refused.
pub const MIN_GAP: Duration = Duration::from_secs(10);

/// A parsed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Heartbeat(u16),
    List,
}

/// Parses one request line (without the newline).
pub fn parse(line: &str) -> Option<Request> {
    let mut words = line.split_ascii_whitespace();
    let r = match words.next()? {
        "HEARTBEAT" => Request::Heartbeat(words.next()?.parse().ok().filter(|&p| p != 0)?),
        "LIST" => Request::List,
        _ => return None,
    };
    words.next().is_none().then_some(r)
}

/// Why a heartbeat was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Sooner than [`MIN_GAP`] after the last one.
    TooSoon,
    /// This IP already has [`PER_IP`] servers listed.
    TooManyForIp,
    /// The list is full.
    Full,
}

impl Refused {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TooSoon => "too soon",
            Self::TooManyForIp => "too many servers on this address",
            Self::Full => "list full",
        }
    }
}

/// What a heartbeat did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    /// Already listed; its time is renewed.
    Renewed,
    /// Not listed yet: check it answers, then [`Registry::confirm`].
    New,
}

/// The listed servers and when each was last heard from.
#[derive(Debug, Default)]
pub struct Registry {
    /// Listed: address -> last heartbeat.
    listed: HashMap<SocketAddr, Instant>,
    /// Heartbeats seen (listed or not): address -> when, for the gap rule.
    seen: HashMap<SocketAddr, Instant>,
}

impl Registry {
    /// Takes a heartbeat from `addr` at `now`.
    pub fn heartbeat(&mut self, addr: SocketAddr, now: Instant) -> Result<Beat, Refused> {
        self.expire(now);
        if self
            .seen
            .get(&addr)
            .is_some_and(|&t| now.duration_since(t) < MIN_GAP)
        {
            return Err(Refused::TooSoon);
        }
        self.seen.insert(addr, now);
        if let Some(t) = self.listed.get_mut(&addr) {
            *t = now;
            return Ok(Beat::Renewed);
        }
        self.room_for(addr.ip())?;
        Ok(Beat::New)
    }

    fn room_for(&self, ip: IpAddr) -> Result<(), Refused> {
        if self.listed.len() >= MAX_SERVERS {
            return Err(Refused::Full);
        }
        if self.listed.keys().filter(|a| a.ip() == ip).count() >= PER_IP {
            return Err(Refused::TooManyForIp);
        }
        Ok(())
    }

    /// Lists `addr`: it sent a heartbeat and answered a query.
    pub fn confirm(&mut self, addr: SocketAddr, now: Instant) -> Result<(), Refused> {
        if self.listed.contains_key(&addr) {
            return Ok(());
        }
        self.room_for(addr.ip())?;
        self.listed.insert(addr, now);
        Ok(())
    }

    /// Drops servers not heard from within [`EXPIRY`].
    pub fn expire(&mut self, now: Instant) {
        self.listed.retain(|_, t| now.duration_since(*t) < EXPIRY);
        self.seen.retain(|_, t| now.duration_since(*t) < EXPIRY);
    }

    /// Every listed server, sorted.
    pub fn list(&mut self, now: Instant) -> Vec<SocketAddr> {
        self.expire(now);
        let mut v: Vec<SocketAddr> = self.listed.keys().copied().collect();
        v.sort();
        v
    }
}

/// Sends one request and reads the whole answer (at most 1 MiB).
async fn ask(master: &str, line: &str) -> std::io::Result<String> {
    let io = |e: &str| std::io::Error::other(e.to_owned());
    let run = async {
        let mut s = TcpStream::connect(master).await?;
        s.write_all(format!("{line}\n").as_bytes()).await?;
        s.shutdown().await.ok();
        let mut r = BufReader::new(s);
        let mut out = String::new();
        let mut l = String::new();
        while r.read_line(&mut l).await? > 0 {
            if out.len() + l.len() > 1 << 20 {
                return Err(io("answer too long"));
            }
            out.push_str(&l);
            l.clear();
        }
        Ok(out)
    };
    tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .map_err(|_| io("master did not answer in time"))?
}

/// Announces a server on `port` to `master` (`host:port`); returns when the
/// next heartbeat is due.
pub async fn heartbeat(master: &str, port: u16) -> std::io::Result<Duration> {
    let answer = ask(master, &format!("HEARTBEAT {port}")).await?;
    let answer = answer.trim();
    match answer
        .strip_prefix("OK ")
        .and_then(|s| s.parse::<u64>().ok())
    {
        Some(s) => Ok(Duration::from_secs(s.clamp(10, 600))),
        None => Err(std::io::Error::other(format!("master: {answer}"))),
    }
}

/// The servers `master` lists.
pub async fn list(master: &str) -> std::io::Result<Vec<SocketAddr>> {
    Ok(ask(master, "LIST")
        .await?
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect())
}

/// `host` or `host:port` with [`PORT`] filled in.
pub fn with_port(master: &str) -> String {
    let m = master.trim();
    if m.parse::<SocketAddr>().is_ok() {
        return m.to_owned();
    }
    if let Ok(ip) = m.parse::<IpAddr>() {
        return SocketAddr::new(ip, PORT).to_string();
    }
    if m.rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        return m.to_owned();
    }
    format!("{m}:{PORT}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn requests_parse_strictly() {
        assert_eq!(parse("HEARTBEAT 30120"), Some(Request::Heartbeat(30120)));
        assert_eq!(parse("LIST"), Some(Request::List));
        assert_eq!(parse("HEARTBEAT 0"), None);
        assert_eq!(parse("HEARTBEAT 70000"), None);
        assert_eq!(parse("HEARTBEAT 1 2"), None);
        assert_eq!(parse("list"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn a_server_is_listed_after_confirming_and_drops_without_heartbeats() {
        let mut r = Registry::default();
        let t = Instant::now();
        let a = at("10.0.0.1:30120");
        assert_eq!(r.heartbeat(a, t), Ok(Beat::New));
        assert!(r.list(t).is_empty(), "not listed before it answered");
        r.confirm(a, t).unwrap();
        assert_eq!(r.list(t), vec![a]);
        assert_eq!(
            r.heartbeat(a, t + Duration::from_secs(5)),
            Err(Refused::TooSoon)
        );
        assert_eq!(r.heartbeat(a, t + INTERVAL), Ok(Beat::Renewed));
        assert_eq!(
            r.list(t + INTERVAL + EXPIRY - Duration::from_secs(1)),
            vec![a]
        );
        assert!(r.list(t + INTERVAL + EXPIRY).is_empty());
    }

    #[test]
    fn one_address_lists_a_few_servers_only() {
        let mut r = Registry::default();
        let t = Instant::now();
        for p in 0..PER_IP as u16 {
            let a = SocketAddr::new(at("10.0.0.2:1").ip(), 30000 + p);
            assert_eq!(r.heartbeat(a, t), Ok(Beat::New));
            r.confirm(a, t).unwrap();
        }
        assert_eq!(
            r.heartbeat(at("10.0.0.2:40000"), t),
            Err(Refused::TooManyForIp)
        );
        assert_eq!(r.heartbeat(at("10.0.0.3:40000"), t), Ok(Beat::New));
    }

    #[test]
    fn master_addresses_get_the_default_port() {
        assert_eq!(with_port("list.example.org"), "list.example.org:30110");
        assert_eq!(with_port("list.example.org:4000"), "list.example.org:4000");
        assert_eq!(with_port("1.2.3.4:5"), "1.2.3.4:5");
        assert_eq!(with_port("[::1]:5"), "[::1]:5");
        assert_eq!(with_port("::1"), "[::1]:30110");
    }
}
