//! JavaScript resources: QuickJS running over a resource's Lua script API.
//!
//! A resource's `.js` scripts run in a QuickJS context of their own. What
//! they call (FiveM's natives and functions such as `GetPlayerName` or
//! `TriggerClientEvent`) is the resource's Lua API, reached through one
//! bridge, so both languages see the same functions, limits, events and
//! exports. On top come FiveM's JavaScript names:
//!
//! | JavaScript | Lua underneath |
//! |---|---|
//! | `on(name, fn)` / `addEventListener` / `AddEventHandler` | `AddEventHandler` |
//! | `onNet(name, fn)` | `RegisterNetEvent` + `AddEventHandler` |
//! | `emit(name, ...args)` | `TriggerEvent` |
//! | `emitNet(name, target, ...args)` (server), `emitNet(name, ...args)` (client) | `TriggerClientEvent` / `TriggerServerEvent` |
//! | `setTimeout`, `setInterval`, `setImmediate`, `setTick` (and `clear...`) | `SetTimeout` |
//! | `exports("name", fn)`, `exports.res.name(...)` | `exports` |
//! | `source` | the Lua global `source` |
//! | `console.log` (and `info`, `warn`, `error`) | `print` |
//!
//! Every Lua global function whose name starts with an upper-case letter is
//! also a JavaScript global of the same name.
//!
//! Values cross as copies: numbers, strings, booleans, arrays and plain
//! objects (Lua tables) both ways; functions both ways as callable
//! wrappers. A JavaScript function cannot be called back from Lua while
//! JavaScript is already running (Lua runs JavaScript functions later:
//! events, timers, commands, so this only stops odd recursion).

use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::function::Rest;
use rquickjs::{Context, Ctx, Exception, Persistent, Runtime};

/// Memory one resource's JavaScript may use.
pub const MEMORY_LIMIT: usize = 64 << 20;
/// Longest one entry into JavaScript may run.
pub const CALL_BUDGET: Duration = Duration::from_millis(250);
/// Deepest nesting of arrays and objects copied between the languages.
const MAX_DEPTH: usize = 32;

