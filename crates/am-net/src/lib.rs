//! QUIC transport for AmericanM.
//!
//! Why QUIC (quinn): one UDP socket gives reliable ordered streams for
//! control and file transfer, unreliable datagrams for state, TLS 1.3 for
//! every byte, connection migration and congestion control, without
//! building any of it ourselves.
//!
//! Servers have no CA-signed certificate. A server keeps one self-signed
//! certificate; clients pin its BLAKE3 fingerprint the first time they
//! connect (or take it from the server list) and refuse a different one
//! afterwards ([`known::KnownServers`]).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use am_protocol::limits::MAX_FRAME;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use serde::Serialize;

pub mod identity;
pub mod known;
pub mod lan;
pub mod master;
pub mod rcon;

pub use quinn::{Connection, Endpoint, RecvStream, SendStream};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("tls: {0}")]
    Tls(String),
    #[error("connect: {0}")]
    Connect(String),
    #[error("stream: {0}")]
    Stream(String),
    #[error(transparent)]
    Protocol(#[from] am_protocol::Error),
    #[error("identity key: {0}")]
    Identity(String),
    #[error("server certificate {got} does not match the pinned {pinned}: refusing to connect")]
    Pin { pinned: String, got: String },
}

pub type Result<T> = std::result::Result<T, Error>;

pub type Fingerprint = [u8; 32];

pub fn fingerprint(cert_der: &[u8]) -> Fingerprint {
    *blake3::hash(cert_der).as_bytes()
}

/// Keep-alives every 2 s; a peer silent for 15 s is gone (a player
/// sees "the server stopped responding" that long after it did).
fn transport() -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(Duration::from_secs(2)));
    t.max_idle_timeout(Some(Duration::from_secs(15).try_into().expect("fits")));
    t
}

/// ring rather than aws-lc-rs: aws-lc-rs needs CMake and NASM to build on
/// Windows. rustls marks ring deprecated only because it lacks post-quantum
/// key exchange; revisit when a pure-Rust PQ provider is available.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The server's certificate and key, created on first start and kept in
/// `dir` so its fingerprint stays the same across restarts.
pub struct ServerCert {
    pub cert: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
    pub fingerprint: Fingerprint,
}

impl ServerCert {
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let io = |p: &Path| {
            let p = p.to_owned();
            move |source| Error::Io { path: p, source }
        };
        let cert_path = dir.join("server.cert.der");
        let key_path = dir.join("server.key.der");
        let (cert, key) = if cert_path.is_file() && key_path.is_file() {
            (
                std::fs::read(&cert_path).map_err(io(&cert_path))?,
                std::fs::read(&key_path).map_err(io(&key_path))?,
            )
        } else {
            let ck = rcgen::generate_simple_self_signed(vec!["americanm".to_owned()])
                .map_err(|e| Error::Tls(e.to_string()))?;
            let cert = ck.cert.der().to_vec();
            let key = ck.signing_key.serialize_der();
            std::fs::create_dir_all(dir).map_err(io(dir))?;
            am_shared::fsx::write_atomic(&key_path, &key).map_err(|e| Error::Tls(e.to_string()))?;
            am_shared::fsx::write_atomic(&cert_path, &cert)
                .map_err(|e| Error::Tls(e.to_string()))?;
            (cert, key)
        };
        Ok(Self {
            fingerprint: fingerprint(&cert),
            cert: CertificateDer::from(cert),
            key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
        })
    }
}

pub fn server_endpoint(bind: SocketAddr, cert: &ServerCert) -> Result<Endpoint> {
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| Error::Tls(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.clone()], cert.key.clone_key())
        .map_err(|e| Error::Tls(e.to_string()))?;
    tls.alpn_protocols = vec![am_protocol::ALPN.to_vec()];
    let crypto = QuicServerConfig::try_from(tls).map_err(|e| Error::Tls(e.to_string()))?;
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    cfg.transport_config(Arc::new(transport()));
    Endpoint::server(cfg, bind).map_err(|source| Error::Io {
        path: bind.to_string().into(),
        source,
    })
}

