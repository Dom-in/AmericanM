//! `MySQL` against a real database. Runs only when `AMERICANM_MYSQL_URL`
//! names one (`mysql://user:password@host:port/database`; CI starts a MySQL
//! server for it). The test makes and drops its own table.

use std::time::{Duration, Instant};

use am_script_lua::{Action, LuaResource};

const SCRIPT: &str = r#"
CreateThread(function()
    MySQL.query.await("DROP TABLE IF EXISTS am_test")
    MySQL.query.await([[CREATE TABLE am_test (
        id INT AUTO_INCREMENT PRIMARY KEY,
        name VARCHAR(32) NOT NULL,
        money BIGINT NOT NULL DEFAULT 0,
        alive TINYINT(1) NOT NULL DEFAULT 1,
        born DATETIME NULL,
        meta TEXT NULL
    )]])
    local a = MySQL.insert.await("INSERT INTO am_test (name, money, born) VALUES (?, ?, ?)",
        { "Lucia", 500, "2026-12-10 12:00:00" })
    local b = MySQL.insert.await("INSERT INTO am_test (name, money, meta) VALUES (@name, @money, @meta)",
        { ["@name"] = "Jason", money = 20, meta = { job = "mechanic" } })
    print("ids", a, b)
    local changed = MySQL.update.await("UPDATE am_test SET money = money + ? WHERE name = ?", { 5, "Jason" })
    print("changed", changed)
    local rows = MySQL.query.await("SELECT * FROM am_test ORDER BY id")
    print("rows", #rows, rows[1].name, rows[1].money, rows[1].alive, rows[1].born, rows[2].money, rows[2].meta, rows[2].born)
    print("scalar", MySQL.scalar.await("SELECT COUNT(*) FROM am_test"))
    local one = MySQL.single.await("SELECT name FROM am_test WHERE id = ?", { b })
    print("single", one.name, MySQL.single.await("SELECT name FROM am_test WHERE id = 999"))
    print("tx", MySQL.transaction.await({
        { query = "UPDATE am_test SET money = money - 100 WHERE name = ?", values = { "Lucia" } },
        { query = "UPDATE am_test SET money = money + 100 WHERE name = ?", values = { "Jason" } },
    }))
    local ok = pcall(MySQL.transaction.await, {
        "UPDATE am_test SET money = 0",
        "INSERT INTO nowhere VALUES (1)",
    })
    print("rolled back", ok, MySQL.scalar.await("SELECT money FROM am_test WHERE name = 'Jason'"))
    local err = select(2, pcall(MySQL.query.await, "SELEKT 1"))
    print("error", err ~= nil)
    MySQL.Async.fetchAll("SELECT name FROM am_test WHERE money > @m", { ["@m"] = 300 }, function(r)
        print("async", #r, r[1].name)
        MySQL.query.await("DROP TABLE am_test")
        print("done")
    end)
end)
"#;

#[test]
fn queries_run_against_a_real_database() {
    let Ok(url) = std::env::var("AMERICANM_MYSQL_URL") else {
        eprintln!("skipped: set AMERICANM_MYSQL_URL to run it");
        return;
    };
    let r = LuaResource::new("db").unwrap();
    let setup = format!(
        "function GetConvar(k, d) if k == 'mysql_connection_string' then return {url:?} end return d end"
    );
    r.exec("setup.lua", &setup).unwrap();
    let mut out: Vec<String> = Vec::new();
    let take = |actions: Vec<Action>, out: &mut Vec<String>| {
        for a in actions {
            if let Action::Log { text, .. } = a {
                out.push(text);
            }
        }
    };
    take(r.exec("db.lua", SCRIPT).unwrap(), &mut out);
    let start = Instant::now();
    while !out.iter().any(|l| l.ends_with("done")) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out: {out:#?}"
        );
        let (actions, errors) = r.tick(Instant::now());
        assert!(errors.is_empty(), "{errors:?}\n{out:#?}");
        take(actions, &mut out);
        std::thread::sleep(Duration::from_millis(5));
    }
    let all = out.join("\n");
    for want in [
        "ids\t1\t2",
        "changed\t1",
        // 2026-12-10 12:00:00 UTC in milliseconds; JSON text; no date.
        "rows\t2\tLucia\t500\ttrue\t1796904000000\t25\t{\"job\":\"mechanic\"}\tnil",
        "scalar\t2",
        "single\tJason\tnil",
        "tx\ttrue",
        "rolled back\tfalse\t125",
        "error\ttrue",
        "async\t1\tLucia",
    ] {
        assert!(all.contains(want), "no {want:?} in:\n{all}");
    }
}
