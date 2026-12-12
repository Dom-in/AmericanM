//! Movement checks end to end: a player that teleports is flagged to
//! scripts and, in `kick` mode, kicked.

use std::time::Duration;

use am_client_core::{JoinOptions, join};
use am_net::identity::Identity;
use am_protocol::ServerMsg;
use am_server::ServerConfig;
use am_server::movecheck::Mode;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn teleports_are_told_to_scripts_then_kicked() {
    let dir = tempfile::tempdir().unwrap();
    let res = dir.path().join("resources/watch");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("resource.toml"), "[server]\nscripts=[\"s.lua\"]\n").unwrap();
    std::fs::write(
        res.join("s.lua"),
        r#"
        AddEventHandler("playerBadMovement", function(player, reason, d)
            SendChatMessage(player, reason .. " " .. math.floor(d.distance))
        end)
        "#,
    )
    .unwrap();
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["watch".into()],
        lan: false,
        ..Default::default()
    };
    cfg.movement.check = Mode::Kick;
    cfg.movement.join_grace = 0;
    let h = am_server::start(cfg, dir.path()).unwrap();
    let mut s = join(
        &JoinOptions {
            addr: h.addr,
            name: "Jumper".into(),
            password: None,
            game_build: None,
            pinned: Some(h.fingerprint),
        },
        &Identity::generate(),
    )
    .await
    .unwrap();

    // Walking is fine; then back and forth 5 km every 100 ms.
    s.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.send_state([0.5, 0.0, 10.0], [0.0; 3], 0.0);
    let sender = s.state_sender();
    let jumps = tokio::spawn(async move {
        for i in 0..20 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let x = if i % 2 == 0 { 5000.5 } else { 0.5 };
            sender.send([x, 0.0, 10.0], [0.0; 3], 0.0);
        }
    });

    let mut told = Vec::new();
    let mut kicked = None;
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while let Ok(Some(m)) = s.next().await {
            match m {
                ServerMsg::Chat { text, .. } => told.push(text),
                ServerMsg::Kicked { reason } => {
                    kicked = Some(reason);
                    break;
                }
                _ => {}
            }
        }
    })
    .await;
    jumps.abort();
    assert!(
        told.iter().any(|t| t == "teleport 5000"),
        "scripts were told: {told:?}"
    );
    assert_eq!(kicked.as_deref(), Some("impossible movement"));
}
