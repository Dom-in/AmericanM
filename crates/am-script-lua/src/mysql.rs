//! `MySQL`: server scripts query a MySQL or MariaDB database, with the
//! names FiveM resources use (oxmysql's `MySQL.query`, `MySQL.insert`, ...
//! with callbacks, promises and `.await`, and the older `MySQL.Async` /
//! `MySQL.Sync` names).
//!
//! The database is the one the `mysql_connection_string` convar names,
//! either as a URL (`mysql://user:password@host:3306/database`) or as
//! `key=value;` pairs (`host=localhost;user=root;password=;database=rp`).
//! Every resource shares one pool of connections per connection string.
//! Queries run on threads of their own; a script thread waits for each and
//! hands the result over on a later tick, so a slow query never holds the
//! server.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use mlua::{Lua, Table, Value};
use mysql::prelude::Queryable;

/// Queries one resource may have in flight.
const MAX_IN_FLIGHT: usize = 64;
/// The most rows one query hands to a script.
const MAX_ROWS: usize = 100_000;

/// A value as it crosses between a query's thread and Lua.
#[derive(Debug, Clone, PartialEq)]
enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(Vec<u8>),
}

/// What a query gives back.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    /// Rows of (column, value), for statements that return rows.
    Rows(Vec<Vec<(String, Cell)>>),
    /// For statements that change things.
    Changed {
        affected: u64,
        insert_id: u64,
    },
    /// A transaction went through (true) or was rolled back (false).
    Committed(bool),
    Ready,
}

/// What a script asked for, and how its result is shaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Query,
    Single,
    Scalar,
    Insert,
    Update,
    Transaction,
    Ready,
}

impl Kind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "query" => Self::Query,
            "single" => Self::Single,
            "scalar" => Self::Scalar,
            "insert" => Self::Insert,
            "update" => Self::Update,
            "transaction" => Self::Transaction,
            "ready" => Self::Ready,
            _ => return None,
        })
    }
}

/// One statement with its parameters.
#[derive(Debug, Clone)]
struct Statement {
    sql: String,
    params: mysql::Params,
}

#[derive(Default)]
struct Queries {
    next: u64,
    /// In flight (`None`) or done.
    slots: HashMap<u64, Option<Result<Outcome, String>>>,
}

/// The pools, one per connection string, shared by every resource.
fn pools() -> &'static Mutex<HashMap<String, mysql::Pool>> {
    static POOLS: OnceLock<Mutex<HashMap<String, mysql::Pool>>> = OnceLock::new();
    POOLS.get_or_init(Mutex::default)
}

fn pool(connection: &str) -> Result<mysql::Pool, String> {
    if let Some(p) = pools().lock().unwrap().get(connection) {
        return Ok(p.clone());
    }
    let opts = options(connection)?;
    let p = mysql::Pool::new(opts).map_err(|e| e.to_string())?;
    pools()
        .lock()
        .unwrap()
        .insert(connection.to_owned(), p.clone());
    Ok(p)
}

/// Connection options from a URL or from `key=value;` pairs.
fn options(connection: &str) -> Result<mysql::Opts, String> {
    let c = connection.trim();
    if c.is_empty() {
        return Err("no database: set the convar mysql_connection_string".into());
    }
    if c.starts_with("mysql://") || c.starts_with("mariadb://") {
        let url = c.replacen("mariadb://", "mysql://", 1);
        // The driver always talks utf8mb4 and refuses parameters it does not
        // know, as oxmysql's `charset`.
        let url = match url.split_once('?') {
            Some((base, query)) => {
                let kept: Vec<&str> = query
                    .split('&')
                    .filter(|p| !p.is_empty() && !p.to_ascii_lowercase().starts_with("charset="))
                    .collect();
                if kept.is_empty() {
                    base.to_owned()
                } else {
                    format!("{base}?{}", kept.join("&"))
                }
            }
            None => url,
        };
        return mysql::Opts::from_url(&url).map_err(|e| format!("mysql_connection_string: {e}"));
    }
    let mut b = mysql::OptsBuilder::new();
    for part in c.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (k, v) = part
            .split_once('=')
            .ok_or_else(|| format!("mysql_connection_string: {part:?} is not key=value"))?;
        let v = v.trim().to_owned();
        b = match k.trim().to_ascii_lowercase().as_str() {
            "host" | "server" => b.ip_or_hostname(Some(v)),
            "port" => b.tcp_port(
                v.parse()
                    .map_err(|_| format!("mysql_connection_string: port {v:?}"))?,
            ),
            "user" | "userid" | "username" | "user id" => b.user(Some(v)),
            "password" | "pwd" => b.pass(Some(v)),
            "database" | "db" => b.db_name(Some(v)),
            // Accepted and left to the defaults.
            "charset" | "connectionlimit" | "connection limit" | "ssl" => b,
            other => return Err(format!("mysql_connection_string: unknown key {other:?}")),
        };
    }
    Ok(b.into())
}