thread_local! {
    /// Inside a `Context::with` on this thread.
    static IN_JS: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// One resource's JavaScript.
pub struct JsResource {
    bridge: Bridge,
}

/// The FiveM JavaScript names, over `__call` (a Lua global by name) and
/// `__get` (a Lua global's value).
const PRELUDE: &str = r#"
(() => {
    const call = globalThis.__call, get = globalThis.__get;
    const g = globalThis;
    g.on = (name, fn) => call("AddEventHandler", name, fn);
    g.addEventListener = g.on;
    g.onNet = (name, fn) => { call("RegisterNetEvent", name); return call("AddEventHandler", name, fn); };
    g.addNetEventListener = g.onNet;
    g.emit = (name, ...args) => call("TriggerEvent", name, ...args);
    let server = true;
    try { server = call("IsDuplicityVersion") !== false; } catch (_) {}
    // The server names a target player (-1: everyone); a client sends to the server.
    g.emitNet = server
        ? (name, target, ...args) => call("TriggerClientEvent", name, target, ...args)
        : (name, ...args) => call("TriggerServerEvent", name, ...args);
    g.removeEventListener = () => { throw new Error("removeEventListener is not supported yet"); };

    const timers = new Map();
    let last = 0;
    const start = (fn, ms, repeat, args) => {
        if (typeof fn !== "function") throw new TypeError("a timer needs a function");
        const id = ++last;
        const arm = () => {
            const luaId = call("SetTimeout", Math.max(0, Number(ms) || 0), () => {
                if (!timers.has(id)) return;
                if (repeat) arm(); else timers.delete(id);
                fn(...args);
            });
            timers.set(id, luaId);
        };
        arm();
        return id;
    };
    const stop = (id) => {
        const luaId = timers.get(id);
        if (luaId !== undefined) { timers.delete(id); call("ClearTimeout", luaId); }
    };
    g.setTimeout = (fn, ms, ...args) => start(fn, ms, false, args);
    g.setInterval = (fn, ms, ...args) => start(fn, ms, true, args);
    g.setImmediate = (fn, ...args) => start(fn, 0, false, args);
    g.setTick = (fn) => start(fn, 0, true, []);
    g.clearTimeout = stop;
    g.clearInterval = stop;
    g.clearImmediate = stop;
    g.clearTick = stop;

    const proxies = new Map();
    g.exports = new Proxy(function (name, fn) { return call("__js_export_add", name, fn); }, {
        get(_, resource) {
            if (typeof resource !== "string") return undefined;
            let p = proxies.get(resource);
            if (!p) {
                p = new Proxy({}, {
                    get(_, name) {
                        if (typeof name !== "string") return undefined;
                        return (...args) => call("__js_export_call", resource, name, ...args);
                    },
                });
                proxies.set(resource, p);
            }
            return p;
        },
    });

    Object.defineProperty(g, "source", { get: () => get("source"), configurable: true });

    // Server scripts: the database with oxmysql's JavaScript names; each
    // call returns a promise and also takes a callback.
    if (call("__js_has_mysql")) {
        const run = (kind) => (sql, params, cb) => {
            if (typeof params === "function") { cb = params; params = undefined; }
            return new Promise((resolve, reject) => call("__js_mysql", kind, sql, params,
                (result) => { if (cb) cb(result); resolve(result); },
                (error) => {
                    if (kind === "transaction" && cb) cb(false);
                    reject(new Error(String(error)));
                }));
        };
        g.MySQL = {
            query: run("query"), single: run("single"), scalar: run("scalar"),
            insert: run("insert"), update: run("update"), transaction: run("transaction"),
            prepare: run("query"), execute: run("query"),
            ready: (cb) => new Promise((resolve) => call("__js_mysql_ready", () => {
                if (cb) cb();
                resolve();
            })),
        };
    }

    const print = (...a) => call("print", ...a.map((v) => typeof v === "string" ? v : JSON.stringify(v)));
    g.console = { log: print, info: print, warn: print, error: print, debug: print };
})();
"#;

/// Lua helpers the prelude calls.
const LUA_HELPERS: &str = r#"
function __js_export_add(name, fn) exports(name, fn) end
function __js_export_call(resource, name, ...) return exports[resource][name](...) end
function __js_has_mysql() return type(rawget(_G, "MySQL")) == "table" end
function __js_mysql(kind, sql, params, ok, fail) MySQL[kind](sql, params):next(ok, fail) end
function __js_mysql_ready(cb) MySQL.ready(cb) end
"#;

/// A JavaScript function kept for Lua. QuickJS values are not `Send`, but
/// this one is only restored inside `Context::with`, which holds the
/// runtime's lock (rquickjs `parallel`), so no two threads touch it at once.
struct Saved(Persistent<rquickjs::Function<'static>>);
// SAFETY: see above; every use is under the runtime lock.
unsafe impl Send for Saved {}
// SAFETY: as for Send.
unsafe impl Sync for Saved {}

impl Saved {
    fn get(&self) -> Persistent<rquickjs::Function<'static>> {
        self.0.clone()
    }
}

/// What every entry into JavaScript needs: the runtime (for promise jobs),
/// the context, the time budget's deadline and the resource's Lua.
#[derive(Clone)]
struct Bridge {
    runtime: Runtime,
    context: Context,
    deadline: Arc<Mutex<Instant>>,
    lua: mlua::WeakLua,
}

impl Bridge {
    /// Runs `f` in the context under the time budget, then the promise
    /// jobs it queued; JavaScript errors as text.
    fn enter<R>(&self, f: impl FnOnce(&Ctx<'_>) -> rquickjs::Result<R>) -> Result<R, String> {
        if IN_JS.with(Cell::get) {
            return Err(
                "a JavaScript function was called back while JavaScript was running".to_owned(),
            );
        }
        *self.deadline.lock().unwrap() = Instant::now() + CALL_BUDGET;
        IN_JS.with(|c| c.set(true));
        let r = self
            .context
            .with(|ctx| f(&ctx).map_err(|e| describe(&ctx, e)));
        let r = r.and_then(|v| self.drain().map(|()| v));
        IN_JS.with(|c| c.set(false));
        r
    }

    /// Runs queued promise jobs (`then` callbacks, `async` continuations).
    fn drain(&self) -> Result<(), String> {
        loop {
            match self.runtime.execute_pending_job() {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(e) => return Err(e.0.with(|ctx| describe(&ctx, rquickjs::Error::Exception))),
            }
        }
    }

    fn lua(&self) -> rquickjs::Result<mlua::Lua> {
        self.lua.try_upgrade().ok_or_else(|| {
            rquickjs::Error::new_from_js_message("resource", "Lua", "resource stopped")
        })
    }
}

impl JsResource {
    /// JavaScript for the resource whose Lua is `lua`.
    pub fn new(lua: &mlua::Lua) -> Result<Self, Error> {
        let err = |e: rquickjs::Error| Error(e.to_string());
        let runtime = Runtime::new().map_err(err)?;
        runtime.set_memory_limit(MEMORY_LIMIT);
        let deadline = Arc::new(Mutex::new(Instant::now() + CALL_BUDGET));
        let d = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > *d.lock().unwrap())));
        let context = Context::full(&runtime).map_err(err)?;
        lua.load(LUA_HELPERS)
            .set_name("=americanm-js")
            .exec()
            .map_err(|e| Error(e.to_string()))?;
        let bridge = Bridge {
            runtime,
            context,
            deadline,
            lua: lua.weak(),
        };
        // Every Lua API function under its own name.
        let names: Vec<String> = lua
            .globals()
            .pairs::<mlua::Value, mlua::Value>()
            .filter_map(|p| {
                let (k, v) = p.ok()?;
                let k = k.as_string()?.to_str().ok()?.to_owned();
                (matches!(v, mlua::Value::Function(_))
                    && k.starts_with(|c: char| c.is_ascii_uppercase()))
                .then_some(k)
            })
            .collect();
        let b = bridge.clone();
        bridge.enter(|ctx| install(ctx, &b, names)).map_err(Error)?;
        Ok(Self { bridge })
    }

    /// Runs a script; `name` is for messages.
    pub fn exec(&self, name: &str, source: &str) -> Result<(), Error> {
        let mut opts = rquickjs::context::EvalOptions::default();
        opts.global = true;
        opts.strict = false;
        self.bridge
            .enter(|ctx| ctx.eval_with_options::<(), _>(source, opts))
            .map_err(|e| Error(format!("{name}: {e}")))
    }

    /// Runs promise jobs left over (call every tick).
    pub fn tick(&self) -> Result<(), Error> {
        self.bridge.enter(|_| Ok(())).map_err(Error)
    }

    /// Bytes the JavaScript heap uses.
    pub fn memory_used(&self) -> usize {
        self.bridge.runtime.memory_usage().memory_used_size as usize
    }
}

