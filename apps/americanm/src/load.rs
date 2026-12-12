//! `americanm load`: many bots in one place, for measuring the server.
//!
//! Every bot joins with its own throwaway key and walks a small circle of
//! its own inside a disc round `--around`, through the bad network of
//! `--delay`/`--jitter`/`--loss`/`--reorder` if asked. After `--secs` it
//! prints what the bots received and, with `--metrics`, what the server's
//! metrics say about the same time.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::netem::{Impair, Netem};

pub struct Options {
    pub bots: usize,
    pub around: [f32; 3],
    /// Bots stand within this many metres of `around`.
    pub spread: f32,
    /// How long to measure, after every bot joined.
    pub secs: u64,
    pub impair: Impair,
    /// The server's metrics listener (`[metrics]`), for tick time and
    /// drops.
    pub metrics: Option<std::net::SocketAddr>,
}

/// What all bots received, counted as it arrives.
#[derive(Default)]
struct Counts {
    bytes: AtomicU64,
    datagrams: AtomicU64,
    /// Other players' entries in state datagrams.
    entries: AtomicU64,
    /// New states (a higher `seq` than the last one seen from that player).
    fresh: AtomicU64,
    /// `seq` numbers skipped between two new states.
    missed: AtomicU64,
}

/// Where bot `i` of `n` walks: a circle of 2 m round a point of a
/// sunflower spread over the disc, so they stand evenly apart.
pub fn spot(center: [f32; 3], spread: f32, i: usize, n: usize) -> [f32; 3] {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    let r = spread * ((i as f32 + 0.5) / n.max(1) as f32).sqrt();
    let a = golden * i as f32;
    [center[0] + r * a.cos(), center[1] + r * a.sin(), center[2]]
}

fn metrics(addr: std::net::SocketAddr) -> Result<serde_json::Value> {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    c.set_read_timeout(Some(Duration::from_secs(3)))?;
    write!(
        c,
        "GET /metrics.json HTTP/1.1\r\nHost: load\r\nConnection: close\r\n\r\n"
    )?;
    let mut out = String::new();
    c.read_to_string(&mut out)?;
    let body = out.split_once("\r\n\r\n").context("no HTTP body")?.1;
    Ok(serde_json::from_str(body)?)
}