/// `@name` and `:name` in `sql` as `:name` (the form the driver reads),
/// leaving quoted text alone.
fn named_sql(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut quote: Option<char> = None;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                out.push(c);
                if c == '\\' {
                    if let Some(n) = chars.next() {
                        out.push(n);
                    }
                } else if c == q {
                    quote = None;
                }
            }
            None => {
                if matches!(c, '\'' | '"' | '`') {
                    quote = Some(c);
                    out.push(c);
                } else if c == '@'
                    && !out.ends_with('@')
                    && chars
                        .peek()
                        .is_some_and(|n| n.is_ascii_alphabetic() || *n == '_')
                {
                    out.push(':');
                } else {
                    out.push(c);
                }
            }
        }
    }
    out
}

/// A Lua value as a parameter.
fn param(v: &Value) -> mlua::Result<mysql::Value> {
    Ok(match v {
        Value::Nil => mysql::Value::NULL,
        Value::Boolean(b) => mysql::Value::Int(i64::from(*b)),
        Value::Integer(i) => mysql::Value::Int(*i),
        Value::Number(n) => mysql::Value::Double(*n),
        Value::String(s) => mysql::Value::Bytes(s.as_bytes().to_vec()),
        // As oxmysql: a table goes in as JSON text.
        Value::Table(_) => {
            let j = crate::compat::lua_to_json(v, 0)?;
            mysql::Value::Bytes(j.to_string().into_bytes())
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "a {} cannot be a query parameter",
                other.type_name()
            )));
        }
    })
}

/// A statement: positional parameters from a list (`?`), named ones from a
/// table with string keys (`@name` or `:name`; keys may carry the `@`).
fn statement(sql: &str, params: &Value) -> mlua::Result<Statement> {
    let Value::Table(t) = params else {
        if params.is_nil() {
            return Ok(Statement {
                sql: sql.to_owned(),
                params: mysql::Params::Empty,
            });
        }
        return Ok(Statement {
            sql: sql.to_owned(),
            params: mysql::Params::Positional(vec![param(params)?]),
        });
    };
    let len = t.raw_len();
    let mut named = HashMap::new();
    let mut count = 0;
    for pair in t.clone().pairs::<Value, Value>() {
        let (k, v) = pair?;
        count += 1;
        if let Value::String(k) = k {
            let k = k.to_string_lossy();
            let k = k.trim_start_matches(['@', ':']);
            named.insert(k.as_bytes().to_vec(), param(&v)?);
        }
    }
    if !named.is_empty() {
        if named.len() != count {
            return Err(mlua::Error::runtime(
                "query parameters are either a list or named, not both",
            ));
        }
        return Ok(Statement {
            sql: named_sql(sql),
            params: mysql::Params::Named(named),
        });
    }
    let list = (1..=len)
        .map(|i| t.raw_get::<Value>(i).and_then(|v| param(&v)))
        .collect::<mlua::Result<Vec<_>>>()?;
    Ok(Statement {
        sql: sql.to_owned(),
        params: if list.is_empty() {
            mysql::Params::Empty
        } else {
            mysql::Params::Positional(list)
        },
    })
}

