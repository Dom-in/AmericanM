//! Functions resources share with each other, as FiveM's `exports`:
//!
//! ```lua
//! -- in resource "bank"
//! exports("balance", function(player) return 100 end)
//! -- in any other resource on the same side
//! local money = exports.bank:balance(source)
//! ```
//!
//! Each resource has a Lua state of its own, so arguments and results are
//! copied across as [`Value`]s (no functions). The callee runs under its own
//! time budget. Exports belong to the side they were made on: server
//! resources see the server's, client resources the client's.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use am_protocol::Value;
use mlua::{Function, Lua, MultiValue, RegistryKey, WeakLua};

/// Calls inside calls (an export calling an export…) at most.
const MAX_DEPTH: usize = 16;
/// Exports a resource may make.
const MAX_EXPORTS: usize = 512;

struct Entry {
    lua: WeakLua,
    /// Starts the resource's time budget for a call.
    arm: Arc<dyn Fn() + Send + Sync>,
    fns: HashMap<String, RegistryKey>,
}

/// Every resource's exports on one side; shared by its resources.
#[derive(Default)]
pub struct Exports {
    entries: Mutex<HashMap<String, Entry>>,
    depth: AtomicUsize,
    /// The export calls in progress, innermost last: (callee, caller).
    calls: Mutex<Vec<(String, String)>>,
}

pub type SharedExports = Arc<Exports>;

impl Exports {
    /// A resource stopped: its exports go.
    pub fn remove(&self, resource: &str) {
        self.entries.lock().unwrap().remove(resource);
    }

    /// Whether `resource` exports `name`.
    pub fn has(&self, resource: &str, name: &str) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(resource)
            .is_some_and(|e| e.fns.contains_key(name))
    }

    fn add(
        &self,
        resource: &str,
        lua: &Lua,
        arm: &Arc<dyn Fn() + Send + Sync>,
        name: String,
        f: Function,
    ) -> mlua::Result<()> {
        let key = lua.create_registry_value(f)?;
        let mut m = self.entries.lock().unwrap();
        let e = m.entry(resource.to_owned()).or_insert_with(|| Entry {
            lua: lua.weak(),
            arm: arm.clone(),
            fns: HashMap::new(),
        });
        if e.fns.len() >= MAX_EXPORTS && !e.fns.contains_key(&name) {
            return Err(mlua::Error::runtime("too many exports"));
        }
        e.fns.insert(name, key);
        Ok(())
    }

    /// The resource whose export call is running `resource` now, if the
    /// innermost call in progress is one into `resource`
    /// (`GetInvokingResource`).
    pub fn invoker(&self, resource: &str) -> Option<String> {
        let calls = self.calls.lock().unwrap();
        calls
            .last()
            .filter(|(callee, _)| callee == resource)
            .map(|(_, caller)| caller.clone())
    }

    /// Calls `resource`'s export `name` with `args`, from `caller`.
    pub fn call(
        &self,
        caller: &str,
        resource: &str,
        name: &str,
        args: Vec<Value>,
    ) -> mlua::Result<Vec<Value>> {
        let (lua, f, arm) = {
            let m = self.entries.lock().unwrap();
            let e = m.get(resource).ok_or_else(|| no_export(resource, name))?;
            let lua = e
                .lua
                .try_upgrade()
                .ok_or_else(|| no_export(resource, name))?;
            let key = e.fns.get(name).ok_or_else(|| no_export(resource, name))?;
            let f: Function = lua.registry_value(key)?;
            (lua, f, e.arm.clone())
        };
        if self.depth.fetch_add(1, Ordering::SeqCst) >= MAX_DEPTH {
            self.depth.fetch_sub(1, Ordering::SeqCst);
            return Err(mlua::Error::runtime("exports call each other too deeply"));
        }
        arm();
        self.calls
            .lock()
            .unwrap()
            .push((resource.to_owned(), caller.to_owned()));
        let r = args
            .iter()
            .map(|v| crate::from_value(&lua, v))
            .collect::<mlua::Result<MultiValue>>()
            .and_then(|a| f.call::<MultiValue>(a))
            .and_then(|out| out.iter().map(|v| crate::to_value(v, 0)).collect());
        self.calls.lock().unwrap().pop();
        self.depth.fetch_sub(1, Ordering::SeqCst);
        r.map_err(|e| mlua::Error::runtime(format!("export {resource}.{name}: {}", message(&e))))
    }
}