/// The bridge functions, the prelude and a global per Lua API function.
fn install<'js>(ctx: &Ctx<'js>, b: &Bridge, names: Vec<String>) -> rquickjs::Result<()> {
    let g = ctx.globals();
    let b1 = b.clone();
    g.set(
        "__call",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  name: String,
                  args: Rest<rquickjs::Value<'js>>|
                  -> rquickjs::Result<rquickjs::Value<'js>> {
                call_lua(&ctx, &b1, &name, args.0)
            },
        )?,
    )?;
    let b2 = b.clone();
    g.set(
        "__get",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<rquickjs::Value<'js>> {
                let lua = b2.lua()?;
                let v: mlua::Value = lua
                    .globals()
                    .get(name)
                    .map_err(|e| Exception::throw_message(&ctx, &e.to_string()))?;
                to_js(&ctx, &b2, v, 0)
            },
        )?,
    )?;
    ctx.eval::<(), _>(PRELUDE)?;
    let call: rquickjs::Function = g.get("__call")?;
    let make: rquickjs::Function = ctx.eval("(c, n) => (...a) => c(n, ...a)")?;
    for name in names {
        if g.contains_key(name.as_str())? {
            continue;
        }
        let f: rquickjs::Function = make.call((call.clone(), name.as_str()))?;
        g.set(name.as_str(), f)?;
    }
    Ok(())
}