/// Days since 1970-01-01 of a date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A column's value as a script gets it: dates as milliseconds since 1970
/// (UTC, as oxmysql gives them), `TINYINT(1)` as a boolean, times as
/// `HH:MM:SS`, other numbers as numbers and everything else as text.
fn cell(v: mysql::Value, col: &mysql::Column) -> Cell {
    use mysql::consts::ColumnType as T;
    let boolean = col.column_type() == T::MYSQL_TYPE_TINY && col.column_length() == 1;
    match v {
        mysql::Value::NULL => Cell::Null,
        mysql::Value::Int(i) if boolean => Cell::Bool(i != 0),
        mysql::Value::Int(i) => Cell::Int(i),
        mysql::Value::UInt(u) => i64::try_from(u).map_or(Cell::Float(u as f64), Cell::Int),
        mysql::Value::Float(f) => Cell::Float(f64::from(f)),
        mysql::Value::Double(f) => Cell::Float(f),
        mysql::Value::Bytes(b) => match col.column_type() {
            // Numbers sent as text (DECIMAL, or the text protocol).
            T::MYSQL_TYPE_TINY if boolean => Cell::Bool(b != b"0"),
            T::MYSQL_TYPE_TINY
            | T::MYSQL_TYPE_SHORT
            | T::MYSQL_TYPE_LONG
            | T::MYSQL_TYPE_INT24
            | T::MYSQL_TYPE_LONGLONG => std::str::from_utf8(&b)
                .ok()
                .and_then(|s| s.parse().ok())
                .map_or(Cell::Text(b), Cell::Int),
            T::MYSQL_TYPE_FLOAT | T::MYSQL_TYPE_DOUBLE => std::str::from_utf8(&b)
                .ok()
                .and_then(|s| s.parse().ok())
                .map_or(Cell::Text(b), Cell::Float),
            _ => Cell::Text(b),
        },
        mysql::Value::Date(y, mo, d, h, mi, s, us) => {
            let days = days_from_civil(i64::from(y), i64::from(mo), i64::from(d));
            let secs = days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s);
            Cell::Int(secs * 1000 + i64::from(us) / 1000)
        }
        mysql::Value::Time(neg, days, h, mi, s, _) => {
            let hours = days * 24 + u32::from(h);
            Cell::Text(
                format!("{}{hours:02}:{mi:02}:{s:02}", if neg { "-" } else { "" }).into_bytes(),
            )
        }
    }
}

/// Runs one statement on `conn`.
fn run<C: Queryable>(conn: &mut C, st: Statement) -> Result<Outcome, String> {
    let mut result = conn
        .exec_iter(st.sql.as_str(), st.params)
        .map_err(|e| e.to_string())?;
    let columns = result.columns();
    if columns.as_ref().is_empty() {
        let (affected, insert_id) = (result.affected_rows(), result.last_insert_id().unwrap_or(0));
        drop(result);
        return Ok(Outcome::Changed {
            affected,
            insert_id,
        });
    }
    let cols: Vec<mysql::Column> = columns.as_ref().to_vec();
    let mut rows = Vec::new();
    for row in result.by_ref() {
        let row = row.map_err(|e| e.to_string())?;
        if rows.len() >= MAX_ROWS {
            return Err(format!("the query gives more than {MAX_ROWS} rows"));
        }
        let values = row.unwrap();
        rows.push(
            cols.iter()
                .zip(values)
                .map(|(c, v)| (c.name_str().into_owned(), cell(v, c)))
                .collect(),
        );
    }
    Ok(Outcome::Rows(rows))
}

