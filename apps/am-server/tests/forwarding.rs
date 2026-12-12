//! Every state a player sends reaches the others, also when several come
//! within one server tick.

use std::collections::BTreeSet;
use std::time::Duration;

use am_client_core::{JoinOptions, Session, join};
use am_net::identity::Identity;
use am_protocol::ServerDatagram;
use am_server::ServerConfig;

async fn player(h: &am_server::ServerHandle, name: &str) -> Session {
    join(
        &JoinOptions {
            addr: h.addr,
            name: name.into(),
            password: None,
            game_build: None,
            pinned: Some(h.fingerprint),
        },
        &Identity::generate(),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn states_within_one_tick_all_arrive_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        lan: false,
        // Half a second a tick: the sender's 20 Hz puts ~10 in each.
        tick_rate: 2,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    let mut a = player(&h, "Sender").await;
    let mut b = player(&h, "Watcher").await;
    b.send_state([5.0, 0.0, 10.0], [0.0; 3], 0.0);

    let conn = b.conn.clone();
    let a_id = a.player_id;
    let seen = tokio::spawn(async move {
        let mut seqs = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            while let Ok(d) = conn.read_datagram().await {
                if let Ok(ServerDatagram::States { players, .. }) = am_protocol::decode(&d) {
                    seqs.extend(
                        players
                            .iter()
                            .filter(|(id, _)| *id == a_id)
                            .map(|(_, s)| s.seq),
                    );
                }
            }
        })
        .await;
        seqs
    });
    for i in 0..40 {
        a.send_state([i as f32 * 0.1, 0.0, 10.0], [2.0, 0.0, 0.0], 0.0);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let seqs = seen.await.unwrap();
    // In order, and the last few of every tick, not only the newest: at
    // most 4 are kept a tick, so of 40 at least 4 a tick come through.
    assert!(seqs.windows(2).all(|w| w[0] <= w[1]), "{seqs:?}");
    let distinct: BTreeSet<u32> = seqs.iter().copied().collect();
    assert!(
        distinct.len() >= 12,
        "only {} states: {seqs:?}",
        distinct.len()
    );
    drop(b);
}

/// How many of a moving player's states a watcher at the origin hears in
/// `secs`, the mover sending at 20 Hz from `at`.
async fn heard(at: [f32; 3], secs: u64) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        lan: false,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    let mut a = player(&h, "Mover").await;
    let mut b = player(&h, "Watcher").await;
    b.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
    let conn = b.conn.clone();
    let a_id = a.player_id;
    let seen = tokio::spawn(async move {
        let mut n = 0;
        let _ = tokio::time::timeout(Duration::from_secs(secs), async {
            while let Ok(d) = conn.read_datagram().await {
                if let Ok(ServerDatagram::States { players, .. }) = am_protocol::decode(&d) {
                    n += players.iter().filter(|(id, _)| *id == a_id).count();
                }
            }
        })
        .await;
        n
    });
    for i in 0..secs * 20 {
        a.send_state(
            [at[0] + i as f32 * 0.05, at[1], at[2]],
            [1.0, 0.0, 0.0],
            0.0,
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let n = seen.await.unwrap();
    drop(b);
    n
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn far_players_come_less_often() {
    let (near, far) = tokio::join!(heard([20.0, 0.0, 10.0], 3), heard([300.0, 0.0, 10.0], 3));
    // About 20 a second near, 5 far.
    assert!(near >= 40, "near: {near}");
    assert!(far >= 8 && far * 2 < near, "far: {far}, near: {near}");
}
