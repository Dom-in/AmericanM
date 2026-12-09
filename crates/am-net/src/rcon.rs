//! Remote console (RCON) wire format and client.
//!
//! One command per TCP connection:
//!
//! 1. Server sends [`MAGIC`] and a fresh random 32-byte nonce.
//! 2. Client sends the command length (u16, big-endian), a 32-byte tag and
//!    the command (UTF-8). The tag is BLAKE3 keyed with [`key`] of the
//!    password, over the nonce and the command, so the password never
//!    crosses the wire, a tag is only good for that one connection, and
//!    nobody can change the command on the way.
//! 3. Server sends a [`Status`] byte, the text length (u32, big-endian)
//!    and the text: the command's output lines joined by `\n`.
//!
//! Commands and output are not encrypted. See `docs/rcon.md`.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// What the server sends first.
pub const MAGIC: &[u8; 8] = b"AMRCON1\n";
/// Longest command, in bytes.
pub const MAX_COMMAND: usize = 1024;
/// Longest reply text, in bytes; longer output is cut.
pub const MAX_REPLY: usize = 256 * 1024;

/// The answer to one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    /// Ran; the text is its output.
    Ok = 0,
    /// Wrong password.
    Denied = 1,
    /// Too many wrong passwords from this address; try again later.
    Locked = 2,
    /// The request was malformed or too long.
    BadRequest = 3,
    /// The server could not run it (busy or shutting down).
    Failed = 4,
}

impl Status {
    pub fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Ok,
            1 => Self::Denied,
            2 => Self::Locked,
            3 => Self::BadRequest,
            4 => Self::Failed,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Denied => "denied",
            Self::Locked => "locked",
            Self::BadRequest => "bad request",
            Self::Failed => "failed",
        }
    }
}

/// The MAC key for a password.
pub fn key(password: &str) -> [u8; 32] {
    blake3::derive_key("AmericanM rcon v1 password", password.as_bytes())
}

/// The tag a client sends for `command` on the connection with `nonce`.
pub fn tag(key: &[u8; 32], nonce: &[u8; 32], command: &[u8]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_keyed(key);
    h.update(nonce);
    h.update(command);
    *h.finalize().as_bytes()
}

/// Checks a tag in constant time.
pub fn verify(key: &[u8; 32], nonce: &[u8; 32], command: &[u8], tag: &[u8; 32]) -> bool {
    let mut h = blake3::Hasher::new_keyed(key);
    h.update(nonce);
    h.update(command);
    // blake3::Hash compares in constant time.
    h.finalize() == blake3::Hash::from_bytes(*tag)
}

/// Sends one command and returns the status and output lines.
pub async fn send(
    addr: SocketAddr,
    password: &str,
    command: &str,
    timeout: Duration,
) -> std::io::Result<(Status, Vec<String>)> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_owned());
    if command.is_empty() || command.len() > MAX_COMMAND {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("command must be 1-{MAX_COMMAND} bytes"),
        ));
    }
    let run = async {
        let mut s = TcpStream::connect(addr).await?;
        let mut hello = [0u8; 40];
        s.read_exact(&mut hello).await?;
        if &hello[..8] != MAGIC {
            return Err(bad("not an AmericanM rcon server"));
        }
        let nonce: [u8; 32] = hello[8..].try_into().unwrap();
        let t = tag(&key(password), &nonce, command.as_bytes());
        let mut req = Vec::with_capacity(2 + 32 + command.len());
        req.extend_from_slice(&(command.len() as u16).to_be_bytes());
        req.extend_from_slice(&t);
        req.extend_from_slice(command.as_bytes());
        s.write_all(&req).await?;
        let status = Status::from_u8(s.read_u8().await?).ok_or_else(|| bad("unknown status"))?;
        let len = s.read_u32().await? as usize;
        if len > MAX_REPLY {
            return Err(bad("reply too long"));
        }
        let mut text = vec![0u8; len];
        s.read_exact(&mut text).await?;
        let text = String::from_utf8_lossy(&text);
        let lines = if text.is_empty() {
            Vec::new()
        } else {
            text.split('\n').map(str::to_owned).collect()
        };
        Ok((status, lines))
    };
    tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "rcon timed out"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_binds_password_nonce_and_command() {
        let k = key("correct horse battery staple");
        let n = [7u8; 32];
        let t = tag(&k, &n, b"status");
        assert!(verify(&k, &n, b"status", &t));
        assert!(!verify(&k, &n, b"quit", &t));
        assert!(!verify(&k, &[8u8; 32], b"status", &t));
        assert!(!verify(&key("wrong"), &n, b"status", &t));
    }

    #[test]
    fn status_round_trips() {
        for s in [
            Status::Ok,
            Status::Denied,
            Status::Locked,
            Status::BadRequest,
            Status::Failed,
        ] {
            assert_eq!(Status::from_u8(s as u8), Some(s));
        }
        assert_eq!(Status::from_u8(9), None);
    }
}
