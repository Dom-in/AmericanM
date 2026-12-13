//! Globals FiveM resources take for granted, for both sides: the `json`
//! library, the `Citizen` table, `IsDuplicityVersion`, `GetHashKey`,
//! `GetModelKey` and the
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

/// FiveM's vector types, as tables with x, y, z and w fields and shared
/// metatables: `vector2`, `vector3`, `vector4` (and `vec2`..`vec4`, `vec`),
/// arithmetic with vectors of the same size and with numbers, `==`, `#v`
/// for the length, swizzles (`v.xy`, `v.zyx`), `tostring`, `norm(v)`, and
/// `type(v)` giving `"vector3"` and so on.
const VECTORS_LUA: &str = r##"
local raw_type, sqrt, select, error, setmetatable, getmetatable =
    type, math.sqrt, select, error, setmetatable, getmetatable
local tostring, concat = tostring, table.concat
local AXES = { "x", "y", "z", "w" }
local SLOT = { x = 1, y = 2, z = 3, w = 4 }
local meta, size = {}, {}

local function new(n, c)
    local v = { x = c[1] + 0.0, y = c[2] + 0.0 }
    if n >= 3 then v.z = c[3] + 0.0 end
    if n == 4 then v.w = c[4] + 0.0 end
    return setmetatable(v, meta[n])
end

local function parts(v)
    local n = size[getmetatable(v)]
    if n == 2 then return n, { v.x, v.y } end
    if n == 3 then return n, { v.x, v.y, v.z } end
    return n, { v.x, v.y, v.z, v.w }
end

local function is_vector(v)
    return raw_type(v) == "table" and size[getmetatable(v)] ~= nil
end

