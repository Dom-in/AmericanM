//! A real server on loopback, real QUIC clients, real Lua resources.

use std::path::Path;
use std::time::Duration;

use am_client_core::{JoinOptions, Session, join, query};
use am_net::identity::Identity;
use am_protocol::value::{decode_list, encode_list};
use am_protocol::{ClientMsg, ServerDatagram, ServerMsg, Value};
use am_server::{Inbound, ServerConfig};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn server(password: Option<&str>) -> (tempfile::TempDir, am_server::ServerHandle) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/base/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(dir.path(), "resources/base/s.lua", "BASE_LOADED = true\n");
    write(
        dir.path(),
        "resources/chat/resource.toml",
        "version=\"2.0.0\"\ndependencies=[\"base\"]\n[server]\nscripts=[\"server.lua\"]\n[client]\nscripts=[\"client.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/chat/server.lua",
        r#"
        RegisterNetEvent("chat:ping", function(text, n)
            TriggerClientEvent("chat:pong", source, text, n + 1, GetPlayerName(source))
        end)
        AddEventHandler("server:only", function() DropPlayer(source, "should never run") end)
        RegisterCommand("secret", function(src) SendChatMessage(src, "secret ok") end, true)
        RegisterCommand("hello", function(src) SendChatMessage(src, "hello ok") end)
        "#,
    );
    write(
        dir.path(),
        "resources/chat/client.lua",
        "-- runs on clients\n",
    );
    let cfg = ServerConfig {
        name: "Test server".into(),
        bind: "127.0.0.1:0".parse().unwrap(),
        max_players: 3,
        password: password.map(str::to_owned),
        ensure: vec!["chat".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    (dir, h)
}

fn opts(h: &am_server::ServerHandle, name: &str) -> JoinOptions {
    JoinOptions {
        addr: h.addr,
        name: name.into(),
        password: None,
        game_build: None,
        pinned: Some(h.fingerprint),
    }
}

async fn wait_for(s: &mut Session, mut f: impl FnMut(&ServerMsg) -> bool) -> ServerMsg {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let m = s.next().await.unwrap().expect("session ended");
            if f(&m) {
                return m;
            }
        }
    })
    .await
    .expect("expected message did not arrive")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn players_events_commands_resources_and_state() {
    let (_dir, h) = server(None);
    // Resources start asynchronously on the simulation thread.
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (info, conn, _rtt) = query(h.addr, None).await.unwrap();
    assert_eq!(
        (info.name.as_str(), info.players, info.locked),
        ("Test server", 0, false)
    );
    assert_eq!(conn.fingerprint, h.fingerprint);

    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    assert_eq!(
        a.resources
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["base", "chat"]
    );
    let mut b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    // Everyone, Bob too.
    assert_eq!(b.players.len(), 2);
    assert!(
        b.players
            .iter()
            .any(|p| p.id == b.player_id && p.name == "Bob")
    );
    wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::PlayerJoined(p) if p.name == "Bob"),
    )
    .await;

    // A name in use gets a number instead of a refusal.
    let dup = join(&opts(&h, "alice"), &Identity::generate())
        .await
        .unwrap();
    wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::PlayerJoined(p) if p.name == "alice (2)"),
    )
    .await;
    drop(dup);

    // A registered net event round trip through Lua.
    a.send(&ClientMsg::Event {
        name: "chat:ping".into(),
        args: encode_list(&[Value::Str("hi".into()), Value::Int(41)]),
    })
    .await
    .unwrap();
    let pong = wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Event { name, .. } if name == "chat:pong"),
    )
    .await;
    let ServerMsg::Event { args, .. } = pong else {
        unreachable!()
    };
    assert_eq!(
        decode_list(&args).unwrap(),
        [
            Value::Str("hi".into()),
            Value::Int(42),
            Value::Str("Alice".into())
        ]
    );

    // A server-only event sent by a client is dropped (the handler would kick).
    a.send(&ClientMsg::Event {
        name: "server:only".into(),
        args: encode_list(&[]),
    })
    .await
    .unwrap();

    // Restricted command without permission, open command with.
    a.send(&ClientMsg::Command {
        line: "/secret".into(),
    })
    .await
    .unwrap();
    wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Notify { text } if text.contains("may not use secret")),
    )
    .await;
    a.send(&ClientMsg::Command {
        line: "hello".into(),
    })
    .await
    .unwrap();
    wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Chat { from: None, text } if text == "hello ok"),
    )
    .await;

    // Client files download and verify.
    let cache = tempfile::tempdir().unwrap();
    assert_eq!(a.sync_resources(cache.path()).await.unwrap(), 1);
    assert_eq!(
        a.sync_resources(cache.path()).await.unwrap(),
        0,
        "second sync uses the cache"
    );

    // State: Bob is near Alice, so Alice hears about him.
    for _ in 0..10 {
        a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
        b.send_state([50.0, 0.0, 10.0], [0.0; 3], 0.0);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let d = tokio::time::timeout(Duration::from_secs(3), a.next_datagram())
        .await
        .unwrap()
        .unwrap();
    let ServerDatagram::States { players, .. } = d else {
        panic!("expected player states, got {d:?}")
    };
    assert_eq!(players.len(), 1);
    assert_eq!(players[0].0, b.player_id);
    assert_eq!(players[0].1.pos, [50.0, 0.0, 10.0]);

    // Console kick reaches the player; the others are told.
    h.inbound
        .send(Inbound::Console(format!("kick {} testing", b.player_id)))
        .unwrap();
    wait_for(
        &mut b,
        |m| matches!(m, ServerMsg::Kicked { reason } if reason == "testing"),
    )
    .await;
    wait_for(&mut a, |m| matches!(m, ServerMsg::PlayerLeft { .. })).await;
    a.close("done").await;
    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_ban_and_flood() {
    let (dir, h) = server(Some("pw"));
    let mut o = opts(&h, "Carl");
    assert!(
        join(&o, &Identity::generate())
            .await
            .unwrap_err()
            .to_string()
            .contains("wrong password")
    );
    o.password = Some("pw".into());
    let id = Identity::generate();
    let s = join(&o, &id).await.unwrap();

    h.inbound
        .send(Inbound::Console(format!("ban {}", s.player_id)))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let err = join(&o, &id).await.unwrap_err().to_string();
    assert!(err.contains("banned"), "{err}");
    assert!(
        std::fs::read_to_string(dir.path().join("bans.toml"))
            .unwrap()
            .contains("key:")
    );

    // Flooding control messages gets the client dropped.
    o.name = "Flood".into();
    let mut f = join(&o, &Identity::generate()).await.unwrap();
    for i in 0..200 {
        if f.send(&ClientMsg::Ping { nonce: i }).await.is_err() {
            break;
        }
    }
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match f.next().await {
                Ok(Some(_)) => continue,
                _ => return,
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "flooding client was not disconnected");
    h.shutdown();
}

#[tokio::test]
async fn reconnecting_replaces_the_old_session() {
    let (_dir, h) = server(None);
    let o = opts(&h, "Dana");
    let id = Identity::generate();
    let mut old = join(&o, &id).await.unwrap();
    // The same key joins again before the old connection timed out (the
    // game was closed or crashed): the new session wins.
    let new = join(&o, &id).await.unwrap();
    assert_ne!(new.player_id, old.player_id);
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match old.next().await {
                Ok(Some(_)) => continue,
                _ => return,
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the old session was not closed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn convars_state_bags_and_timers_reach_clients() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/rp/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/rp/s.lua",
        r#"
        GlobalState.round = GetConvarInt("start_round", 0)
        AddEventHandler("playerJoining", function()
            local id = source
            SetTimeout(100, function()
                Player(id).state:set("job", "taxi")
            end)
        end)
        AddStateBagChangeHandler("job", nil, function(bag, key, value)
            GlobalState.lastJob = bag .. "=" .. value
        end)
        "#,
    );
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["rp".into()],
        tick_rate: 30,
        ..Default::default()
    };
    cfg.convars.insert("start_round".into(), "4".into());
    cfg.replicated_convars
        .insert("game_mode".into(), "race".into());
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let me = a.player_id;
    let ServerMsg::Convars(list) = wait_for(&mut a, |m| matches!(m, ServerMsg::Convars(_))).await
    else {
        unreachable!()
    };
    // Server-only ConVars stay on the server.
    assert_eq!(list, [("game_mode".to_string(), "race".to_string())]);
    let mut got = Vec::new();
    while got.len() < 3 {
        if let ServerMsg::StateBag { bag, key, value } =
            wait_for(&mut a, |m| matches!(m, ServerMsg::StateBag { .. })).await
        {
            got.push((bag, key, decode_list(&value).unwrap().remove(0)));
        }
    }
    assert_eq!(
        got,
        [
            ("global".into(), "round".into(), Value::Int(4)),
            (
                format!("player:{me}"),
                "job".into(),
                Value::Str("taxi".into())
            ),
            (
                "global".into(),
                "lastJob".into(),
                Value::Str(format!("player:{me}=taxi"))
            ),
        ]
    );

    h.inbound
        .send(Inbound::Console("setr game_mode deathmatch".into()))
        .unwrap();
    let ServerMsg::Convars(list) = wait_for(&mut a, |m| matches!(m, ServerMsg::Convars(_))).await
    else {
        unreachable!()
    };
    assert_eq!(list, [("game_mode".to_string(), "deathmatch".to_string())]);
}