/// Accepts exactly the pinned certificate, or with no pin, any one, and
/// records what it saw so the caller can pin it.
#[derive(Debug)]
struct PinVerifier {
    pinned: Option<Fingerprint>,
    seen: Arc<Mutex<Option<Fingerprint>>>,
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let fp = fingerprint(end_entity);
        *self.seen.lock().unwrap() = Some(fp);
        match self.pinned {
            Some(p) if p != fp => Err(rustls::Error::General(
                "certificate does not match the pinned fingerprint".into(),
            )),
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Connected {
    pub fingerprint: Fingerprint,
    /// No pin existed: the caller should store this one.
    pub first_contact: bool,
}

/// Connects to `addr`. `pinned`: the fingerprint this server must have.
pub async fn connect(
    addr: SocketAddr,
    pinned: Option<Fingerprint>,
) -> Result<(Endpoint, Connection, Connected)> {
    let seen = Arc::new(Mutex::new(None));
    let provider = provider();
    let verifier = PinVerifier {
        pinned,
        seen: seen.clone(),
        algs: provider.signature_verification_algorithms,
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| Error::Tls(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    tls.alpn_protocols = vec![am_protocol::ALPN.to_vec()];
    let crypto = QuicClientConfig::try_from(tls).map_err(|e| Error::Tls(e.to_string()))?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(crypto));
    cfg.transport_config(Arc::new(transport()));
    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse().unwrap()
    } else {
        "0.0.0.0:0".parse().unwrap()
    };
    let mut endpoint = Endpoint::client(bind).map_err(|source| Error::Io {
        path: "client socket".into(),
        source,
    })?;
    endpoint.set_default_client_config(cfg);
    let conn = endpoint
        .connect(addr, "americanm")
        .map_err(|e| Error::Connect(e.to_string()))?
        .await
        .map_err(|e| {
            let got = *seen.lock().unwrap();
            match (pinned, got) {
                (Some(p), Some(g)) if p != g => Error::Pin {
                    pinned: hex::encode(p),
                    got: hex::encode(g),
                },
                _ => Error::Connect(e.to_string()),
            }
        })?;
    let fp = seen
        .lock()
        .unwrap()
        .ok_or_else(|| Error::Tls("no certificate seen".into()))?;
    Ok((
        endpoint,
        conn,
        Connected {
            fingerprint: fp,
            first_contact: pinned.is_none(),
        },
    ))
}

pub async fn write_frame<T: Serialize>(send: &mut SendStream, msg: &T) -> Result<()> {
    send.write_all(&am_protocol::frame(msg))
        .await
        .map_err(|e| Error::Stream(e.to_string()))
}

/// The next frame, or `None` at a clean end of stream.
pub async fn read_frame<T: serde::de::DeserializeOwned>(
    recv: &mut RecvStream,
) -> Result<Option<T>> {
    let mut len = [0u8; 4];
    match recv.read_exact(&mut len).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(Error::Stream(e.to_string())),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(am_protocol::Error::TooLarge(len).into());
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf)
        .await
        .map_err(|e| Error::Stream(e.to_string()))?;
    Ok(Some(am_protocol::decode(&buf)?))
}

/// Sends `msg` as a datagram; false if it was dropped at once (too large,
/// or the peer takes none).
pub fn send_datagram<T: Serialize>(conn: &Connection, msg: &T) -> bool {
    // Datagrams are best effort: too large or congested means dropped,
    // and the next state update replaces this one anyway.
    conn.send_datagram(bytes::Bytes::from(am_protocol::encode(msg)))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_protocol::{ClientMsg, ServerMsg};

    #[tokio::test]
    async fn pinned_connection_frames_and_datagrams() {
        let dir = tempfile::tempdir().unwrap();
        let cert = ServerCert::load_or_create(dir.path()).unwrap();
        // Same certificate after a restart.
        assert_eq!(
            ServerCert::load_or_create(dir.path()).unwrap().fingerprint,
            cert.fingerprint
        );
        let server = server_endpoint("127.0.0.1:0".parse().unwrap(), &cert).unwrap();
        let addr = server.local_addr().unwrap();

        // Keeps the endpoint answering after the first connection's task ends.
        let server2 = server.clone();
        let srv = tokio::spawn(async move {
            let conn = server.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let msg: ClientMsg = read_frame(&mut recv).await.unwrap().unwrap();
            assert_eq!(msg, ClientMsg::Ping { nonce: 7 });
            write_frame(&mut send, &ServerMsg::Pong { nonce: 7 })
                .await
                .unwrap();
            let d = conn.read_datagram().await.unwrap();
            assert_eq!(&d[..], b"state");
            send.finish().unwrap();
            conn.closed().await;
        });

        let (_ep, conn, info) = connect(addr, None).await.unwrap();
        assert!(info.first_contact);
        assert_eq!(info.fingerprint, cert.fingerprint);
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_frame(&mut send, &ClientMsg::Ping { nonce: 7 })
            .await
            .unwrap();
        let reply: ServerMsg = read_frame(&mut recv).await.unwrap().unwrap();
        assert_eq!(reply, ServerMsg::Pong { nonce: 7 });
        conn.send_datagram(bytes::Bytes::from_static(b"state"))
            .unwrap();
        assert!(read_frame::<ServerMsg>(&mut recv).await.unwrap().is_none());
        conn.close(0u32.into(), b"bye");
        srv.await.unwrap();

        // A wrong pin is refused by the handshake itself, not by a timeout.
        let accept = tokio::spawn(async move { server2.accept().await.unwrap().await.is_err() });
        let started = std::time::Instant::now();
        let err = tokio::time::timeout(Duration::from_secs(10), connect(addr, Some([0; 32])))
            .await
            .expect("pin refusal must not wait for the idle timeout")
            .err()
            .unwrap();
        assert!(matches!(err, Error::Pin { .. }), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            accept.await.unwrap(),
            "the server side sees the refused handshake fail too"
        );
    }
}