-- Numbers and vectors flattened into one list of numbers.
local function collect(name, ...)
    local c = {}
    for i = 1, select("#", ...) do
        local a = select(i, ...)
        if raw_type(a) == "number" then
            c[#c + 1] = a
        elseif is_vector(a) then
            local _, p = parts(a)
            for _, x in ipairs(p) do c[#c + 1] = x end
        else
            error(name .. ": argument " .. i .. " is a " .. raw_type(a) .. ", not a number or vector", 3)
        end
    end
    return c
end

local function maker(n)
    local name = "vector" .. n
    return function(...)
        local c = collect(name, ...)
        if #c == 1 then
            for i = 2, n do c[i] = c[1] end
        elseif #c < n then
            error(name .. ": needs " .. n .. " numbers, got " .. #c, 2)
        end
        return new(n, c)
    end
end

-- a op b for two vectors of one size, or a vector and a number (either side).
local function binary(op, symbol)
    return function(a, b)
        local va, vb = is_vector(a), is_vector(b)
        local n, pa, pb
        if va and vb then
            local na, nb
            na, pa = parts(a)
            nb, pb = parts(b)
            if na ~= nb then
                error("cannot use " .. symbol .. " on a vector" .. na .. " and a vector" .. nb, 2)
            end
            n = na
        elseif va and raw_type(b) == "number" then
            n, pa = parts(a)
            pb = { b, b, b, b }
        elseif vb and raw_type(a) == "number" then
            n, pb = parts(b)
            pa = { a, a, a, a }
        else
            error("cannot use " .. symbol .. " on a " .. raw_type(a) .. " and a " .. raw_type(b), 2)
        end
        local c = {}
        for i = 1, n do c[i] = op(pa[i], pb[i]) end
        return new(n, c)
    end
end

local function length(v)
    local _, p = parts(v)
    local s = 0
    for _, x in ipairs(p) do s = s + x * x end
    return sqrt(s)
end

for n = 2, 4 do
    local m = { __name = "vector" .. n }
    m.__index = function(v, k)
        if raw_type(k) == "number" then
            local axis = AXES[k]
            return axis and k <= n and rawget(v, axis) or nil
        end
        if raw_type(k) ~= "string" or #k < 2 or #k > 4 then return nil end
        local c = {}
        for i = 1, #k do
            local slot = SLOT[k:sub(i, i)]
            if not slot or slot > n then return nil end
            c[i] = rawget(v, AXES[slot])
        end
        return new(#k, c)
    end
    m.__newindex = function(_, k)
        error("vector" .. n .. " has no field " .. tostring(k), 2)
    end
    m.__add = binary(function(a, b) return a + b end, "+")
    m.__sub = binary(function(a, b) return a - b end, "-")
    m.__mul = binary(function(a, b) return a * b end, "*")
    m.__div = binary(function(a, b) return a / b end, "/")
    m.__unm = function(v)
        local k, p = parts(v)
        for i = 1, k do p[i] = -p[i] end
        return new(k, p)
    end
    m.__eq = function(a, b)
        local na, pa = parts(a)
        local nb, pb = parts(b)
        if na ~= nb then return false end
        for i = 1, na do
            if pa[i] ~= pb[i] then return false end
        end
        return true
    end
    m.__len = length
    m.__tostring = function(v)
        local k, p = parts(v)
        local s = {}
        for i = 1, k do s[i] = tostring(p[i]) end
        return "vector" .. k .. "(" .. concat(s, ", ") .. ")"
    end
    m.__concat = function(a, b) return tostring(a) .. tostring(b) end
    meta[n], size[m] = m, n
end

vector2, vector3, vector4 = maker(2), maker(3), maker(4)
vec2, vec3, vec4 = vector2, vector3, vector4
function vec(...)
    local c = collect("vec", ...)
    if #c < 2 or #c > 4 then error("vec: needs 2 to 4 numbers, got " .. #c, 2) end
    return new(#c, c)
end
function norm(v)
    if not is_vector(v) then error("norm: not a vector", 2) end
    local l = length(v)
    if l == 0 then return v end
    return v / l
end
-- `table.unpack(v)` gives a vector's numbers.
local raw_unpack = table.unpack
table.unpack = function(t, i, j)
    if is_vector(t) then
        local n, p = parts(t)
        return raw_unpack(p, i or 1, j or n)
    end
    return raw_unpack(t, i, j)
end
function type(v)
    local t = raw_type(v)
    if t == "table" then
        local n = size[getmetatable(v)]
        if n then return "vector" .. n end
    end
    return t
end
-- For the host: functions that gave x, y, z give a vector3 instead (0, 0, 0
-- for nothing, as FiveM).
local function as_vector3(f)
    return function(...)
        local x, y, z = f(...)
        if is_vector(x) then return x end
        if x == nil then return new(3, { 0.0, 0.0, 0.0 }) end
        return new(3, { x, y, z })
    end
end
return as_vector3
"##;

/// Defines the vector globals (once per state) and gives the wrapper that
/// turns a function's x, y, z into a `vector3`.
fn vectors(lua: &Lua) -> mlua::Result<mlua::Function> {
    const KEY: &str = "americanm.as_vector3";
    if let Some(f) = lua.named_registry_value::<Option<mlua::Function>>(KEY)? {
        return Ok(f);
    }
    let f: mlua::Function = lua.load(VECTORS_LUA).set_name("=vectors").call(())?;
    lua.set_named_registry_value(KEY, f.clone())?;
    Ok(f)
}

/// Makes the global functions `names` (each giving x, y, z) give a
/// `vector3` instead, as FiveM's do. Names not defined are left out.
pub fn coords_as_vectors(lua: &Lua, names: &[&str]) -> mlua::Result<()> {
    let wrap = vectors(lua)?;
    let g = lua.globals();
    for name in names {
        if let mlua::Value::Function(f) = g.get::<mlua::Value>(*name)? {
            g.set(*name, wrap.call::<mlua::Function>(f)?)?;
        }
    }
    Ok(())
}

/// Most names one Lua state remembers from `GetHashKey`; later ones are
/// hashed but not remembered.
const HASHED_NAMES_MAX: usize = 1 << 16;

/// The names a Lua state gave `GetHashKey`, as joaat -> model key.
///
/// `GetHashKey` is joaat, which the game uses for weather, UI apps and
/// more, but its models are keyed by [`am_protocol::model_key`]. FiveM
/// scripts still write `CreateVehicle(GetHashKey("sultan"), ...)`, so the
/// model functions turn a hash `GetHashKey` gave into that name's model
/// key. No list of the game's model names is needed.
#[derive(Default)]
pub(crate) struct HashedNames(std::collections::HashMap<u32, u32>);

impl HashedNames {
    fn remember(&mut self, hash: u32, name: &str) {
        if self.0.len() < HASHED_NAMES_MAX || self.0.contains_key(&hash) {
            self.0.insert(hash, am_protocol::model_key(name));
        }
    }
}

/// `hash` as a model: the model key of the name `GetHashKey` hashed to it
/// in `lua`, else `hash` itself (a model key already).
pub(crate) fn model_hash(lua: &Lua, hash: u32) -> u32 {
    lua.app_data_ref::<HashedNames>()
        .and_then(|n| n.0.get(&hash).copied())
        .unwrap_or(hash)
}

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
    lua.set_app_data(HashedNames::default());
    g.set(
        "GetHashKey",
        lua.create_function(|lua, name: String| {
            let hash = am_protocol::joaat(&name);
            if let Some(mut names) = lua.app_data_mut::<HashedNames>() {
                names.remember(hash, &name);
            }
            Ok(hash as i32)
        })?,
    )?;
    g.set(
        "GetModelKey",
        lua.create_function(|_, name: String| Ok(am_protocol::model_key(&name) as i32))?,
    )?;
    vectors(lua)?;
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
    fn vectors_work_as_in_fivem() {
        let l = lua(true);
        let eval = |code: &str| -> String { l.load(code).eval::<String>().unwrap() };
        assert_eq!(
            eval("return tostring(vector3(1, 2, 3))"),
            "vector3(1.0, 2.0, 3.0)"
        );
        assert_eq!(
            eval("return tostring(vector3(1, 2, 3) + vector3(1, 1, 1) * 2 - 1)"),
            "vector3(2.0, 3.0, 4.0)"
        );
        assert_eq!(
            eval("return tostring(-vec(1, 2) / 2)"),
            "vector2(-0.5, -1.0)"
        );
        assert_eq!(
            eval("return tostring(2 * vector2(1, 2))"),
            "vector2(2.0, 4.0)"
        );
        assert_eq!(eval("return tostring(#vector3(3, 4, 0))"), "5.0");
        assert_eq!(
            eval("return tostring(vector3(1, 2, 3).zyx)"),
            "vector3(3.0, 2.0, 1.0)"
        );
        assert_eq!(
            eval("return tostring(vector4(vector3(1, 2, 3), 4).xy)"),
            "vector2(1.0, 2.0)"
        );
        assert_eq!(
            eval("return tostring(vector3(7))"),
            "vector3(7.0, 7.0, 7.0)"
        );
        assert_eq!(
            eval("return tostring(norm(vector2(0, 5)))"),
            "vector2(0.0, 1.0)"
        );
        assert_eq!(
            eval("return type(vector3(1, 2, 3)) .. type(vec(1, 2, 3, 4)) .. type({})"),
            "vector3vector4table"
        );
        assert_eq!(
            eval("local v = vector3(1, 2, 3) return v.x .. v[3] .. tostring(v.q)"),
            "1.03.0nil"
        );
        assert_eq!(
            eval(
                "return tostring(vector3(1, 2, 3) == vector3(1, 2, 3)) .. tostring(vector2(1, 2) == vector3(1, 2, 0))"
            ),
            "truefalse"
        );
        assert_eq!(
            eval("local x, y, z = table.unpack(vector3(1, 2, 3)) return x + y + z .. ''"),
            "6.0"
        );
        assert_eq!(
            eval("return 'at ' .. vector2(1, 2)"),
            "at vector2(1.0, 2.0)"
        );
        assert_eq!(
            eval("return json.encode(vector3(1, 2, 3))"),
            r#"{"x":1,"y":2,"z":3}"#
        );
        let err = |code: &str| l.load(code).exec().unwrap_err().to_string();
        assert!(err("return vector3(1, 2)").contains("needs 3 numbers"));
        assert!(err("return vector3(1, 2, 3) + vector2(1, 2)").contains("vector3 and a vector2"));
        assert!(err("return vector3('a', 2, 3)").contains("not a number or vector"));
        assert!(err("local v = vector3(1, 2, 3) v.q = 1").contains("no field"));
    }

    #[test]
    fn host_coordinates_become_vectors() {
        let l = lua(true);
        l.load("function Pos(id) if id == 1 then return 1.5, 2, 3 end end function Name() return 'x' end")
            .exec()
            .unwrap();
        coords_as_vectors(&l, &["Pos", "Missing"]).unwrap();
        coords_as_vectors(&l, &["Pos"]).unwrap();
        let (a, b): (String, String) = l
            .load("return tostring(Pos(1)), tostring(Pos(2))")
            .eval()
            .unwrap();
        assert_eq!(a, "vector3(1.5, 2.0, 3.0)");
        assert_eq!(b, "vector3(0.0, 0.0, 0.0)");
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