/// An error's text, with the thrown value's message and stack.
fn describe(ctx: &Ctx<'_>, e: rquickjs::Error) -> String {
    if !matches!(e, rquickjs::Error::Exception) {
        return e.to_string();
    }
    let thrown = ctx.catch();
    if let Some(ex) = thrown.as_exception() {
        let msg = ex.message().unwrap_or_default();
        match ex.stack() {
            Some(s) if !s.trim().is_empty() => format!("{msg}\n{}", s.trim_end()),
            _ => msg,
        }
    } else if let Some(s) = thrown.as_string() {
        s.to_string().unwrap_or_default()
    } else {
        format!("{thrown:?}")
    }
}

/// `__call(name, ...args)`: the Lua global `name` called with the
/// arguments; one result as it is, several as an array.
fn call_lua<'js>(
    ctx: &Ctx<'js>,
    b: &Bridge,
    name: &str,
    args: Vec<rquickjs::Value<'js>>,
) -> rquickjs::Result<rquickjs::Value<'js>> {
    let throw = |m: String| Exception::throw_message(ctx, &m);
    let lua = b.lua()?;
    let f: mlua::Function = match lua.globals().get(name) {
        Ok(mlua::Value::Function(f)) => f,
        _ => return Err(throw(format!("{name} is not a function"))),
    };
    let args = args
        .into_iter()
        .map(|v| to_lua(ctx, b, v, 0))
        .collect::<rquickjs::Result<Vec<_>>>()?;
    let mut out = f
        .call::<mlua::MultiValue>(mlua::MultiValue::from_vec(args))
        .map_err(|e| throw(lua_message(&e)))?
        .into_vec();
    match out.len() {
        0 => Ok(rquickjs::Value::new_undefined(ctx.clone())),
        1 => to_js(ctx, b, out.remove(0), 0),
        _ => {
            let a = rquickjs::Array::new(ctx.clone())?;
            for (i, v) in out.into_iter().enumerate() {
                a.set(i, to_js(ctx, b, v, 0)?)?;
            }
            Ok(a.into_value())
        }
    }
}

/// A Lua error's message without the wrapping of callback errors.
fn lua_message(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => lua_message(cause),
        mlua::Error::RuntimeError(m) => m.clone(),
        e => e.to_string(),
    }
}

fn to_lua<'js>(
    ctx: &Ctx<'js>,
    b: &Bridge,
    v: rquickjs::Value<'js>,
    depth: usize,
) -> rquickjs::Result<mlua::Value> {
    if depth > MAX_DEPTH {
        return Err(Exception::throw_message(ctx, "value nested too deeply"));
    }
    let lua = b.lua()?;
    let lua_err = |e: mlua::Error| Exception::throw_message(ctx, &e.to_string());
    Ok(if v.is_undefined() || v.is_null() {
        mlua::Value::Nil
    } else if let Some(x) = v.as_bool() {
        mlua::Value::Boolean(x)
    } else if let Some(i) = v.as_int() {
        mlua::Value::Integer(i64::from(i))
    } else if let Some(f) = v.as_float() {
        if f.fract() == 0.0 && f.abs() < 9.0e15 {
            mlua::Value::Integer(f as i64)
        } else {
            mlua::Value::Number(f)
        }
    } else if let Some(s) = v.as_string() {
        mlua::Value::String(lua.create_string(s.to_string()?).map_err(lua_err)?)
    } else if let Some(f) = v.as_function() {
        let saved = Saved(Persistent::save(ctx, f.clone()));
        let b = b.clone();
        mlua::Value::Function(
            lua.create_function(move |_, args: mlua::MultiValue| {
                let saved = saved.get();
                b.enter(|ctx| {
                    let f = saved.restore(ctx)?;
                    let a = args
                        .into_iter()
                        .map(|v| to_js(ctx, &b, v, 0))
                        .collect::<rquickjs::Result<Vec<_>>>()?;
                    let ret: rquickjs::Value = f.call((Rest(a),))?;
                    to_lua(ctx, &b, ret, 0)
                })
                .map_err(mlua::Error::RuntimeError)
            })
            .map_err(lua_err)?,
        )
    } else if let Some(a) = v.as_array() {
        let t = lua.create_table().map_err(lua_err)?;
        for (i, item) in a.iter::<rquickjs::Value>().enumerate() {
            t.raw_set(i + 1, to_lua(ctx, b, item?, depth + 1)?)
                .map_err(lua_err)?;
        }
        mlua::Value::Table(t)
    } else if let Some(o) = v.as_object() {
        let t = lua.create_table().map_err(lua_err)?;
        for p in o.props::<String, rquickjs::Value>() {
            let (k, item) = p?;
            t.raw_set(k, to_lua(ctx, b, item, depth + 1)?)
                .map_err(lua_err)?;
        }
        mlua::Value::Table(t)
    } else {
        return Err(Exception::throw_message(
            ctx,
            &format!("cannot pass a {} to Lua", v.type_name()),
        ));
    })
}