pub fn run(
    rt: &tokio::runtime::Runtime,
    sa: std::net::SocketAddr,
    pinned: Option<[u8; 32]>,
    o: Options,
) -> Result<()> {
    let counts = Arc::new(Counts::default());
    rt.block_on(async {
        let mut sessions = Vec::new();
        let mut lost = Vec::new();
        print!("joining {} bots", o.bots);
        for i in 0..o.bots {
            let identity = am_net::identity::Identity::generate();
            let s = am_client_core::join(
                &am_client_core::JoinOptions {
                    addr: sa,
                    name: format!("Load{i}"),
                    password: std::env::var("AMERICANM_PASSWORD").ok(),
                    game_build: None,
                    pinned,
                },
                &identity,
            )
            .await
            .with_context(|| format!("bot {i} could not join"))?;
            let me = s.player_id;

            // Receiving: count bytes, entries and missed sequence numbers.
            let conn = s.conn.clone();
            let c = counts.clone();
            tokio::spawn(async move {
                let mut last: HashMap<u32, u32> = HashMap::new();
                while let Ok(d) = conn.read_datagram().await {
                    c.bytes.fetch_add(d.len() as u64, Relaxed);
                    c.datagrams.fetch_add(1, Relaxed);
                    let Ok(am_protocol::ServerDatagram::States { players, .. }) =
                        am_protocol::decode(&d)
                    else {
                        continue;
                    };
                    for (id, st) in players.iter().filter(|(id, _)| *id != me) {
                        c.entries.fetch_add(1, Relaxed);
                        match last.get(id) {
                            Some(&seq) if st.seq <= seq => {}
                            Some(&seq) => {
                                c.fresh.fetch_add(1, Relaxed);
                                c.missed.fetch_add(u64::from(st.seq - seq - 1), Relaxed);
                                last.insert(*id, st.seq);
                            }
                            None => {
                                c.fresh.fetch_add(1, Relaxed);
                                last.insert(*id, st.seq);
                            }
                        }
                    }
                }
            });

            // Sending at 20 Hz, through the bad network if asked.
            let sender = s.state_sender();
            let impair = Impair {
                seed: o.impair.seed.wrapping_add(i as u64),
                ..o.impair
            };
            let impaired = (!impair.is_off())
                .then(|| crate::netem::spawn(sender.clone(), Netem::new(impair)));
            let center = spot(o.around, o.spread, i, o.bots);
            let phase = i as f32 * 0.37;
            let l = Arc::new(AtomicU64::new(0));
            lost.push(l.clone());
            tokio::spawn(async move {
                let start = Instant::now();
                let mut tick = tokio::time::interval(Duration::from_millis(50));
                while !sender.closed() {
                    tick.tick().await;
                    let t = start.elapsed().as_secs_f32() + phase;
                    let (pos, vel, heading) = crate::bot::orbit_at(center, 2.0, 1.5, t);
                    let d = am_protocol::ClientDatagram::State(sender.state(pos, vel, heading));
                    match &impaired {
                        Some((tx, _)) => {
                            if tx.send(d).is_err() {
                                l.fetch_add(1, Relaxed);
                            }
                        }
                        None => sender.send_datagram(&d),
                    }
                }
            });
            sessions.push(s);
            if i % 16 == 15 {
                print!(" {}", i + 1);
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
        }
        println!(" - all in");

        // Control messages are read so the server never waits on a bot.
        let mut readers = Vec::new();
        let conns: Vec<_> = sessions.iter().map(|s| s.conn.clone()).collect();
        for mut s in sessions {
            readers.push(tokio::spawn(async move {
                while let Ok(Some(_)) = s.next().await {}
            }));
        }

        // Let every bot see the others before measuring.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let before = o.metrics.map(metrics).transpose()?;
        let base = snapshot(&counts);
        let t0 = Instant::now();
        tokio::time::sleep(Duration::from_secs(o.secs)).await;
        let secs = t0.elapsed().as_secs_f64();
        let after = o.metrics.map(metrics).transpose()?;
        let now = snapshot(&counts);
        let d: Vec<f64> = now.iter().zip(&base).map(|(a, b)| (a - b) as f64).collect();
        let [bytes, datagrams, entries, fresh, missed] = d[..] else {
            unreachable!()
        };
        let n = o.bots as f64;
        println!("{} bots for {secs:.0} s, network: {}", o.bots, o.impair);
        println!(
            "each bot received {:.1} KiB/s in {:.1} datagrams/s: {:.0} player entries/s, {:.0} new states/s",
            bytes / 1024.0 / secs / n,
            datagrams / secs / n,
            entries / secs / n,
            fresh / secs / n,
        );
        println!(
            "states never seen: {:.1}% (sequence numbers skipped among new states)",
            100.0 * missed / (fresh + missed).max(1.0)
        );
        if let (Some(a), Some(b)) = (after, before) {
            let f = |k: &str| a[k].as_f64().unwrap_or(0.0) - b[k].as_f64().unwrap_or(0.0);
            let ticks = f("ticks_total").max(1.0);
            let players = a["players"].as_f64().unwrap_or(n).max(1.0);
            let cpu = a["cpu_seconds_total"].as_f64().zip(b["cpu_seconds_total"].as_f64());
            println!(
                "server: tick avg {:.3} ms, max {:.3} ms in the last second; {:.1} KiB/s out per player, {:.1} KiB/s in per player; {:.0} datagrams dropped; cpu {}",
                f("tick_seconds_total") / ticks * 1e3,
                a["tick_max_seconds"].as_f64().unwrap_or(0.0) * 1e3,
                f("network_sent_bytes_total") / 1024.0 / secs / players,
                f("network_received_bytes_total") / 1024.0 / secs / players,
                f("datagrams_dropped_total"),
                cpu.map_or("unknown".into(), |(a, b)| format!(
                    "{:.0}% of one core",
                    100.0 * (a - b) / secs
                )),
            );
        }
        let lost: u64 = lost.iter().map(|l| l.load(Relaxed)).sum();
        if lost > 0 {
            println!("({lost} states could not be queued for the bad network)");
        }
        // Leave at once, so the next run does not meet these bots.
        for c in &conns {
            c.close(0u32.into(), b"load test over");
        }
        for r in readers {
            r.abort();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(())
    })
}

fn snapshot(c: &Counts) -> [u64; 5] {
    [
        c.bytes.load(Relaxed),
        c.datagrams.load(Relaxed),
        c.entries.load(Relaxed),
        c.fresh.load(Relaxed),
        c.missed.load(Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bots_stand_apart_inside_the_disc() {
        let c = [100.0, -50.0, 10.0];
        let n = 128;
        let spots: Vec<_> = (0..n).map(|i| spot(c, 30.0, i, n)).collect();
        for (i, a) in spots.iter().enumerate() {
            let r = ((a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2)).sqrt();
            assert!(r <= 30.0, "spot {i} at {r} m");
            for b in &spots[..i] {
                let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                assert!(d > 1.0, "spots {i} too close: {d}");
            }
        }
    }
}
