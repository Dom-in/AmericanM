//! `MySQL` from JavaScript against a real database. Runs only when
//! `AMERICANM_MYSQL_URL` names one (CI starts a MySQL server for it). The
//! test makes and drops its own table.

use std::time::{Duration, Instant};

use am_script_js::JsResource;
use am_script_lua::{Action, LuaResource};

const SCRIPT: &str = r#"
(async () => {
    await MySQL.query("DROP TABLE IF EXISTS am_js_test");
    await MySQL.query("CREATE TABLE am_js_test (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(32) NOT NULL, money BIGINT NOT NULL)");
    const id = await MySQL.insert("INSERT INTO am_js_test (name, money) VALUES (?, ?)", ["Lucia", 500]);
    await MySQL.insert("INSERT INTO am_js_test (name, money) VALUES (?, ?)", ["Jason", 20]);
    console.log("id " + id);
    const rows = await MySQL.query("SELECT name, money FROM am_js_test WHERE money > ?", [100]);
    console.log("rows " + rows.length + " " + rows[0].name + " " + rows[0].money);
    console.log("scalar " + await MySQL.scalar("SELECT COUNT(*) FROM am_js_test"));
    const one = await MySQL.single("SELECT name FROM am_js_test WHERE id = ?", [id]);
    console.log("single " + one.name);
    console.log("changed " + await MySQL.update("UPDATE am_js_test SET money = money + 1"));
    try {
        await MySQL.query("SELEKT 1");
        console.log("error no");
    } catch (e) {
        console.log("error " + (e instanceof Error));
    }
    MySQL.query("SELECT name FROM am_js_test ORDER BY id", (r) => {
        console.log("callback " + r[1].name);
        MySQL.query("DROP TABLE am_js_test").then(() => console.log("done"));
    });
})();
"#;

#[test]
fn javascript_queries_run_against_a_real_database() {
    let Ok(url) = std::env::var("AMERICANM_MYSQL_URL") else {
        eprintln!("skipped: set AMERICANM_MYSQL_URL to run it");
        return;
    };
    let r = LuaResource::new("db").unwrap();
    let setup = format!(
        "function GetConvar(k, d) if k == 'mysql_connection_string' then return {url:?} end return d end"
    );
    r.exec("setup.lua", &setup).unwrap();
    let js = JsResource::new(r.lua()).unwrap();
    let mut out: Vec<String> = Vec::new();
    let take = |actions: Vec<Action>, out: &mut Vec<String>| {
        for a in actions {
            if let Action::Log { text, .. } = a {
                out.push(text);
            }
        }
    };
    js.exec("db.js", SCRIPT).unwrap();
    let start = Instant::now();
    while !out.iter().any(|l| l.ends_with("done")) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out: {out:#?}"
        );
        let (actions, errors) = r.tick(Instant::now());
        assert!(errors.is_empty(), "{errors:?}\n{out:#?}");
        take(actions, &mut out);
        js.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let all = out.join("\n");
    for want in [
        "id 1",
        "rows 1 Lucia 500",
        "scalar 2",
        "single Lucia",
        "changed 2",
        "error true",
        "callback Jason",
    ] {
        assert!(all.contains(want), "no {want:?} in:\n{all}");
    }
}

#[test]
fn without_a_database_queries_reject() {
    let r = LuaResource::new("db").unwrap();
    let js = JsResource::new(r.lua()).unwrap();
    js.exec(
        "db.js",
        r#"console.log("has " + typeof MySQL.query + " " + typeof MySQL.ready);
        MySQL.query("SELECT 1").then(() => console.log("no"), (e) => console.log("rejected " + (e instanceof Error)));"#,
    )
    .unwrap();
    let mut out: Vec<String> = Vec::new();
    let start = Instant::now();
    while !out.iter().any(|l| l.starts_with("rejected") || l == "no") {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {out:#?}"
        );
        let (actions, _) = r.tick(Instant::now());
        out.extend(actions.into_iter().filter_map(|a| match a {
            Action::Log { text, .. } => Some(text),
            _ => None,
        }));
        js.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        out.contains(&"has function function".to_string()),
        "{out:#?}"
    );
    assert!(out.contains(&"rejected true".to_string()), "{out:#?}");
}