/// A Lua `vector2`..`vector4`'s numbers.
fn vector_parts(t: &mlua::Table) -> Option<Vec<f64>> {
    let name: String = t.metatable()?.raw_get("__name").ok()?;
    let n = match name.as_str() {
        "vector2" => 2,
        "vector3" => 3,
        "vector4" => 4,
        _ => return None,
    };
    ["x", "y", "z", "w"][..n]
        .iter()
        .map(|k| t.raw_get::<f64>(*k).ok())
        .collect()
}

fn to_js<'js>(
    ctx: &Ctx<'js>,
    b: &Bridge,
    v: mlua::Value,
    depth: usize,
) -> rquickjs::Result<rquickjs::Value<'js>> {
    if depth > MAX_DEPTH {
        return Err(Exception::throw_message(ctx, "value nested too deeply"));
    }
    let lerr = |e: mlua::Error| Exception::throw_message(ctx, &e.to_string());
    let c = ctx.clone();
    Ok(match v {
        mlua::Value::Nil => rquickjs::Value::new_undefined(c),
        mlua::Value::Boolean(x) => rquickjs::Value::new_bool(c, x),
        mlua::Value::Integer(i) => match i32::try_from(i) {
            Ok(i) => rquickjs::Value::new_int(c, i),
            Err(_) => rquickjs::Value::new_float(c, i as f64),
        },
        mlua::Value::Number(f) => rquickjs::Value::new_float(c, f),
        mlua::Value::String(s) => rquickjs::String::from_str(c, &s.to_string_lossy())?.into_value(),
        // A Lua vector is an array here, as FiveM's JavaScript gives them.
        mlua::Value::Table(t) if vector_parts(&t).is_some() => {
            let a = rquickjs::Array::new(c)?;
            for (i, x) in vector_parts(&t).unwrap_or_default().into_iter().enumerate() {
                a.set(i, x)?;
            }
            a.into_value()
        }
        mlua::Value::Table(t) => {
            let n = t.raw_len();
            let is_array = n > 0
                && t.clone()
                    .pairs::<mlua::Value, mlua::Value>()
                    .filter_map(Result::ok)
                    .all(
                        |(k, _)| matches!(k, mlua::Value::Integer(i) if i >= 1 && i as usize <= n),
                    );
            if is_array {
                let a = rquickjs::Array::new(c)?;
                for i in 1..=n {
                    let item: mlua::Value = t.raw_get(i).map_err(lerr)?;
                    a.set(i - 1, to_js(ctx, b, item, depth + 1)?)?;
                }
                a.into_value()
            } else {
                let o = rquickjs::Object::new(c)?;
                for p in t.pairs::<mlua::Value, mlua::Value>() {
                    let (k, item) = p.map_err(lerr)?;
                    let key = match k {
                        mlua::Value::String(s) => s.to_string_lossy(),
                        mlua::Value::Integer(i) => i.to_string(),
                        mlua::Value::Number(f) => f.to_string(),
                        _ => continue,
                    };
                    o.set(key, to_js(ctx, b, item, depth + 1)?)?;
                }
                o.into_value()
            }
        }
        mlua::Value::Function(f) => {
            let b = b.clone();
            rquickjs::Function::new(c, move |ctx: Ctx<'js>, args: Rest<rquickjs::Value<'js>>| {
                let args = args
                    .0
                    .into_iter()
                    .map(|v| to_lua(&ctx, &b, v, 0))
                    .collect::<rquickjs::Result<Vec<_>>>()?;
                let v = f
                    .call::<mlua::Value>(mlua::MultiValue::from_vec(args))
                    .map_err(|e| Exception::throw_message(&ctx, &lua_message(&e)))?;
                to_js(&ctx, &b, v, 0)
            })?
            .into_value()
        }
        _ => rquickjs::Value::new_undefined(c),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Lua with `print` collecting lines and a few API stand-ins.
    fn lua() -> (mlua::Lua, Arc<Mutex<Vec<String>>>) {
        let lua = mlua::Lua::new();
        let lines: Arc<Mutex<Vec<String>>> = Arc::default();
        let l = lines.clone();
        lua.globals()
            .set(
                "print",
                lua.create_function(move |_, a: mlua::Variadic<mlua::Value>| {
                    let parts: Vec<String> = a
                        .iter()
                        .map(|v| v.to_string().unwrap_or_default())
                        .collect();
                    l.lock().unwrap().push(parts.join(" "));
                    Ok(())
                })
                .unwrap(),
            )
            .unwrap();
        lua.load(
            r#"
            handlers = {}
            function AddEventHandler(name, fn) handlers[name] = fn end
            function RegisterNetEvent(name) end
            function GetPlayerName(id) return "player" .. id end
            function Pair() return 1, "two" end
            function Fire(name, ...) source = 7; handlers[name](...) end
            "#,
        )
        .exec()
        .unwrap();
        (lua, lines)
    }

    #[test]
    fn javascript_calls_the_lua_api_and_lua_calls_its_handlers() {
        let (lua, lines) = lua();
        let js = JsResource::new(&lua).unwrap();
        js.exec(
            "server.js",
            r#"
            console.log(GetPlayerName(3));
            console.log(Pair());
            on("greet", (who, n) => console.log(`hi ${who} ${n + 1} from ${source}`));
            onNet("netthing", () => {});
            "#,
        )
        .unwrap();
        lua.load(r#"Fire("greet", "bob", 41)"#).exec().unwrap();
        assert_eq!(
            *lines.lock().unwrap(),
            ["player3", "[1,\"two\"]", "hi bob 42 from 7"]
        );
    }

    #[test]
    fn tables_and_objects_cross_both_ways() {
        let (lua, lines) = lua();
        lua.load(r#"function Echo(v) return v end"#).exec().unwrap();
        let js = JsResource::new(&lua).unwrap();
        js.exec(
            "t.js",
            r#"console.log(Echo({a: 1, b: [1, 2, {c: "x"}], d: 1.5, e: true}));"#,
        )
        .unwrap();
        let got = lines.lock().unwrap()[0].clone();
        for part in [
            r#""a":1"#,
            r#""b":[1,2,{"c":"x"}]"#,
            r#""d":1.5"#,
            r#""e":true"#,
        ] {
            assert!(got.contains(part), "{got}");
        }
    }

    #[test]
    fn lua_vectors_are_arrays() {
        let (lua, lines) = lua();
        lua.load(
            r#"function Where() return setmetatable({ x = 1.5, y = 2.0, z = 3.0 }, { __name = "vector3" }) end"#,
        )
        .exec()
        .unwrap();
        let js = JsResource::new(&lua).unwrap();
        js.exec(
            "v.js",
            "const [x, y, z] = Where(); console.log(JSON.stringify([x, y, z]))",
        )
        .unwrap();
        assert_eq!(lines.lock().unwrap()[0], "[1.5,2,3]");
    }

    #[test]
    fn errors_and_endless_loops_come_back_as_errors() {
        let (lua, _) = lua();
        let js = JsResource::new(&lua).unwrap();
        let e = js.exec("bad.js", "throw new Error('boom')").unwrap_err();
        assert!(e.0.contains("boom"), "{e}");
        let e = js.exec("missing.js", "NoSuchThing()").unwrap_err();
        assert!(e.0.contains("NoSuchThing"), "{e}");
        let started = Instant::now();
        assert!(js.exec("loop.js", "for (;;) {}").is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        // Still usable afterwards.
        js.exec("ok.js", "console.log(GetPlayerName(1))").unwrap();
    }

    #[test]
    fn promises_settle_within_the_call() {
        let (lua, lines) = lua();
        let js = JsResource::new(&lua).unwrap();
        js.exec(
            "p.js",
            r#"(async () => { await null; console.log("after await"); })();"#,
        )
        .unwrap();
        assert_eq!(*lines.lock().unwrap(), ["after await"]);
    }
}
