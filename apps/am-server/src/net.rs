//! Connection tasks: handshake, per-connection limits, relaying between
//! the socket and the simulation, and resource file downloads.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use am_net::{Connection, Endpoint, RecvStream, SendStream, read_frame, write_frame};
use am_protocol::{ClientDatagram, ClientMsg, FileRequest, PROTOCOL_VERSION, ServerMsg};
use anyhow::{Context, anyhow, bail};
use tokio::time::timeout;

use crate::{Inbound, JoinReply, Out, Shared};

const HANDSHAKE: Duration = Duration::from_secs(10);
/// Control messages a client may send: a burst of 60, then 20 a second.
const MSG_BURST: f32 = 60.0;
const MSG_RATE: f32 = 20.0;
/// State datagrams beyond this many a second are dropped.
const STATE_RATE: u32 = 120;
/// Voice frames beyond this many a second are dropped (one every 20 ms
/// is 50; a little more for bursts after a stall).
const VOICE_RATE: u32 = 60;

pub async fn accept_loop(ep: Endpoint, shared: Arc<Shared>, inbound: Sender<Inbound>) {
    while let Some(incoming) = ep.accept().await {
        let (shared, inbound) = (shared.clone(), inbound.clone());
        tokio::spawn(async move {
            let remote = incoming.remote_address();
            let Ok(conn) = incoming.await else { return };
            if let Err(e) = session(conn, shared, inbound).await {
                tracing::debug!(%remote, "connection ended: {e:#}");
            }
        });
    }
}

async fn reject(send: &mut SendStream, conn: &Connection, reason: &str) -> anyhow::Result<()> {
    write_frame(
        send,
        &ServerMsg::Rejected {
            reason: reason.into(),
        },
    )
    .await?;
    let _ = send.finish();
    let _ = timeout(Duration::from_secs(2), conn.closed()).await;
    bail!("rejected: {reason}")
}

async fn session(
    conn: Connection,
    shared: Arc<Shared>,
    inbound: Sender<Inbound>,
) -> anyhow::Result<()> {
    let (mut send, mut recv) = timeout(HANDSHAKE, conn.accept_bi()).await??;
    let first: ClientMsg = timeout(HANDSHAKE, read_frame(&mut recv))
        .await??
        .context("closed before hello")?;
    let (name, public_key, game_build) = match first {
        ClientMsg::Query => {
            let info = shared.info.read().unwrap().clone();
            write_frame(&mut send, &ServerMsg::Info(info)).await?;
            let _ = send.finish();
            let _ = timeout(Duration::from_secs(2), conn.closed()).await;
            return Ok(());
        }
        ClientMsg::Hello {
            protocol,
            name,
            password,
            game_build,
            public_key,
            ..
        } => {
            if protocol != PROTOCOL_VERSION {
                return reject(
                    &mut send,
                    &conn,
                    &format!("protocol {protocol}, this server speaks {PROTOCOL_VERSION}"),
                )
                .await;
            }
            if am_protocol::valid_name(&name).is_err() {
                return reject(&mut send, &conn, "invalid player name").await;
            }
            if let Some(want) = &shared.password
                && password.as_deref() != Some(want.as_str())
            {
                return reject(&mut send, &conn, "wrong password").await;
            }
            (name, public_key, game_build)
        }
        _ => bail!("first message was not hello or query"),
    };

    let nonce: [u8; 32] = rand::random();
    write_frame(&mut send, &ServerMsg::Challenge { nonce }).await?;
    let signature = match timeout(HANDSHAKE, read_frame::<ClientMsg>(&mut recv)).await?? {
        Some(ClientMsg::Auth { signature }) => signature,
        _ => bail!("no auth"),
    };
    if !am_net::identity::verify_challenge(&public_key, &nonce, &signature) {
        return reject(&mut send, &conn, "authentication failed").await;
    }

    let (out_tx, out_rx) = tokio::sync::mpsc::channel(512);
    let ping = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let (reply_tx, mut reply_rx) = tokio::sync::mpsc::unbounded_channel();
    inbound
        .send(Inbound::Join {
            name,
            public_key,
            game_build,
            out: out_tx,
            ping: ping.clone(),
            reply: reply_tx,
        })
        .map_err(|_| anyhow!("server shutting down"))?;
    // Resources may hold the join (deferrals): their messages go to the
    // client meanwhile.
    let (player, welcome) = loop {
        tokio::select! {
            m = reply_rx.recv() => match m {
                Some(JoinReply::Wait(text)) => {
                    write_frame(&mut send, &ServerMsg::Deferral { text }).await?;
                }
                Some(JoinReply::Done(Ok(x))) => break x,
                Some(JoinReply::Done(Err(reason))) => {
                    return reject(&mut send, &conn, &reason).await;
                }
                None => bail!("server shutting down"),
            },
            _ = conn.closed() => bail!("left while joining"),
        }
    };
    write_frame(&mut send, &welcome).await?;

    // UDP bytes of this connection already added to the server's totals.
    let mut counted = (0, 0);
    let reason = tokio::select! {
        r = read_control(recv, player, &inbound) => r,
        r = read_states(&conn, player, &inbound) => r,
        r = serve_files(&conn, &shared) => r,
        r = write_out(send, &conn, out_rx, &shared) => r,
        r = measure_ping(&conn, &ping, &shared, &mut counted) => r,
    };
    count_traffic(&conn, &shared, &mut counted);
    let _ = inbound.send(Inbound::Left {
        player,
        reason: reason.clone(),
    });
    conn.close(0u32.into(), reason.as_bytes());
    Ok(())
}