/// The OneSync-like flow: a script makes a vehicle, the nearest player is
/// made its owner, its state reaches the other player, ownership moves when
/// the owner leaves, and a routing bucket hides it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entities_owners_scope_and_buckets() {
    use am_protocol::{EntityKind, EntityState};
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/cars/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/cars/s.lua",
        r#"
        RegisterCommand("car", function(src)
            CAR = CreateVehicle("sultan", 10.0, 0.0, 10.0, 90.0)
            Entity(CAR).state.fuel = 50
            SendChatMessage(src, "car " .. CAR .. " " .. GetEntityType(CAR) .. " " .. string.format("%08x", GetEntityModel(CAR) & 0xffffffff) .. " " .. tostring(GetEntityModel(CAR) == GetModelKey("sultan")))
        end)
        RegisterCommand("where", function(src)
            local x, y, z = table.unpack(GetEntityCoords(CAR))
            SendChatMessage(src, string.format("%.0f %.0f %.0f owner %s", x, y, z, tostring(NetworkGetEntityOwner(CAR))))
        end)
        RegisterCommand("hide", function(src)
            SetPlayerRoutingBucket(src, 5)
            SendChatMessage(src, "bucket " .. GetPlayerRoutingBucket(src))
        end)
        RegisterCommand("del", function(src)
            SendChatMessage(src, "deleted " .. tostring(DeleteEntity(CAR)) .. " " .. #GetAllVehicles())
        end)
        AddEventHandler("entityCreated", function(id) SendChatMessage(-1, "created " .. id) end)
        AddEventHandler("entityRemoved", function(id) SendChatMessage(-1, "removed " .. id) end)
        "#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["cars".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let mut b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    // Alice next to where the car will be, Bob 100 m away.
    for _ in 0..3 {
        a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
        b.send_state([100.0, 0.0, 10.0], [0.0; 3], 0.0);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let chat = |m: &ServerMsg| matches!(m, ServerMsg::Chat { .. });
    let text = |m: ServerMsg| match m {
        ServerMsg::Chat { text, .. } => text,
        _ => unreachable!(),
    };
    a.send(&ClientMsg::Command { line: "car".into() })
        .await
        .unwrap();
    let said = text(wait_for(&mut a, chat).await);
    assert_eq!(
        said,
        format!("car 1 2 {:08x} true", am_protocol::model_key("sultan")),
        "{said}"
    );
    wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Chat { text, .. } if text == "created 1"),
    )
    .await;

    // Both see it; Alice, the nearest, owns it.
    let alice = a.player_id;
    for s in [&mut a, &mut b] {
        let ServerMsg::EntityCreated(info) =
            wait_for(s, |m| matches!(m, ServerMsg::EntityCreated(_))).await
        else {
            unreachable!()
        };
        assert_eq!((info.id, info.kind), (1, EntityKind::Vehicle));
        assert_eq!(info.state.pos, [10.0, 0.0, 10.0]);
        assert_eq!(info.state.rot[2], 90.0);
        assert_eq!(info.owner, Some(alice));
    }

    // Alice drives it; Bob gets its state, and Bob's own reports are ignored.
    for seq in 1..=10 {
        let s = EntityState {
            seq,
            pos: [10.0 + seq as f32, 0.0, 10.0],
            ..Default::default()
        };
        a.state_sender().send_entity(1, s);
        b.state_sender().send_entity(
            1,
            EntityState {
                seq: 100 + seq,
                pos: [999.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let seen = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(ServerDatagram::Entities { entities, .. }) = b.next_datagram().await
                && let Some((_, s)) = entities.iter().find(|(id, _)| *id == 1)
                && s.seq == 10
            {
                return s.pos;
            }
        }
    })
    .await
    .expect("Bob never got the car's state");
    assert_eq!(seen, [20.0, 0.0, 10.0]);
    a.send(&ClientMsg::Command {
        line: "where".into(),
    })
    .await
    .unwrap();
    assert_eq!(
        text(wait_for(&mut a, chat).await),
        format!("20 0 10 owner {}", a.player_id)
    );

    // Bob hides in another bucket: the car leaves his scope.
    b.send(&ClientMsg::Command {
        line: "hide".into(),
    })
    .await
    .unwrap();
    assert_eq!(text(wait_for(&mut b, chat).await), "bucket 5");
    wait_for(&mut b, |m| matches!(m, ServerMsg::EntityRemoved { id: 1 })).await;

    // Deleted: it leaves Alice's scope too.
    a.send(&ClientMsg::Command { line: "del".into() })
        .await
        .unwrap();
    assert_eq!(text(wait_for(&mut a, chat).await), "deleted true 0");
    wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Chat { text, .. } if text == "removed 1"),
    )
    .await;
    // Its state bag is emptied for everyone (the id will be reused).
    wait_for(&mut a, |m| {
        matches!(m, ServerMsg::StateBag { bag, key, value }
            if bag == "entity:1" && key == "fuel"
                && decode_list(value).unwrap() == [Value::Nil])
    })
    .await;
    wait_for(&mut a, |m| matches!(m, ServerMsg::EntityRemoved { id: 1 })).await;
}

