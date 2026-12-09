//! RCON end to end: a real server on loopback, the real client.

use std::time::Duration;

use am_net::rcon::{Status, send};
use am_server::ServerConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PASSWORD: &str = "test-password-0123456789";
const T: Duration = Duration::from_secs(10);

fn server(password: Option<&str>) -> (tempfile::TempDir, am_server::ServerHandle) {
    // Replies need the capture layer, as in the real binary.
    {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let _ = tracing_subscriber::registry()
            .with(am_server::capture::layer())
            .try_init();
    }
    let dir = tempfile::tempdir().unwrap();
    let res = dir.path().join("resources/greet");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("resource.toml"), "[server]\nscripts=[\"s.lua\"]\n").unwrap();
    std::fs::write(
        res.join("s.lua"),
        r#"RegisterCommand("greet", function(src, args) print("hi " .. (args[1] or "")) end, true)"#,
    )
    .unwrap();
    let mut cfg = ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ensure: vec!["greet".into()],
        lan: false,
        ..Default::default()
    };
    cfg.rcon.password = password.map(str::to_owned);
    cfg.rcon.bind = "127.0.0.1:0".parse().unwrap();
    let h = am_server::start(cfg, dir.path()).unwrap();
    (dir, h)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_run_and_reply_and_wrong_passwords_lock_out() {
    let (dir, h) = server(Some(PASSWORD));
    let addr = h.rcon_addr.expect("rcon is on");

    let (st, lines) = send(addr, PASSWORD, "status", T).await.unwrap();
    assert_eq!(st, Status::Ok);
    assert!(
        lines.iter().any(|l| l.contains("AmericanM server")),
        "{lines:?}"
    );

    // Script output of a restricted command (the console may run it).
    let (st, lines) = send(addr, PASSWORD, "greet there", T).await.unwrap();
    assert_eq!(st, Status::Ok);
    assert!(lines.iter().any(|l| l.contains("hi there")), "{lines:?}");

    let (st, lines) = send(addr, PASSWORD, "nosuchcommand", T).await.unwrap();
    assert_eq!(st, Status::Ok);
    assert!(
        lines.iter().any(|l| l.contains("unknown command")),
        "{lines:?}"
    );

    // A malformed request: zero-length command.
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut hello = [0u8; 40];
    s.read_exact(&mut hello).await.unwrap();
    s.write_all(&[0u8; 34]).await.unwrap();
    assert_eq!(s.read_u8().await.unwrap(), Status::BadRequest as u8);
    drop(s);

    // Wrong passwords: denied, then the address is locked out even with
    // the right one.
    for _ in 0..am_server::rcon::MAX_FAILURES {
        let (st, _) = send(addr, "not-the-password-at-all", "status", T)
            .await
            .unwrap();
        assert_eq!(st, Status::Denied);
    }
    let (st, lines) = send(addr, PASSWORD, "status", T).await.unwrap();
    assert_eq!(st, Status::Locked);
    assert!(!lines.iter().any(|l| l.contains("AmericanM server")));

    let audit = std::fs::read_to_string(dir.path().join(am_server::rcon::AUDIT_FILE)).unwrap();
    assert!(audit.contains(" ok \"status\""), "{audit}");
    assert!(audit.contains(" ok \"greet there\""), "{audit}");
    assert!(audit.contains(" denied \"status\""), "{audit}");
    assert!(audit.contains(" locked \"\""), "{audit}");
    assert!(audit.contains(" bad-request \"\""), "{audit}");
    assert!(!audit.contains(PASSWORD));
    assert!(!audit.contains("not-the-password"));
    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_without_a_password() {
    let (_dir, h) = server(None);
    assert!(h.rcon_addr.is_none());
    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_refuses_oversized_commands() {
    let addr = "127.0.0.1:9".parse().unwrap();
    let long = "x".repeat(am_net::rcon::MAX_COMMAND + 1);
    assert!(send(addr, PASSWORD, &long, T).await.is_err());
    assert!(send(addr, PASSWORD, "", T).await.is_err());
}
