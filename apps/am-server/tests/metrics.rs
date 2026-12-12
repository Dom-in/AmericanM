//! The metrics listener end to end: a real server on loopback, a real
//! player, and plain HTTP.

use std::io::{Read, Write};
use std::time::Duration;

use am_client_core::{JoinOptions, join};
use am_net::identity::Identity;
use am_server::ServerConfig;

fn get(addr: std::net::SocketAddr, path: &str) -> String {
    let mut c = std::net::TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(c, "GET {path} HTTP/1.1\r\nHost: test\r\n\r\n").unwrap();
    let mut out = String::new();
    c.read_to_string(&mut out).unwrap();
    out
}

fn json(addr: std::net::SocketAddr) -> serde_json::Value {
    let reply = get(addr, "/metrics.json");
    let body = reply.split_once("\r\n\r\n").unwrap().1;
    serde_json::from_str(body).unwrap()
}

/// Waits (up to 5 s) until the published numbers satisfy `ok`.
fn until(addr: std::net::SocketAddr, ok: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let v = json(addr);
        if ok(&v) || std::time::Instant::now() > end {
            return v;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_numbers_grow_and_count_players() {
    let dir = tempfile::tempdir().unwrap();
    let res = dir.path().join("resources/busy");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("resource.toml"), "[server]\nscripts=[\"s.lua\"]\n").unwrap();
    std::fs::write(
        res.join("s.lua"),
        "CreateThread(function() while true do local x = 0 for i = 1, 2000 do x = x + i end Wait(0) end end)",
    )
    .unwrap();
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["busy".into()],
        lan: false,
        ..Default::default()
    };
    cfg.metrics.enabled = true;
    cfg.metrics.bind = "127.0.0.1:0".parse().unwrap();
    let h = am_server::start(cfg, dir.path()).unwrap();
    let addr = h.metrics_addr.expect("metrics are on");

    let first = until(addr, |v| v["ticks_total"].as_u64() > Some(0));
    assert!(first["ticks_total"].as_u64() > Some(0), "{first}");
    assert_eq!(first["players"], 0);
    assert_eq!(first["resources"][0]["name"], "busy");

    let _player = join(
        &JoinOptions {
            addr: h.addr,
            name: "Alice".into(),
            password: None,
            game_build: None,
            pinned: Some(h.fingerprint),
        },
        &Identity::generate(),
    )
    .await
    .unwrap();
    let later = tokio::task::spawn_blocking(move || until(addr, |v| v["players"] == 1))
        .await
        .unwrap();
    assert_eq!(later["players"], 1, "{later}");
    for counter in [
        "ticks_total",
        "tick_seconds_total",
        "inbound_messages_total",
        "network_sent_bytes_total",
        "uptime_seconds",
    ] {
        assert!(
            later[counter].as_f64() >= first[counter].as_f64(),
            "{counter} went back"
        );
    }
    assert!(later["inbound_messages_total"].as_u64() > first["inbound_messages_total"].as_u64());
    assert!(later["resources"][0]["script_seconds_total"].as_f64() > Some(0.0));
    assert!(later["memory_bytes"].as_u64() > Some(1 << 20));

    let text = get(addr, "/metrics");
    assert!(text.contains("\r\n\r\n# HELP "), "{text}");
    assert!(text.contains("\namericanm_players 1\n"), "{text}");
    assert!(text.contains("americanm_resource_memory_bytes{resource=\"busy\"}"));
    assert!(get(addr, "/").contains("<title>AmericanM server</title>"));
    // No player names or keys in any of it.
    assert!(!text.contains("Alice") && !get(addr, "/metrics.json").contains("Alice"));
    h.shutdown();
}

#[test]
fn off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let h = am_server::start(
        ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            lan: false,
            ..Default::default()
        },
        dir.path(),
    )
    .unwrap();
    assert!(h.metrics_addr.is_none());
    h.shutdown();
}