/// `playerEnteredScope` and `playerLeftScope` as players come near and
/// part, and a routing bucket parts them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn players_enter_and_leave_each_others_scope() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/scope/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/scope/s.lua",
        r#"
        AddEventHandler("playerEnteredScope", function(d)
            SendChatMessage(tonumber(d["for"]), "entered " .. d.player)
        end)
        AddEventHandler("playerLeftScope", function(d)
            SendChatMessage(tonumber(d["for"]), "left " .. d.player)
        end)
        RegisterCommand("hide", function(src) SetPlayerRoutingBucket(src, 3) end)
        "#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["scope".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let mut b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    let (ia, ib) = (a.player_id, b.player_id);
    for _ in 0..3 {
        a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
        b.send_state([50.0, 0.0, 10.0], [0.0; 3], 0.0);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let said = |want: String| move |m: &ServerMsg| matches!(m, ServerMsg::Chat { text, .. } if *text == want);
    wait_for(&mut a, said(format!("entered {ib}"))).await;
    wait_for(&mut b, said(format!("entered {ia}"))).await;

    // Another bucket: out of each other's scope, though 50 m apart.
    b.send(&ClientMsg::Command {
        line: "hide".into(),
    })
    .await
    .unwrap();
    wait_for(&mut a, said(format!("left {ib}"))).await;
    wait_for(&mut b, said(format!("left {ia}"))).await;
    // And Alice's datagrams no longer carry Bob (once those already on
    // their way are read).
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            let _ = a.next_datagram().await;
        }
    })
    .await;
    let clear = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
            b.send_state([50.0, 0.0, 10.0], [0.0; 3], 0.0);
            if let Ok(Ok(ServerDatagram::States { players, .. })) =
                tokio::time::timeout(Duration::from_millis(200), a.next_datagram()).await
            {
                assert!(players.iter().all(|(id, _)| *id != ib), "Bob still sent");
            } else {
                return;
            }
        }
    })
    .await;
    assert!(clear.is_ok(), "Alice kept getting player states");
}