fn execute(connection: &str, kind: Kind, statements: Vec<Statement>) -> Result<Outcome, String> {
    let pool = pool(connection)?;
    let mut conn = pool.get_conn().map_err(|e| e.to_string())?;
    match kind {
        Kind::Ready => {
            conn.query_drop("SELECT 1").map_err(|e| e.to_string())?;
            Ok(Outcome::Ready)
        }
        Kind::Transaction => {
            let mut tx = conn
                .start_transaction(mysql::TxOpts::default())
                .map_err(|e| e.to_string())?;
            for st in statements {
                if let Err(e) = run(&mut tx, st) {
                    tx.rollback().map_err(|r| format!("{e}; rollback: {r}"))?;
                    return Err(e);
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
            Ok(Outcome::Committed(true))
        }
        _ => {
            let st = statements.into_iter().next().ok_or("no statement to run")?;
            run(&mut conn, st)
        }
    }
}

fn to_lua(lua: &Lua, c: Cell) -> mlua::Result<Value> {
    Ok(match c {
        Cell::Null => Value::Nil,
        Cell::Bool(b) => Value::Boolean(b),
        Cell::Int(i) => Value::Integer(i),
        Cell::Float(f) => Value::Number(f),
        Cell::Text(b) => Value::String(lua.create_string(b)?),
    })
}

fn row_table(lua: &Lua, row: Vec<(String, Cell)>) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    for (k, v) in row {
        t.set(k, to_lua(lua, v)?)?;
    }
    Ok(t)
}

/// The result shaped for what the script asked.
fn shape(lua: &Lua, kind: Kind, out: Outcome) -> mlua::Result<Value> {
    Ok(match (kind, out) {
        (Kind::Query, Outcome::Rows(rows)) => {
            let t = lua.create_table()?;
            for (i, row) in rows.into_iter().enumerate() {
                t.raw_set(i + 1, row_table(lua, row)?)?;
            }
            Value::Table(t)
        }
        (Kind::Single, Outcome::Rows(rows)) => match rows.into_iter().next() {
            Some(row) => Value::Table(row_table(lua, row)?),
            None => Value::Nil,
        },
        (Kind::Scalar, Outcome::Rows(rows)) => {
            match rows.into_iter().next().and_then(|r| r.into_iter().next()) {
                Some((_, v)) => to_lua(lua, v)?,
                None => Value::Nil,
            }
        }
        (Kind::Insert, Outcome::Changed { insert_id, .. }) => Value::Integer(insert_id as i64),
        (Kind::Update, Outcome::Changed { affected, .. }) => Value::Integer(affected as i64),
        (
            Kind::Query,
            Outcome::Changed {
                affected,
                insert_id,
            },
        ) => {
            let t = lua.create_table()?;
            t.set("affectedRows", affected as i64)?;
            t.set("insertId", insert_id as i64)?;
            Value::Table(t)
        }
        (Kind::Transaction, Outcome::Committed(ok)) => Value::Boolean(ok),
        (Kind::Ready, Outcome::Ready) => Value::Boolean(true),
        // A statement that changed things asked for as rows, or the other
        // way round: nothing to give.
        (Kind::Single | Kind::Scalar, Outcome::Changed { .. }) => Value::Nil,
        (Kind::Insert | Kind::Update, Outcome::Rows(_)) => Value::Integer(0),
        _ => Value::Nil,
    })
}

const MYSQL_LUA: &str = r#"
local start, poll = ...
local function run(kind, sql, params, cb)
    if type(params) == "function" then params, cb = nil, params end
    if cb ~= nil and type(cb) ~= "function" then error("MySQL: the callback must be a function", 3) end
    local id = start(kind, sql, params)
    local p = promise.new()
    CreateThread(function()
        while true do
            local done, ok, result = poll(id, kind)
            if done then
                if ok then
                    if cb then cb(result) end
                    p:resolve(result)
                else
                    print("MySQL: " .. tostring(result))
                    if kind == "transaction" and cb then cb(false) end
                    p:reject(result)
                end
                return
            end
            Wait(0)
        end
    end)
    return p
end
local function api(kind)
    return setmetatable({
        await = function(sql, params)
            return Citizen.Await(run(kind, sql, params))
        end,
    }, {
        __call = function(_, sql, params, cb)
            return run(kind, sql, params, cb)
        end,
    })
end
MySQL = {
    query = api("query"),
    single = api("single"),
    scalar = api("scalar"),
    insert = api("insert"),
    update = api("update"),
    -- A list of statements, as strings (with `params` for all) or as
    -- { query = sql, values = params } (or { sql, params }); true when
    -- all went through, false when they were rolled back.
    transaction = api("transaction"),
    -- Runs `cb` once the database answers.
    ready = function(cb)
        run("ready", "", nil, function() if cb then cb() end end)
    end,
}
MySQL.prepare = MySQL.query
MySQL.execute = MySQL.query
-- The older names (mysql-async).
MySQL.Async = {
    fetchAll = function(sql, params, cb) MySQL.query(sql, params, cb) end,
    fetchScalar = function(sql, params, cb) MySQL.scalar(sql, params, cb) end,
    fetchSingle = function(sql, params, cb) MySQL.single(sql, params, cb) end,
    insert = function(sql, params, cb) MySQL.insert(sql, params, cb) end,
    execute = function(sql, params, cb) MySQL.update(sql, params, cb) end,
    transaction = function(list, params, cb) MySQL.transaction(list, params, cb) end,
}
MySQL.Sync = {
    fetchAll = MySQL.query.await,
    fetchScalar = MySQL.scalar.await,
    fetchSingle = MySQL.single.await,
    insert = MySQL.insert.await,
    execute = MySQL.update.await,
    transaction = MySQL.transaction.await,
}
-- For C#: runs a query and reports `sink(token, ok, result or error)`.
function __americanm_mysql(kind, sql, params, token, sink)
    if kind == "ready" then
        MySQL.ready(function() sink(token, true) end)
        return
    end
    MySQL[kind](sql, params):next(function(r) sink(token, true, r) end,
        function(e) sink(token, false, tostring(e)) end)
end
"#;

/// Puts `MySQL` into the globals of a server resource's Lua.
pub fn install(lua: &Lua) -> mlua::Result<()> {
    let queries: Arc<Mutex<Queries>> = Arc::default();
    let q = queries.clone();
    let start = lua.create_function(move |lua, (kind, sql, params): (String, Value, Value)| {
        let kind =
            Kind::parse(&kind).ok_or_else(|| mlua::Error::runtime("MySQL: unknown request"))?;
        let statements = match kind {
            Kind::Ready => Vec::new(),
            Kind::Transaction => transaction(&sql, &params)?,
            _ => {
                let Value::String(sql) = sql else {
                    return Err(mlua::Error::runtime("MySQL: the query must be a string"));
                };
                vec![statement(&sql.to_str()?, &params)?]
            }
        };
        let connection: String = match lua.globals().get::<mlua::Function>("GetConvar") {
            Ok(f) => f.call(("mysql_connection_string", ""))?,
            Err(_) => String::new(),
        };
        let mut g = q.lock().unwrap();
        if g.slots.values().filter(|s| s.is_none()).count() >= MAX_IN_FLIGHT {
            return Err(mlua::Error::runtime(format!(
                "MySQL: {MAX_IN_FLIGHT} queries already in flight"
            )));
        }
        g.next += 1;
        let id = g.next;
        g.slots.insert(id, None);
        drop(g);
        let done = q.clone();
        let spawned = std::thread::Builder::new()
            .name("americanm-mysql".into())
            .spawn(move || {
                let out = execute(&connection, kind, statements);
                if let Some(slot) = done.lock().unwrap().slots.get_mut(&id) {
                    *slot = Some(out);
                }
            });
        if let Err(e) = spawned {
            q.lock().unwrap().slots.insert(id, Some(Err(e.to_string())));
        }
        Ok(id)
    })?;
    let poll = lua.create_function(move |lua, (id, kind): (u64, String)| {
        let mut g = queries.lock().unwrap();
        if !matches!(g.slots.get(&id), Some(Some(_))) {
            return Ok((false, true, Value::Nil));
        }
        let out = g.slots.remove(&id).flatten().expect("checked above");
        drop(g);
        let kind = Kind::parse(&kind).unwrap_or(Kind::Query);
        Ok(match out {
            Ok(o) => (true, true, shape(lua, kind, o)?),
            Err(e) => (true, false, Value::String(lua.create_string(e)?)),
        })
    })?;
    lua.load(MYSQL_LUA)
        .set_name("=mysql")
        .call::<()>((start, poll))
}

/// A transaction's statements: strings sharing `params`, or tables
/// `{ query = sql, values = params }` / `{ sql, params }`.
fn transaction(list: &Value, params: &Value) -> mlua::Result<Vec<Statement>> {
    let Value::Table(list) = list else {
        return Err(mlua::Error::runtime(
            "MySQL.transaction needs a list of statements",
        ));
    };
    let mut out = Vec::new();
    for item in list.sequence_values::<Value>() {
        match item? {
            Value::String(sql) => out.push(statement(&sql.to_str()?, params)?),
            Value::Table(t) => {
                let sql: Option<String> = t.get("query").or_else(|_| t.get(1))?;
                let sql = sql.ok_or_else(|| {
                    mlua::Error::runtime("MySQL.transaction: a statement without a query")
                })?;
                let values: Value = match t.get::<Value>("values")? {
                    Value::Nil => t
                        .get::<Value>("parameters")
                        .and_then(|v| if v.is_nil() { t.get(2) } else { Ok(v) })?,
                    v => v,
                };
                out.push(statement(&sql, &values)?);
            }
            other => {
                return Err(mlua::Error::runtime(format!(
                    "MySQL.transaction: a {} is not a statement",
                    other.type_name()
                )));
            }
        }
    }
    if out.is_empty() {
        return Err(mlua::Error::runtime("MySQL.transaction: no statements"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_parameters_become_the_drivers_form() {
        assert_eq!(
            named_sql("SELECT * FROM users WHERE id = @id AND note = '@not' AND x = :x"),
            "SELECT * FROM users WHERE id = :id AND note = '@not' AND x = :x"
        );
        assert_eq!(
            named_sql("SELECT 'it''s @a', \"@b\\\"@c\", @d"),
            "SELECT 'it''s @a', \"@b\\\"@c\", :d"
        );
        // A user variable needs a letter after @; an email in text stays.
        assert_eq!(named_sql("SELECT @@version"), "SELECT @@version");
    }

    #[test]
    fn connection_strings_in_both_forms() {
        let o = options("mysql://rp:secret@127.0.0.1:3307/leonida?charset=utf8mb4").unwrap();
        assert_eq!(o.get_user(), Some("rp"));
        assert_eq!(o.get_tcp_port(), 3307);
        assert_eq!(o.get_db_name(), Some("leonida"));
        let o =
            options("host=localhost;port=3308;user=root;password=;database=es_extended").unwrap();
        assert_eq!(o.get_ip_or_hostname(), "localhost");
        assert_eq!(o.get_tcp_port(), 3308);
        assert_eq!(o.get_db_name(), Some("es_extended"));
        assert!(options("").is_err());
        assert!(options("host").is_err());
        assert!(options("colour=blue").is_err());
    }

    #[test]
    fn dates_are_milliseconds_since_1970() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2026, 12, 10), 20_797);
    }

    #[test]
    fn parameters_as_a_list_or_named() {
        let lua = Lua::new();
        let p = |code: &str| -> mlua::Result<Statement> {
            let v: Value = lua.load(code).eval()?;
            statement("SELECT @a, ?", &v)
        };
        let st = p("{ 1, 'two', true, 1.5 }").unwrap();
        assert_eq!(
            st.params,
            mysql::Params::Positional(vec![
                mysql::Value::Int(1),
                mysql::Value::Bytes(b"two".to_vec()),
                mysql::Value::Int(1),
                mysql::Value::Double(1.5),
            ])
        );
        let st = p("{ ['@a'] = 7 }").unwrap();
        assert_eq!(st.sql, "SELECT :a, ?");
        let mysql::Params::Named(m) = st.params else {
            panic!()
        };
        assert_eq!(m.get(b"a".as_slice()), Some(&mysql::Value::Int(7)));
        assert!(p("{ 1, a = 2 }").is_err());
        assert_eq!(p("{}").unwrap().params, mysql::Params::Empty);
    }
}
