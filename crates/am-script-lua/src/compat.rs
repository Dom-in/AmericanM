//! Globals FiveM resources take for granted, for both sides: the `json`
//! library, the `Citizen` table, `IsDuplicityVersion`, `GetHashKey` and the
//! older or bandwidth-limited event names.

use mlua::{Lua, Table};

/// Nesting `json.encode` and `json.decode` accept.
const JSON_DEPTH: usize = 32;

/// Lua to JSON as FiveM's `json.encode`: a table with keys exactly 1..n is
/// an array, an empty table `[]`, any other table an object (number keys
/// become strings). Whole numbers are written without a fraction.
pub fn lua_to_json(v: &mlua::Value, depth: usize) -> mlua::Result<serde_json::Value> {
    use serde_json::Value as J;
    if depth > JSON_DEPTH {
        return Err(mlua::Error::runtime("json.encode: nested too deep"));
    }
    Ok(match v {
        mlua::Value::Nil => J::Null,
        mlua::Value::Boolean(b) => J::Bool(*b),
        mlua::Value::Integer(i) => J::from(*i),
        mlua::Value::Number(n) => {
            if !n.is_finite() {
                return Err(mlua::Error::runtime("json.encode: numbers must be finite"));
            }
            if n.fract() == 0.0 && n.abs() < 9.0e15 {
                J::from(*n as i64)
            } else {
                serde_json::Number::from_f64(*n).map_or(J::Null, J::Number)
            }
        }
        mlua::Value::String(s) => J::String(s.to_string_lossy()),
        mlua::Value::Table(t) => {
            let n = t.raw_len();
            let pairs: Vec<(mlua::Value, mlua::Value)> =
                t.clone().pairs().collect::<mlua::Result<_>>()?;
            if pairs.is_empty() {
                J::Array(Vec::new())
            } else if n > 0 && pairs.len() == n {
                let mut arr = Vec::with_capacity(n);
                for i in 1..=n {
                    arr.push(lua_to_json(&t.raw_get(i)?, depth + 1)?);
                }
                J::Array(arr)
            } else {
                let mut obj = serde_json::Map::new();
                for (k, val) in pairs {
                    let key = match k {
                        mlua::Value::String(s) => s.to_string_lossy(),
                        mlua::Value::Integer(i) => i.to_string(),
                        mlua::Value::Number(n) => n.to_string(),
                        other => {
                            return Err(mlua::Error::runtime(format!(
                                "json.encode: keys must be strings or numbers, not {}",
                                other.type_name()
                            )));
                        }
                    };
                    obj.insert(key, lua_to_json(&val, depth + 1)?);
                }
                J::Object(obj)
            }
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "json.encode: a {} cannot be encoded",
                other.type_name()
            )));
        }
    })
}

/// JSON to Lua as FiveM's `json.decode`: arrays become lists (1..n),
/// objects tables, null nil.
pub fn json_to_lua(lua: &Lua, v: &serde_json::Value, depth: usize) -> mlua::Result<mlua::Value> {
    use serde_json::Value as J;
    if depth > JSON_DEPTH {
        return Err(mlua::Error::runtime("json.decode: nested too deep"));
    }
    Ok(match v {
        J::Null => mlua::Value::Nil,
        J::Bool(b) => mlua::Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => mlua::Value::Integer(i),
            None => mlua::Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => mlua::Value::String(lua.create_string(s)?),
        J::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, json_to_lua(lua, x, depth + 1)?)?;
            }
            mlua::Value::Table(t)
        }
        J::Object(o) => {
            let t = lua.create_table_with_capacity(0, o.len())?;
            for (k, x) in o {
                t.raw_set(k.as_str(), json_to_lua(lua, x, depth + 1)?)?;
            }
            mlua::Value::Table(t)
        }
    })
}

/// FiveM's names that are only other names for ours; looked up when
/// called, so the order of installing doesn't matter.
const ALIASES_LUA: &str = r#"
local server = ...
Citizen = {
    CreateThread = function(...) return CreateThread(...) end,
    CreateThreadNow = function(...) return CreateThread(...) end,
    Wait = function(...) return Wait(...) end,
    SetTimeout = function(...) return SetTimeout(...) end,
    Trace = function(text) print((tostring(text):gsub("\n$", ""))) end,
}

-- Promises: `promise.new()`, `p:resolve(v)`, `p:reject(e)`,
-- `p:next(onOk, onErr)` and, inside a thread, `Citizen.Await(p)`.
do
    local Promise = {}
    Promise.__index = Promise
    local function new()
        return setmetatable({ state = "pending", waiting = {} }, Promise)
    end
    local function is_promise(v)
        return getmetatable(v) == Promise
    end
    local function settle(p, state, value)
        if p.state ~= "pending" then return end
        if state == "fulfilled" and is_promise(value) then
            value:next(function(v) settle(p, "fulfilled", v) end,
                       function(e) settle(p, "rejected", e) end)
            return
        end
        p.state, p.value = state, value
        local waiting = p.waiting
        p.waiting = nil
        for _, w in ipairs(waiting) do w() end
    end
    function Promise:resolve(v) settle(self, "fulfilled", v) end
    function Promise:reject(e) settle(self, "rejected", e) end
    function Promise:next(on_ok, on_err)
        local out = new()
        local function run()
            local f = self.state == "fulfilled" and on_ok or on_err
            if type(f) ~= "function" then
                settle(out, self.state, self.value)
                return
            end
            local ok, v = pcall(f, self.value)
            settle(out, ok and "fulfilled" or "rejected", v)
        end
        if self.state == "pending" then
            table.insert(self.waiting, run)
        else
            run()
        end
        return out
    end
    promise = {
        new = new,
        resolve = function(v) local p = new() p:resolve(v) return p end,
        reject = function(e) local p = new() p:reject(e) return p end,
        all = function(list)
            local out, left, values = new(), #list, {}
            if left == 0 then out:resolve(values) end
            for i, p in ipairs(list) do
                p:next(function(v)
                    values[i] = v
                    left = left - 1
                    if left == 0 then out:resolve(values) end
                end, function(e) out:reject(e) end)
            end
            return out
        end,
    }
    function Citizen.Await(p)
        if not is_promise(p) then return p end
        if p.state == "pending" and not coroutine.isyieldable() then
            error("Citizen.Await of a pending promise is only allowed inside CreateThread", 2)
        end
        while p.state == "pending" do Wait(0) end
        if p.state == "rejected" then error(p.value, 2) end
        return p.value
    end
    Await = Citizen.Await