/// The example `spawn` resource: points from the ConVar, round robin, on
/// the client's request.
#[tokio::test]
async fn example_spawn_resource_sends_players_to_spawn_points() {
    let dir = tempfile::tempdir().unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/resources/spawn");
    for f in ["resource.toml", "server.lua", "client.lua"] {
        write(
            dir.path(),
            &format!("resources/spawn/{f}"),
            &std::fs::read_to_string(example.join(f)).unwrap(),
        );
    }
    let map = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/resources/map-start");
    write(
        dir.path(),
        "resources/map-start/resource.toml",
        &std::fs::read_to_string(map.join("resource.toml")).unwrap(),
    );
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["map-start".into(), "spawn".into()],
        tick_rate: 30,
        ..Default::default()
    };
    cfg.convars.insert(
        "spawn_points".into(),
        "-1820.5,-2004.5,4.9; 100,200.25,30 ; bad".into(),
    );
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let mut spawned_at = Vec::new();
    for _ in 0..6 {
        a.send(&ClientMsg::Event {
            name: "spawn:request".into(),
            args: encode_list(&[]),
        })
        .await
        .unwrap();
        let ServerMsg::Event { args, .. } = wait_for(
            &mut a,
            |m| matches!(m, ServerMsg::Event { name, .. } if name == "spawn:at"),
        )
        .await
        else {
            unreachable!()
        };
        let v = decode_list(&args).unwrap();
        let num = |x: &Value| match x {
            Value::Float(f) => *f,
            Value::Int(i) => *i as f64,
            other => panic!("not a number: {other:?}"),
        };
        spawned_at.push([num(&v[0]), num(&v[1]), num(&v[2])]);
    }
    assert_eq!(
        spawned_at,
        [
            // The ConVar's points, then the map resource's, round robin.
            [-1820.5, -2004.5, 4.9],
            [100.0, 200.25, 30.0],
            [-1820.5, -2004.5, 4.9],
            [-1825.5, -2004.5, 4.9],
            [-1830.5, -2004.5, 4.9],
            [-1820.5, -2004.5, 4.9],
        ]
    );
}

/// The example `scoreboard` resource and the `chat` one's server side:
/// the list of everyone, and a player's line with their name.
#[tokio::test]
async fn example_scoreboard_and_chat_resources() {
    let dir = tempfile::tempdir().unwrap();
    for (res, files) in [
        (
            "scoreboard",
            [
                "resource.toml",
                "server.lua",
                "client.lua",
                "html/index.html",
            ],
        ),
        (
            "chat",
            [
                "resource.toml",
                "server.lua",
                "client.lua",
                "html/index.html",
            ],
        ),
    ] {
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/resources")
            .join(res);
        for f in files {
            write(
                dir.path(),
                &format!("resources/{res}/{f}"),
                &std::fs::read_to_string(example.join(f)).unwrap(),
            );
        }
    }
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["scoreboard".into(), "chat".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    let event = |want: &'static str| move |m: &ServerMsg| matches!(m, ServerMsg::Event { name, .. } if name == want);

    a.send(&ClientMsg::Event {
        name: "scoreboard:ask".into(),
        args: encode_list(&[]),
    })
    .await
    .unwrap();
    let ServerMsg::Event { args, .. } = wait_for(&mut a, event("scoreboard:list")).await else {
        unreachable!()
    };
    let list = decode_list(&args).unwrap();
    let text = format!("{list:?}");
    assert!(text.contains("\"ping\""), "{text}");
    for (id, name) in [(a.player_id, "Alice"), (b.player_id, "Bob")] {
        assert!(
            text.contains(&format!("Int({id})")) && text.contains(name),
            "{text}"
        );
    }

    a.send(&ClientMsg::Event {
        name: "chat:say".into(),
        args: encode_list(&[Value::Str("  hi\tall  ".into())]),
    })
    .await
    .unwrap();
    let ServerMsg::Event { args, .. } = wait_for(&mut a, event("chatMessage")).await else {
        unreachable!()
    };
    let args = decode_list(&args).unwrap();
    assert_eq!(args[0], Value::Str("Alice".into()));
    assert_eq!(args[2], Value::Str("hi all".into()));
}

/// `exports`: one resource calls another's functions; what the callee
/// queues (a chat line) goes out; a stopped resource's exports are gone.
#[tokio::test]
async fn resources_call_each_others_exports() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/bank/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/bank/s.lua",
        r#"
        local balances = {}
        exports("deposit", function(player, amount)
            balances[player] = (balances[player] or 0) + amount
            SendChatMessage(player, "bank: +" .. amount)
            return balances[player]
        end)
        "#,
    );
    write(
        dir.path(),
        "resources/shop/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/shop/s.lua",
        r#"
        RegisterCommand("sell", function(src)
            local ok, total = pcall(function() return exports.bank:deposit(src, 25) end)
            SendChatMessage(src, ("shop: " .. tostring(ok) .. " " .. tostring(total)):gsub("%c", " "):sub(1, 200))
        end)
        "#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["bank".into(), "shop".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    for total in ["shop: true 25", "shop: true 50"] {
        a.send(&ClientMsg::Command {
            line: "sell".into(),
        })
        .await
        .unwrap();
        // Both lines, the callee's (queued during the call) and the caller's.
        let mut lines = Vec::new();
        while lines.len() < 2 {
            if let ServerMsg::Chat { text, .. } =
                wait_for(&mut a, |m| matches!(m, ServerMsg::Chat { .. })).await
            {
                lines.push(text);
            }
        }
        lines.sort();
        assert_eq!(lines, ["bank: +25", total]);
    }
    h.inbound
        .send(Inbound::Console("stop bank".into()))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.send(&ClientMsg::Command {
        line: "sell".into(),
    })
    .await
    .unwrap();
    let ServerMsg::Chat { text, .. } = wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Chat { text, .. } if text.starts_with("shop: false")),
    )
    .await
    else {
        unreachable!()
    };
    assert!(
        text.contains("no export deposit in resource bank"),
        "{text}"
    );
}

