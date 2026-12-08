//! Finding servers on the local network.
//!
//! A server listens on UDP [`PORT`] for a [`PROBE`] and answers [`REPLY`]
//! followed by its game port (u16, little endian). A client broadcasts the
//! probe (and sends it to this PC) and takes each answer's source address
//! with the port it names. Nothing else is said: the server's name and
//! player count come from the normal info query on the game port.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;

/// The discovery port (UDP). The game port is separate (30199 by default).
pub const PORT: u16 = 30198;
pub const PROBE: &[u8] = b"AMERICANM?\x01";
pub const REPLY: &[u8] = b"AMERICANM!\x01";

/// The answer a server gives for `game_port`.
pub fn reply(game_port: u16) -> Vec<u8> {
    let mut r = REPLY.to_vec();
    r.extend_from_slice(&game_port.to_le_bytes());
    r
}

/// The game address an answer from `from` names, if it is one.
pub fn parse_reply(bytes: &[u8], from: SocketAddr) -> Option<SocketAddr> {
    let port = bytes.strip_prefix(REPLY)?;
    let port = u16::from_le_bytes(port.try_into().ok()?);
    (port != 0).then(|| SocketAddr::new(from.ip(), port))
}

/// Answers probes on `socket` for a server on `game_port`, until the socket
/// fails. Anything that is not exactly a probe is ignored.
pub async fn answer(socket: UdpSocket, game_port: u16) {
    let answer = reply(game_port);
    let mut buf = [0u8; 64];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf).await else {
            return;
        };
        if &buf[..n] == PROBE {
            let _ = socket.send_to(&answer, from).await;
        }
    }
}

/// Binds the discovery port on every interface (`port` 0: any port, for
/// tests).
pub async fn bind(port: u16) -> std::io::Result<UdpSocket> {
    UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await
}

/// The servers that answer within `wait`, probing `targets` (by default the
/// broadcast address and this PC, on [`PORT`]). Sorted, without repeats.
pub async fn discover(targets: &[SocketAddr], wait: Duration) -> Vec<SocketAddr> {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
        return Vec::new();
    };
    let _ = socket.set_broadcast(true);
    for t in targets {
        let _ = socket.send_to(PROBE, t).await;
    }
    let mine = own_address().await;
    let mut found = Vec::new();
    let mut buf = [0u8; 64];
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Ok((n, from))) =
        tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await
    {
        // A server on this PC answers the broadcast from its network
        // address too: listed once, as this PC.
        let from = if Some(from.ip()) == mine {
            SocketAddr::new(Ipv4Addr::LOCALHOST.into(), from.port())
        } else {
            from
        };
        if let Some(a) = parse_reply(&buf[..n], from)
            && !found.contains(&a)
        {
            found.push(a);
        }
    }
    found.sort();
    found
}

/// This PC's address on its main network: the one a socket "connected"
/// to an outside address would send from (connecting a UDP socket sends
/// nothing).
async fn own_address() -> Option<std::net::IpAddr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).await.ok()?;
    Some(s.local_addr().ok()?.ip())
}

/// Where a client probes by default: the local network's broadcast
/// address and this PC.
pub fn default_targets() -> Vec<SocketAddr> {
    vec![
        SocketAddr::from((Ipv4Addr::BROADCAST, PORT)),
        SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_round_trip_and_junk_is_refused() {
        let from: SocketAddr = "192.168.1.20:30198".parse().unwrap();
        assert_eq!(
            parse_reply(&reply(30199), from),
            Some("192.168.1.20:30199".parse().unwrap())
        );
        assert_eq!(parse_reply(b"AMERICANM!\x01\x01", from), None);
        assert_eq!(parse_reply(&reply(0), from), None);
        assert_eq!(parse_reply(b"hello", from), None);
    }

    #[tokio::test]
    async fn a_server_is_found_on_this_pc() {
        let s = bind(0).await.unwrap();
        let port = s.local_addr().unwrap().port();
        let task = tokio::spawn(answer(s, 30155));
        let found = discover(
            &[SocketAddr::from((Ipv4Addr::LOCALHOST, port))],
            Duration::from_millis(500),
        )
        .await;
        assert_eq!(found, vec!["127.0.0.1:30155".parse().unwrap()]);
        task.abort();
    }
}
