//! C# `MySQL` (dotnet/tests/DbFixture) over a Lua resource. Needs .NET 8
//! and the builds:
//!
//! ```text
//! dotnet build dotnet/AmericanM.Runtime -c Release -o target/dotnet
//! dotnet build dotnet/tests/DbFixture -c Release -o target/dotnet-dbfixture
//! ```
//!
//! Without them the test is skipped, unless `AMERICANM_CS_TESTS` is set.
//! With `AMERICANM_MYSQL_URL` the queries run against that database (CI
//! starts one); without, the first query must fail with `MySqlException`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use am_script_cs::CsResource;
use am_script_lua::{Action, LuaResource};

#[test]
fn csharp_queries_run_or_fail_cleanly() {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let runtime = target.join("dotnet");
    let fixture = target.join("dotnet-dbfixture").join("DbFixture.dll");
    if !fixture.is_file() || !runtime.join("AmericanM.Runtime.dll").is_file() {
        assert!(
            std::env::var_os("AMERICANM_CS_TESTS").is_none(),
            "the C# builds are missing"
        );
        eprintln!("skipped: build the C# runtime and DbFixture first");
        return;
    }
    am_script_cs::start(&runtime).unwrap();
    let r = LuaResource::new("db").unwrap();
    let url = std::env::var("AMERICANM_MYSQL_URL").ok();
    if let Some(url) = &url {
        let setup = format!(
            "function GetConvar(k, d) if k == 'mysql_connection_string' then return {url:?} end return d end"
        );
        r.exec("setup.lua", &setup).unwrap();
    }
    let cs = CsResource::new(r.lua()).unwrap();
    cs.load(&fixture).unwrap();
    let mut out: Vec<String> = Vec::new();
    let start = Instant::now();
    while !out.iter().any(|l| l == "done") {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out: {out:#?}"
        );
        let (actions, errors) = r.tick(Instant::now());
        assert!(errors.is_empty(), "{errors:?}\n{out:#?}");
        out.extend(actions.into_iter().filter_map(|a| match a {
            Action::Log { text, .. } => Some(text),
            _ => None,
        }));
        std::thread::sleep(Duration::from_millis(5));
    }
    let all = out.join("\n");
    eprintln!("{all}");
    let want: &[&str] = if url.is_some() {
        &[
            "id 1",
            "rows 1 Lucia 500",
            "scalar 2",
            "single Lucia True",
            "changed 2",
            "after tx 121",
            "error yes",
        ]
    } else {
        &["failed True"]
    };
    for w in want {
        assert!(all.contains(w), "no {w:?} in:\n{all}");
    }
    assert!(!all.contains("failed") || url.is_none(), "{all}");
}