end
function IsDuplicityVersion() return server end
if server then
    -- The old name.
    function RegisterServerEvent(...) return RegisterNetEvent(...) end
    -- Sent at once: the bandwidth limit (bytes a second) is not needed.
    function TriggerLatentClientEvent(name, target, _bps, ...)
        return TriggerClientEvent(name, target, ...)
    end
else
    function TriggerLatentServerEvent(name, _bps, ...)
        return TriggerServerEvent(name, ...)
    end
end
"#;

/// Puts the FiveM compatibility globals into `lua`; `server` for the
/// server's side.
pub fn install(lua: &Lua, server: bool) -> mlua::Result<()> {
    let g = lua.globals();
    let json: Table = lua.create_table()?;
    json.set(
        "encode",
        lua.create_function(|_, (v, opts): (mlua::Value, Option<Table>)| {
            let j = lua_to_json(&v, 0)?;
            let indent = match opts {
                Some(o) => o.get::<Option<bool>>("indent")?.unwrap_or(false),
                None => false,
            };
            let text = if indent {
                serde_json::to_string_pretty(&j)
            } else {
                serde_json::to_string(&j)
            };
            text.map_err(|e| mlua::Error::runtime(format!("json.encode: {e}")))
        })?,
    )?;
    json.set(
        "decode",
        lua.create_function(|lua, text: mlua::String| {
            let v: serde_json::Value = serde_json::from_slice(&text.as_bytes())
                .map_err(|e| mlua::Error::runtime(format!("json.decode: {e}")))?;
            json_to_lua(lua, &v, 0)
        })?,
    )?;
    g.set("json", json)?;
    g.set(
        "GetHashKey",
        lua.create_function(|_, name: String| Ok(am_protocol::joaat(&name) as i32))?,
    )?;
    lua.load(ALIASES_LUA).set_name("=compat").call::<()>(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua(server: bool) -> Lua {
        let lua = Lua::new();
        install(&lua, server).unwrap();
        lua
    }

    #[test]
    fn json_round_trips_like_fivem() {
        let l = lua(true);
        let s: String = l
            .load(r#"return json.encode({ name = "Lucia", list = { 1, 2.5, 3.0 }, empty = {}, ok = true })"#)
            .eval()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "name": "Lucia", "list": [1, 2.5, 3], "empty": [], "ok": true })
        );
        let (name, second, missing, n): (String, f64, Option<i64>, i64) = l
            .load(
                r#"local t = json.decode('{"name":"Jason","list":[1,2.5,null],"n":7}')
                   return t.name, t.list[2], t.list[3], t.n"#,
            )
            .eval()
            .unwrap();
        assert_eq!((name.as_str(), second, missing, n), ("Jason", 2.5, None, 7));
        let pretty: String = l
            .load(r#"return json.encode({ a = 1 }, { indent = true })"#)
            .eval()
            .unwrap();
        assert!(pretty.contains('\n'));
        let err = |code: &str| l.load(code).exec().unwrap_err().to_string();
        assert!(err("json.encode({ f = print })").contains("cannot be encoded"));
        assert!(err("json.encode(0/0)").contains("finite"));
        assert!(err("json.decode('{bad')").contains("json.decode"));
    }

    #[test]
    fn citizen_and_side_names() {
        let s = lua(true);
        s.load(
            r#"
            CreateThread = function(f) return "thread" end
            RegisterNetEvent = function(n) return "net " .. n end
            TriggerClientEvent = function(n, t, a) return n .. t .. a end
            "#,
        )
        .exec()
        .unwrap();
        let (dup, thread, reg, latent, hash, upper): (bool, String, String, String, i64, i64) = s
            .load(
                r#"return IsDuplicityVersion(), Citizen.CreateThread(print), RegisterServerEvent("x"),
                          TriggerLatentClientEvent("e", 1, 5000, "!"), GetHashKey("adder"), GetHashKey("ADDER")"#,
            )
            .eval()
            .unwrap();
        assert_eq!(
            (dup, thread.as_str(), reg.as_str(), latent.as_str()),
            (true, "thread", "net x", "e1!")
        );
        assert_eq!(hash, -1216765807);
        assert_eq!(hash, upper);
        let c = lua(false);
        let (dup, has_reg): (bool, bool) = c
            .load("return IsDuplicityVersion(), RegisterServerEvent ~= nil")
            .eval()
            .unwrap();
        assert_eq!((dup, has_reg), (false, false));
    }
}