/// `ExecuteCommand`, `StartResource`, `LoadResourceFile` and identifiers.
#[tokio::test]
async fn scripts_run_console_lines_and_read_their_files() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/admin/resource.toml",
        "[server]
scripts=[\"s.lua\"]
",
    );
    write(dir.path(), "resources/admin/motd.txt", "welcome");
    write(
        dir.path(),
        "resources/admin/s.lua",
        r#"
        RegisterCommand("op", function(src)
            SendChatMessage(src, LoadResourceFile(GetCurrentResourceName(), "motd.txt") .. " "
                .. tostring(LoadResourceFile("admin", "../admin/s.lua")))
            StartResource("extra")
            ExecuteCommand("set motd hello")
            ExecuteCommand("again")
        end)
        local n = 0
        RegisterCommand("again", function() n = n + 1 ExecuteCommand("again") end)
        RegisterCommand("check", function(src)
            SendChatMessage(src, GetResourceState("extra") .. " " .. GetConvar("motd", "-") .. " "
                .. tostring(n) .. " " .. tostring(GetPlayerIdentifierByType(src, "key") == GetPlayerIdentifier(src, 0)))
        end)
        "#,
    );
    write(
        dir.path(),
        "resources/extra/resource.toml",
        "[server]
scripts=[\"s.lua\"]
",
    );
    write(dir.path(), "resources/extra/s.lua", "");
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["admin".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    for (line, want) in [("op", "welcome nil"), ("check", "started hello 8 true")] {
        a.send(&ClientMsg::Command { line: line.into() })
            .await
            .unwrap();
        let ServerMsg::Chat { text, .. } =
            wait_for(&mut a, |m| matches!(m, ServerMsg::Chat { .. })).await
        else {
            unreachable!()
        };
        assert_eq!(text, want);
    }
}

/// FiveM's `playerConnecting`: refuse with `setKickReason` + `CancelEvent`,
/// hold with deferrals (the waiting player hears `update`s), let in or
/// refuse with `done`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn player_connecting_refuses_and_defers() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/gate/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/gate/s.lua",
        r#"
        AddEventHandler("playerConnecting", function(name, setKickReason, deferrals)
            local src = source
            if name == "Mallory" then
                setKickReason("not on the list")
                CancelEvent()
            elseif name == "Slow" then
                deferrals.defer()
                deferrals.update("checking " .. GetPlayerName(src) .. " (" .. #GetPlayers() .. " in)")
                SetTimeout(300, function() deferrals:done() end)
            end
        end)
        -- A second resource's hold: the join waits for both.
        AddEventHandler("playerConnecting", function(name, _, deferrals)
            if name == "Slow" then
                deferrals.defer()
                SetTimeout(600, function()
                    deferrals.update("second check done")
                    deferrals.done()
                end)
            end
        end)
        AddEventHandler("playerConnecting", function(name, setKickReason, deferrals)
            if name == "Denied" then
                deferrals.defer()
                SetTimeout(100, function() deferrals.done("whitelist only") end)
            end
        end)
        "#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["gate".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let refused = |r: Result<Session, am_client_core::Error>| match r {
        Err(am_client_core::Error::Rejected(reason)) => reason,
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("let in"),
    };
    assert_eq!(
        refused(join(&opts(&h, "Mallory"), &Identity::generate()).await),
        "not on the list"
    );
    assert_eq!(
        refused(join(&opts(&h, "Denied"), &Identity::generate()).await),
        "whitelist only"
    );
    let mut heard = Vec::new();
    let slow = am_client_core::join_with(&opts(&h, "Slow"), &Identity::generate(), |t| {
        heard.push(t.to_owned())
    })
    .await
    .unwrap();
    assert_eq!(heard, ["checking Slow (0 in)", "second check done"]);
    assert_eq!(slow.players.len(), 1);
    // Nobody else held: straight in.
    let a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    assert_eq!(a.players.len(), 2);
}