/// An error's message without Lua's traceback.
fn message(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => message(cause),
        mlua::Error::RuntimeError(m) => m.lines().next().unwrap_or_default().to_owned(),
        other => other
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

fn no_export(resource: &str, name: &str) -> mlua::Error {
    mlua::Error::runtime(format!("no export {name} in resource {resource}"))
}

const EXPORTS_LUA: &str = r#"
local add, raw_call = ...
local type, setmetatable, error = type, setmetatable, error
-- Failures come back as a message, raised here as a plain string.
local function done(ok, ...)
    if not ok then error(..., 3) end
    return ...
end
local function call(resource, name, ...)
    return done(raw_call(resource, name, ...))
end
local proxies = {}
exports = setmetatable({}, {
    __call = function(_, name, fn)
        if type(name) ~= "string" or type(fn) ~= "function" then
            error("exports(name, function)", 2)
        end
        add(name, fn)
    end,
    __index = function(_, resource)
        local p = proxies[resource]
        if p then return p end
        local fns = {}
        p = setmetatable({}, {
            __index = function(self, name)
                local f = fns[name]
                if not f then
                    -- `exports.res:name(...)` passes the proxy first; drop it.
                    f = function(first, ...)
                        if first == self then
                            return call(resource, name, ...)
                        end
                        return call(resource, name, first, ...)
                    end
                    fns[name] = f
                end
                return f
            end,
        })
        proxies[resource] = p
        return p
    end,
})
"#;

/// Puts `exports` into the Lua of `resource`. `arm` starts its time budget.
pub fn install(
    lua: &Lua,
    resource: &str,
    exports: SharedExports,
    arm: Arc<dyn Fn() + Send + Sync>,
) -> mlua::Result<()> {
    let (res, ex) = (resource.to_owned(), exports.clone());
    let (me, ex2) = (resource.to_owned(), exports.clone());
    lua.globals().set(
        "GetInvokingResource",
        lua.create_function(move |_, ()| Ok(ex2.invoker(&me)))?,
    )?;
    let caller = resource.to_owned();
    let add = lua.create_function(move |lua, (name, f): (String, Function)| {
        if name.is_empty() || name.len() > 64 {
            return Err(mlua::Error::runtime("export names are 1-64 bytes"));
        }
        ex.add(&res, lua, &arm, name, f)
    })?;
    let call = lua.create_function(
        move |lua, (target, name, args): (String, String, MultiValue)| {
            let r = args
                .iter()
                .map(|v| crate::to_value(v, 0))
                .collect::<mlua::Result<Vec<_>>>()
                .and_then(|args| exports.call(&caller, &target, &name, args))
                .and_then(|out| {
                    out.iter()
                        .map(|v| crate::from_value(lua, v))
                        .collect::<mlua::Result<Vec<_>>>()
                });
            let mut values = Vec::new();
            match r {
                Ok(out) => {
                    values.push(mlua::Value::Boolean(true));
                    values.extend(out);
                }
                Err(e) => {
                    values.push(mlua::Value::Boolean(false));
                    values.push(mlua::Value::String(lua.create_string(message(&e))?));
                }
            }
            Ok(MultiValue::from_vec(values))
        },
    )?;
    lua.load(EXPORTS_LUA)
        .set_name("=exports")
        .call::<()>((add, call))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua_with(ex: &SharedExports, name: &str) -> Lua {
        let lua = Lua::new();
        install(&lua, name, ex.clone(), Arc::new(|| {})).unwrap();
        lua
    }

    #[test]
    fn resources_call_each_others_exports() {
        let ex = SharedExports::default();
        let bank = lua_with(&ex, "bank");
        let shop = lua_with(&ex, "shop");
        bank.load(
            r#"
            local balances = { [3] = 100 }
            exports("balance", function(p) return balances[p], "EUR" end)
            exports("pay", function(t) balances[t.to] = (balances[t.to] or 0) + t.amount return balances[t.to] end)
            exports("boom", function() error("broke") end)
            "#,
        )
        .exec()
        .unwrap();
        let (a, cur, b, c): (i64, String, i64, i64) = shop
            .load(
                r#"
                local a, cur = exports.bank:balance(3)
                local b = exports["bank"].pay({ to = 7, amount = 5 })
                local c = exports.bank:pay({ to = 7, amount = 1 })
                return a, cur, b, c
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!((a, cur.as_str(), b, c), (100, "EUR", 5, 6));
        let err = |code: &str| shop.load(code).exec().unwrap_err().to_string();
        assert!(err("exports.bank:boom()").contains("broke"));
        assert!(err("exports.bank:nope()").contains("no export nope in resource bank"));
        assert!(err("exports.gone:x()").contains("no export x in resource gone"));
        assert!(err("exports.bank:balance(function() end)").contains("cannot be sent"));
        assert!(ex.has("bank", "pay"));
        ex.remove("bank");
        assert!(err("exports.bank:balance(3)").contains("no export"));
    }

    #[test]
    fn the_callee_knows_who_called() {
        let ex = SharedExports::default();
        let bank = lua_with(&ex, "bank");
        let shop = lua_with(&ex, "shop");
        let audit = lua_with(&ex, "audit");
        audit
            .load(r#"exports("who", function() return GetInvokingResource() end)"#)
            .exec()
            .unwrap();
        bank.load(
            r#"
            exports("who", function() return GetInvokingResource() end)
            exports("nested", function()
                local inner = exports.audit:who()
                return inner, GetInvokingResource()
            end)
            "#,
        )
        .exec()
        .unwrap();
        let (direct, inner, after, outside): (String, String, String, Option<String>) = shop
            .load(
                r#"local d = exports.bank:who()
                   local i, a = exports.bank:nested()
                   return d, i, a, GetInvokingResource()"#,
            )
            .eval()
            .unwrap();
        assert_eq!(
            (direct.as_str(), inner.as_str(), after.as_str()),
            ("shop", "bank", "shop")
        );
        assert_eq!(outside, None);
        assert_eq!(ex.invoker("bank"), None);
    }

    #[test]
    fn exports_calling_back_are_cut_off() {
        let ex = SharedExports::default();
        let a = lua_with(&ex, "a");
        let b = lua_with(&ex, "b");
        a.load(r#"exports("ping", function(n) return exports.b:pong(n + 1) end)"#)
            .exec()
            .unwrap();
        b.load(r#"exports("pong", function(n) if n >= 6 then return n end return exports.a:ping(n + 1) end)"#)
            .exec()
            .unwrap();
        assert_eq!(a.load("return exports.b:pong(0)").eval::<i64>().unwrap(), 6);
        let e = a.load(r#"exports("loop", function() return exports.a:loop() end) return exports.a:loop()"#)
            .exec()
            .unwrap_err()
            .to_string();
        assert!(e.contains("too deeply"), "{e}");
    }
}