async fn read_control(mut recv: RecvStream, player: u32, inbound: &Sender<Inbound>) -> String {
    let mut tokens = MSG_BURST;
    let mut last = Instant::now();
    loop {
        let msg = match read_frame::<ClientMsg>(&mut recv).await {
            Ok(Some(m)) => m,
            Ok(None) => return "left".into(),
            Err(e) => return format!("connection lost ({e})"),
        };
        let now = Instant::now();
        tokens = (tokens + now.duration_since(last).as_secs_f32() * MSG_RATE).min(MSG_BURST);
        last = now;
        if tokens < 1.0 {
            return "sending too many messages".into();
        }
        tokens -= 1.0;
        match msg {
            ClientMsg::Hello { .. } | ClientMsg::Auth { .. } | ClientMsg::Query => {
                return "protocol violation".into();
            }
            msg => {
                if inbound.send(Inbound::Msg { player, msg }).is_err() {
                    return "server shutting down".into();
                }
            }
        }
    }
}

async fn read_states(conn: &Connection, player: u32, inbound: &Sender<Inbound>) -> String {
    let mut window = Instant::now();
    let (mut count, mut voice) = (0, 0);
    loop {
        let Ok(d) = conn.read_datagram().await else {
            return "connection lost".into();
        };
        if window.elapsed() >= Duration::from_secs(1) {
            window = Instant::now();
            (count, voice) = (0, 0);
        }
        let decoded = am_protocol::decode(&d);
        // Voice has its own budget so talking never starves position updates.
        let budget = if matches!(decoded, Ok(ClientDatagram::Voice { .. })) {
            voice += 1;
            voice <= VOICE_RATE
        } else {
            count += 1;
            count <= STATE_RATE
        };
        if !budget {
            continue;
        }
        let msg = match decoded {
            Ok(ClientDatagram::Voice { target, frame }) => Inbound::Voice {
                player,
                target,
                frame,
            },
            Ok(ClientDatagram::State(state)) => Inbound::State { player, state },
            Ok(ClientDatagram::Entity(id, state)) => Inbound::EntityState { player, id, state },
            Err(_) => continue,
        };
        if inbound.send(msg).is_err() {
            return "server shutting down".into();
        }
    }
}

async fn serve_files(conn: &Connection, shared: &Arc<Shared>) -> String {
    loop {
        let Ok((mut send, mut recv)) = conn.accept_bi().await else {
            return "connection lost".into();
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let Ok(Ok(Some(FileRequest { blake3 }))) =
                timeout(HANDSHAKE, read_frame::<FileRequest>(&mut recv)).await
            else {
                return;
            };
            let path = shared.files.read().unwrap().get(&blake3).cloned();
            let bytes = match path {
                Some(p) => tokio::fs::read(&p).await.ok(),
                None => None,
            };
            // Served only if the file on disk still is what was announced.
            match bytes {
                Some(b) if blake3::hash(&b).as_bytes() == &blake3 => {
                    let _ = send.write_all(&b).await;
                    let _ = send.finish();
                }
                _ => {
                    let _ = send.reset(1u32.into());
                }
            }
        });
    }
}

async fn write_out(
    mut send: SendStream,
    conn: &Connection,
    mut out: tokio::sync::mpsc::Receiver<Out>,
    shared: &Shared,
) -> String {
    while let Some(o) = out.recv().await {
        match o {
            Out::Msg(m) => {
                if write_frame(&mut send, &m).await.is_err() {
                    return "connection lost".into();
                }
            }
            Out::Datagram(d) => {
                if !am_net::send_datagram(conn, &d) {
                    shared
                        .dropped
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Out::Close(reason) => {
                let _ = write_frame(
                    &mut send,
                    &ServerMsg::Kicked {
                        reason: reason.clone(),
                    },
                )
                .await;
                let _ = send.finish();
                tokio::time::sleep(Duration::from_millis(200)).await;
                return format!("kicked: {reason}");
            }
        }
    }
    "server shutting down".into()
}

/// Keeps `ping` at the connection's round-trip time (ms), once a second,
/// for `GetPlayerPing`, and adds its traffic to the server's totals. Never
/// ends by itself.
async fn measure_ping(
    conn: &Connection,
    ping: &std::sync::atomic::AtomicU32,
    shared: &Shared,
    counted: &mut (u64, u64),
) -> String {
    loop {
        count_traffic(conn, shared, counted);
        let ms = u32::try_from(conn.rtt().as_millis()).unwrap_or(u32::MAX);
        ping.store(ms, std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// Adds what `conn` sent and received since the last call to the server's
/// totals.
fn count_traffic(conn: &Connection, shared: &Shared, counted: &mut (u64, u64)) {
    use std::sync::atomic::Ordering::Relaxed;
    let s = conn.stats();
    let (tx, rx) = (s.udp_tx.bytes, s.udp_rx.bytes);
    shared.sent.fetch_add(tx.saturating_sub(counted.0), Relaxed);
    shared
        .received
        .fetch_add(rx.saturating_sub(counted.1), Relaxed);
    *counted = (tx, rx);
}