/// Reads chat lines until every one of `want` came, in any order.
async fn chats(s: &mut Session, want: &[String]) {
    let mut left: Vec<&String> = want.iter().collect();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !left.is_empty() {
            if let ServerMsg::Chat { text, .. } = s.next().await.unwrap().expect("session ended") {
                left.retain(|w| **w != text);
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never got {left:?}"));
}

/// Ownership moving when the owner leaves, orphan modes, the owner change
/// event and an entity's own culling radius.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entity_owners_migrate_orphan_modes_and_culling_radius() {
    use am_protocol::EntityState;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/cars/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/cars/s.lua",
        r#"
        RegisterCommand("spawn", function(src)
            KEEP = CreateVehicle("sultan", 0.0, 0.0, 10.0)
            GONE = CreateVehicle("sultan", 5.0, 0.0, 10.0)
            SetEntityOrphanMode(GONE, 1)
            SendChatMessage(src, "modes " .. GetEntityOrphanMode(KEEP) .. " " .. GetEntityOrphanMode(GONE)
                .. " " .. tostring(pcall(SetEntityOrphanMode, KEEP, 7)) .. " " .. tostring(SetEntityOrphanMode(999, 0)))
        end)
        RegisterCommand("far", function(src)
            FAR = CreateObject("prop_bench", 2000.0, 0.0, 10.0)
            SendChatMessage(src, "far " .. tostring(SetEntityDistanceCullingRadius(FAR, 5000.0))
                .. " " .. tostring(pcall(SetEntityDistanceCullingRadius, FAR, -1)))
        end)
        RegisterCommand("cull", function(src)
            SetEntityDistanceCullingRadius(FAR, 0)
        end)
        RegisterCommand("where", function(src)
            local x, y, z = table.unpack(GetEntityCoords(KEEP))
            SendChatMessage(src, string.format("%.0f %.0f %.0f owner %s cars %d", x, y, z,
                tostring(NetworkGetEntityOwner(KEEP)), #GetAllVehicles()))
        end)
        AddEventHandler("entityOwnerChanged", function(id, owner, old)
            SendChatMessage(-1, "owner " .. id .. " " .. tostring(owner) .. " " .. tostring(old))
        end)
        AddEventHandler("entityRemoved", function(id) SendChatMessage(-1, "removed " .. id) end)
        "#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["cars".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let mut b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    let (alice, bob) = (a.player_id, b.player_id);
    for _ in 0..3 {
        a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
        b.send_state([100.0, 0.0, 10.0], [0.0; 3], 0.0);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let cmd = |line: &str| ClientMsg::Command { line: line.into() };

    // Alice, the nearest, owns both cars; every change is an event.
    a.send(&cmd("spawn")).await.unwrap();
    chats(&mut a, &["modes 2 1 false false".into()]).await;
    chats(
        &mut b,
        &[
            format!("owner 1 {alice} nil"),
            format!("owner 2 {alice} nil"),
        ],
    )
    .await;
    // Alice drives the first car far into its sequence.
    for seq in 48..=50 {
        let s = EntityState {
            seq,
            pos: [1.0, 0.0, 10.0],
            ..Default::default()
        };
        a.state_sender().send_entity(1, s);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    // An object 2 km away, seen from 5 km: Bob, the nearer, gets and owns it.
    a.send(&cmd("far")).await.unwrap();
    chats(&mut a, &["far true false".into()]).await;
    chats(&mut b, &[format!("owner 3 {bob} nil")]).await;
    // Back to the default radius: out of everyone's range and ownerless.
    a.send(&cmd("cull")).await.unwrap();
    chats(&mut b, &[format!("owner 3 nil {bob}")]).await;

    // Alice leaves: her mode-1 car goes with her, Bob takes the other.
    a.close("bye").await;
    chats(
        &mut b,
        &["removed 2".into(), format!("owner 1 {bob} {alice}")],
    )
    .await;
    // Bob's first states count, though Alice's sequence was higher.
    for seq in 1..=3 {
        let s = EntityState {
            seq,
            pos: [7.0, 0.0, 10.0],
            ..Default::default()
        };
        b.state_sender().send_entity(1, s);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    b.send(&cmd("where")).await.unwrap();
    chats(&mut b, &[format!("7 0 10 owner {bob} cars 1")]).await;
}

/// What FiveM resources port with: `onResourceStarting` (cancelled),
/// `onServerResourceStart`, `SaveResourceFile`, `GetResourcePath`,
/// `add_ace` / `add_principal` and the ACE checks.
#[tokio::test]
async fn ported_resources_guard_starts_save_files_and_check_aces() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["blocked", "extra"] {
        write(
            dir.path(),
            &format!("resources/{name}/resource.toml"),
            "[server]\nscripts=[\"s.lua\"]\n",
        );
        write(dir.path(), &format!("resources/{name}/s.lua"), "");
    }
    write(
        dir.path(),
        "resources/guard/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/guard/s.lua",
        r#"
        local started = {}
        AddEventHandler("onResourceStarting", function(name)
            if name == "blocked" then CancelEvent() end
        end)
        AddEventHandler("onServerResourceStart", function(name) started[#started + 1] = name end)
        RegisterCommand("setup", function(src)
            local saved = SaveResourceFile("guard", "saves/note.txt", "kept!", 4)
            local escaped = SaveResourceFile("guard", "../note.txt", "no")
            ExecuteCommand("add_ace resource.guard bank.pay allow")
            ExecuteCommand("add_ace group.vip lounge allow")
            ExecuteCommand("add_principal identifier." .. GetPlayerIdentifier(src) .. " group.vip")
            StartResource("blocked")
            StartResource("extra")
            SendChatMessage(src, tostring(saved) .. " " .. tostring(escaped) .. " "
                .. tostring(IsAceAllowed("bank.pay")) .. " " .. tostring(IsPlayerAceAllowed(src, "lounge")))
        end)
        RegisterCommand("check", function(src)
            local path = GetResourcePath("guard"):gsub("\\", "/")
            SendChatMessage(src, LoadResourceFile("guard", "saves/note.txt") .. " "
                .. tostring(path:find("/resources/guard$") ~= nil) .. " "
                .. GetResourceState("blocked") .. " " .. table.concat(started, ",") .. " "
                .. tostring(IsAceAllowed("bank.pay")) .. " " .. tostring(IsPlayerAceAllowed(src, "lounge"))
                .. " " .. GetGameName())
        end)
        "#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["guard".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    for (line, want) in [
        ("setup", "true false false false"),
        ("check", "kept true stopped guard,extra true true gta6"),
    ] {
        a.send(&ClientMsg::Command { line: line.into() })
            .await
            .unwrap();
        let ServerMsg::Chat { text, .. } =
            wait_for(&mut a, |m| matches!(m, ServerMsg::Chat { .. })).await
        else {
            unreachable!()
        };
        assert_eq!(text, want);
    }
    assert!(!dir.path().join("resources/note.txt").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("resources/guard/saves/note.txt")).unwrap(),
        "kept"
    );
}

/// The example `freeroam` resource names the game type and the running
/// map in the server's info, and takes them back when it stops.
#[tokio::test]
async fn example_freeroam_names_game_type_and_map() {
    let dir = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/resources");
    for f in [
        "freeroam/resource.toml",
        "freeroam/server.lua",
        "map-start/resource.toml",
    ] {
        write(
            dir.path(),
            &format!("resources/{f}"),
            &std::fs::read_to_string(examples.join(f)).unwrap(),
        );
    }
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["freeroam".into(), "map-start".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (info, _, _) = query(h.addr, None).await.unwrap();
    assert_eq!(info.game_type, "Freeroam");
    // Started after freeroam: picked up through onResourceStart.
    assert_eq!(info.map_name, "Sandbox start");

    h.inbound
        .send(Inbound::Console("stop map-start".into()))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (info, _, _) = query(h.addr, None).await.unwrap();
    assert_eq!(
        (info.game_type.as_str(), info.map_name.as_str()),
        ("Freeroam", "")
    );

    h.inbound
        .send(Inbound::Console("stop freeroam".into()))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (info, _, _) = query(h.addr, None).await.unwrap();
    assert_eq!(info.game_type, "");
}

/// Voice frames that reach `s` from `from` within `ms` (other datagrams are
/// skipped).
async fn voice_from(s: &Session, from: u32, ms: u64) -> Vec<am_protocol::VoiceFrame> {
    let mut got = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(ms), async {
        loop {
            if let Ok(ServerDatagram::Voice { from: f, frame, .. }) = s.next_datagram().await
                && f == from
            {
                got.push(frame);
            }
        }
    })
    .await;
    got
}

/// Proximity voice: Alice talks; Bob, 10 m away, hears her through the
/// server and the codec; Carol, 100 m away, does not. Then the server's
/// cap on the range, the switch that turns voice off, and a routing bucket
/// each keep Bob from hearing her.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_is_relayed_by_distance_and_bucket() {
    use am_protocol::VoiceTarget;
    use am_voice::{Capture, Mixer, Transmit};
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/rooms/resource.toml",
        "[server]\nscripts=[\"s.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/rooms/s.lua",
        r#"RegisterCommand("hide", function(src)
            SetPlayerRoutingBucket(src, 3)
            SendChatMessage(src, "hidden")
        end)"#,
    );
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["rooms".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let mut b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    let mut c = join(&opts(&h, "Carol"), &Identity::generate())
        .await
        .unwrap();
    for _ in 0..3 {
        a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
        b.send_state([10.0, 0.0, 10.0], [0.0; 3], 0.0);
        c.send_state([100.0, 0.0, 10.0], [0.0; 3], 0.0);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    // 300 ms of a tone from Alice's "microphone", heard up to 20 m.
    let mut mic = Capture::new(48_000, 1);
    let alice = a.state_sender();
    let talk = |mic: &mut Capture, range: f32| {
        let tone: Vec<f32> = (0..14_400)
            .map(|i| 0.3 * (i as f32 * 2.0 * std::f32::consts::PI * 300.0 / 48_000.0).sin())
            .collect();
        let frames = mic.push(&tone, Transmit::On);
        for f in &frames {
            alice.send_voice(VoiceTarget::Proximity { range }, f.clone());
        }
        frames.len()
    };
    let sent = talk(&mut mic, 20.0);
    assert!(sent >= 14, "{sent}");
    let (heard, far) = tokio::join!(
        voice_from(&b, a.player_id, 800),
        voice_from(&c, a.player_id, 800)
    );
    assert!(
        heard.len() >= sent - 1,
        "Bob heard {} of {sent}",
        heard.len()
    );
    assert!(far.is_empty(), "Carol is out of range");
    // What Bob plays is Alice's tone.
    let mut speaker = Mixer::new();
    for f in heard {
        speaker.received(a.player_id, f, 0);
    }
    let mut out = Vec::new();
    while let Some(f) = speaker.mix(0, |_| 1.0) {
        out.extend_from_slice(&f);
    }
    assert!(am_voice::rms(&out) > 0.05, "{}", am_voice::rms(&out));

    // The server caps the range: 20 m asked, 5 m allowed.
    let console = |line: &str| h.inbound.send(Inbound::Console(line.into())).unwrap();
    console("set voice_maxRange 5");
    tokio::time::sleep(Duration::from_millis(100)).await;
    talk(&mut mic, 20.0);
    assert!(voice_from(&b, a.player_id, 500).await.is_empty(), "capped");
    console("set voice_maxRange 100");

    // Voice off for the server.
    console("set voice_enabled false");
    tokio::time::sleep(Duration::from_millis(100)).await;
    talk(&mut mic, 20.0);
    assert!(voice_from(&b, a.player_id, 500).await.is_empty(), "off");
    console("set voice_enabled true");
    tokio::time::sleep(Duration::from_millis(100)).await;
    talk(&mut mic, 20.0);
    assert!(
        !voice_from(&b, a.player_id, 800).await.is_empty(),
        "on again"
    );

    // Another routing bucket, though still 10 m away.
    b.send(&ClientMsg::Command {
        line: "hide".into(),
    })
    .await
    .unwrap();
    wait_for(
        &mut b,
        |m| matches!(m, ServerMsg::Chat { text, .. } if text == "hidden"),
    )
    .await;
    talk(&mut mic, 20.0);
    assert!(
        voice_from(&b, a.player_id, 500).await.is_empty(),
        "other bucket"
    );
}

/// A player's own car: registered by its client, owned by it, seen by
/// another player with the states it sends, and gone when it deletes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn players_register_drive_and_delete_their_cars() {
    use am_protocol::{EntityKind, EntityState};
    let (_dir, h) = server(None);
    let mut a = join(&opts(&h, "Alice"), &Identity::generate())
        .await
        .unwrap();
    let mut b = join(&opts(&h, "Bob"), &Identity::generate()).await.unwrap();
    let alice = a.player_id;
    for _ in 0..3 {
        a.send_state([0.0, 0.0, 10.0], [0.0; 3], 0.0);
        b.send_state([30.0, 0.0, 10.0], [0.0; 3], 0.0);
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let state = |seq, x| EntityState {
        seq,
        pos: [x, 0.0, 10.0],
        vel: [5.0, 0.0, 0.0],
        rot: [0.0, 0.0, 90.0],
    };
    let create = |token, kind| ClientMsg::CreateEntity {
        token,
        kind,
        model: am_protocol::model_key("sultan"),
        state: state(0, 1.0),
    };
    // Only vehicles.
    a.send(&create(7, EntityKind::Ped)).await.unwrap();
    let ServerMsg::EntityMade { token: 7, id: None } =
        wait_for(&mut a, |m| matches!(m, ServerMsg::EntityMade { .. })).await
    else {
        panic!("a ped was taken")
    };
    a.send(&create(8, EntityKind::Vehicle)).await.unwrap();
    let ServerMsg::EntityMade {
        token: 8,
        id: Some(id),
    } = wait_for(&mut a, |m| matches!(m, ServerMsg::EntityMade { .. })).await
    else {
        panic!("the car was refused")
    };
    // Bob sees it, owned by Alice, and gets her states.
    let ServerMsg::EntityCreated(info) =
        wait_for(&mut b, |m| matches!(m, ServerMsg::EntityCreated(_))).await
    else {
        unreachable!()
    };
    assert_eq!((info.id, info.owner), (id, Some(alice)));
    assert_eq!(info.model, am_protocol::model_key("sultan"));
    let conn = b.conn.clone();
    let seen = tokio::spawn(async move {
        loop {
            let d = conn.read_datagram().await.unwrap();
            if let Ok(ServerDatagram::Entities { entities, .. }) = am_protocol::decode(&d)
                && let Some((_, s)) = entities.iter().find(|(e, s)| *e == id && s.seq > 0)
            {
                return *s;
            }
        }
    });
    for seq in 1..=10 {
        a.state_sender()
            .send_entity(id, state(seq, 1.0 + seq as f32));
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let s = tokio::time::timeout(Duration::from_secs(5), seen)
        .await
        .expect("no car state relayed")
        .unwrap();
    assert_eq!(s.vel, [5.0, 0.0, 0.0]);
    assert_eq!(s.rot, [0.0, 0.0, 90.0]);
    // Bob's delete is ignored (not his); Alice's goes through.
    b.send(&ClientMsg::DeleteEntity { id }).await.unwrap();
    a.send(&ClientMsg::DeleteEntity { id }).await.unwrap();
    wait_for(
        &mut b,
        |m| matches!(m, ServerMsg::EntityRemoved { id: gone } if *gone == id),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn javascript_resources_answer_net_events_and_use_timers_and_exports() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "resources/bank/resource.toml",
        "[server]\nscripts=[\"bank.lua\"]\n",
    );
    write(
        dir.path(),
        "resources/bank/bank.lua",
        r#"exports("balance", function(who) return 100 + who end)"#,
    );
    write(
        dir.path(),
        "resources/js/resource.toml",
        "dependencies=[\"bank\"]\n[server]\nscripts=[\"server.js\"]\n",
    );
    write(
        dir.path(),
        "resources/js/server.js",
        r#"
        onNet("js:ping", (text, n) => {
            const player = source;
            const money = exports.bank.balance(player);
            setTimeout(() => {
                emitNet("js:pong", player, `${text}!`, n + 1, GetPlayerName(player), money);
            }, 50);
        });
        "#,
    );
    let cfg = ServerConfig {
        name: "JS server".into(),
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["js".into()],
        tick_rate: 30,
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut a = join(&opts(&h, "Jo"), &Identity::generate()).await.unwrap();
    a.send(&ClientMsg::Event {
        name: "js:ping".into(),
        args: encode_list(&[Value::Str("hi".into()), Value::Int(41)]),
    })
    .await
    .unwrap();
    let ServerMsg::Event { args, .. } = wait_for(
        &mut a,
        |m| matches!(m, ServerMsg::Event { name, .. } if name == "js:pong"),
    )
    .await
    else {
        unreachable!()
    };
    assert_eq!(
        decode_list(&args).unwrap(),
        [
            Value::Str("hi!".into()),
            Value::Int(42),
            Value::Str("Jo".into()),
            Value::Int(100 + i64::from(a.player_id)),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_resource_templates_start() {
    use am_server::template::{Lang, create};
    let dir = tempfile::tempdir().unwrap();
    create(&dir.path().join("resources"), "lua-ui", Lang::Lua, true).unwrap();
    create(&dir.path().join("resources"), "js-ui", Lang::Js, true).unwrap();
    create(&dir.path().join("resources"), "js-plain", Lang::Js, false).unwrap();
    let cfg = ServerConfig {
        name: "Templates".into(),
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["lua-ui".into(), "js-ui".into(), "js-plain".into()],
        ..Default::default()
    };
    let h = am_server::start(cfg, dir.path()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let a = join(&opts(&h, "Tester"), &Identity::generate())
        .await
        .unwrap();
    let mut names: Vec<&str> = a.resources.iter().map(|r| r.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["js-plain", "js-ui", "lua-ui"]);
}
