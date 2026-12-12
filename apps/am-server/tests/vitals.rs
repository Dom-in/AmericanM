//! Players' health end to end: what a game reports reaches server scripts
//! (`GetEntityHealth`, `playerDied`, `playerRevived`) and the other
//! players.

use std::time::Duration;

use am_client_core::{JoinOptions, Session, join};
use am_net::identity::Identity;
use am_protocol::{ClientMsg, ServerMsg, Vitals};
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

/// The next message `f` picks, within 5 s.
async fn next<T>(s: &mut Session, mut f: impl FnMut(ServerMsg) -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let m = s.next().await.unwrap().expect("session ended");
            if let Some(t) = f(m) {
                return t;
            }
        }
    })
    .await
    .expect("expected message did not arrive")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deaths_and_health_reach_scripts_and_players() {
    let dir = tempfile::tempdir().unwrap();
    let res = dir.path().join("resources/obit");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("resource.toml"), "[server]\nscripts=[\"s.lua\"]\n").unwrap();
    std::fs::write(
        res.join("s.lua"),
        r#"
        AddEventHandler("playerDied", function(player, killer)
            local ped = GetPlayerPed(player)
            SendChatMessage(-1, ("died %d by %s, health %d armour %d dead %s"):format(
                player, tostring(killer), GetEntityHealth(ped), GetPedArmour(ped),
                tostring(IsPedDeadOrDying(ped))))
        end)
        AddEventHandler("playerRevived", function(player)
            SendChatMessage(-1, ("revived %d, health %d"):format(player, GetEntityHealth(GetPlayerPed(player))))
        end)
        "#,
    )
    .unwrap();
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["obit".into()],
        lan: false,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    let mut a = player(&h, "Victim").await;
    let mut b = player(&h, "Killer").await;
    // A ped exists for scripts once its game reported a place.
    a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (a_id, b_id) = (a.player_id, b.player_id);

    let hurt = Vitals {
        health: 90,
        armour: 25,
        dead: false,
        killer: None,
    };
    a.send(&ClientMsg::Vitals(hurt)).await.unwrap();
    let got = next(&mut b, |m| match m {
        ServerMsg::PlayerVitals { id, vitals } if id == a_id => Some(vitals),
        _ => None,
    })
    .await;
    assert_eq!(got, hurt);

    // Killed by B; then a made-up killer is dropped on the way back to life.
    let dead = Vitals {
        health: 0,
        dead: true,
        killer: Some(b_id),
        ..hurt
    };
    a.send(&ClientMsg::Vitals(dead)).await.unwrap();
    let text = next(&mut b, |m| match m {
        ServerMsg::Chat { text, .. } if text.starts_with("died") => Some(text),
        _ => None,
    })
    .await;
    assert_eq!(
        text,
        format!("died {a_id} by {b_id}, health 0 armour 25 dead true")
    );
    let back = Vitals {
        health: 130,
        ..Default::default()
    };
    a.send(&ClientMsg::Vitals(back)).await.unwrap();
    let text = next(&mut b, |m| match m {
        ServerMsg::Chat { text, .. } if text.starts_with("revived") => Some(text),
        _ => None,
    })
    .await;
    assert_eq!(text, format!("revived {a_id}, health 130"));

    // A newcomer hears everyone's health as it joins.
    let mut c = player(&h, "Late").await;
    let got = next(&mut c, |m| match m {
        ServerMsg::PlayerVitals { id, vitals } if id == a_id => Some(vitals),
        _ => None,
    })
    .await;
    assert_eq!(got, back);

    // Not plausible, or killed by itself: refused, or no killer.
    a.send(&ClientMsg::Vitals(Vitals {
        health: 60_000,
        ..back
    }))
    .await
    .unwrap();
    a.send(&ClientMsg::Vitals(Vitals {
        health: 0,
        dead: true,
        killer: Some(a_id),
        armour: 0,
    }))
    .await
    .unwrap();
    let text = next(&mut b, |m| match m {
        ServerMsg::Chat { text, .. } if text.starts_with("died") => Some(text),
        _ => None,
    })
    .await;
    assert_eq!(
        text,
        format!("died {a_id} by nil, health 0 armour 0 dead true")
    );
}
