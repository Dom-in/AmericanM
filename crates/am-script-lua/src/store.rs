//! ConVars and state bags: server-wide values every resource shares.
//!
//! * A ConVar is a named string setting (`set name value` in the console
//!   or `[convars]` in `server.toml`). Replicated ones (`setr`,
//!   `[replicated_convars]`) are also sent to every client.
//! * A state bag is a named set of keys and [`Value`]s: `global`
//!   (`GlobalState`) and one per player, `player:<id>` (`Player(id).state`).
//!   The server owns them; clients get every change and may only read.
//!
//! Script writes land here at once (a script reads back what it wrote)
//! and queue a [`Change`] for the host to send out and hand to change
//! handlers.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use am_protocol::{Value, limits};

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// A replicated ConVar was set: clients need the new list.
    Convars,
    /// A state bag key was set (`Value::Nil`: removed).
    Bag {
        bag: String,
        key: String,
        value: Value,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Convar {
    value: String,
    replicated: bool,
}

#[derive(Debug, Default)]
pub struct Store {
    convars: BTreeMap<String, Convar>,
    bags: BTreeMap<String, BTreeMap<String, Value>>,
    changes: Vec<Change>,
}

pub type SharedStore = Arc<Mutex<Store>>;

impl Store {
    /// Sets a ConVar (`replicated`: clients see it too).
    pub fn set_convar(&mut self, name: &str, value: &str, replicated: bool) -> Result<(), String> {
        am_protocol::valid_key(name).map_err(|e| format!("bad ConVar name {name:?}: {e}"))?;
        if value.len() > limits::CONVAR_VALUE_MAX {
            return Err(format!("ConVar {name} value too long"));
        }
        let new = Convar {
            value: value.to_owned(),
            replicated,
        };
        let old = self.convars.insert(name.to_owned(), new);
        if (replicated || old.as_ref().is_some_and(|o| o.replicated))
            && old.is_none_or(|o| o.value != value || o.replicated != replicated)
        {
            self.changes.push(Change::Convars);
        }
        Ok(())
    }

    /// A client's copy: the replicated ConVars the server sent, all of
    /// them (invalid ones skipped).
    pub fn replace_convars(&mut self, list: &[(String, String)]) {
        self.convars.clear();
        for (name, value) in list {
            let _ = self.set_convar(name, value, true);
        }
        self.changes.retain(|c| *c != Change::Convars);
    }

    pub fn convar(&self, name: &str) -> Option<&str> {
        self.convars.get(name).map(|c| c.value.as_str())
    }

    /// Every ConVar: name, value, replicated.
    pub fn convars(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.convars
            .iter()
            .map(|(n, c)| (n.as_str(), c.value.as_str(), c.replicated))
    }

    /// The replicated ConVars, for clients.
    pub fn replicated(&self) -> Vec<(String, String)> {
        self.convars
            .iter()
            .filter(|(_, c)| c.replicated)
            .map(|(n, c)| (n.clone(), c.value.clone()))
            .collect()
    }

    /// Sets a state bag key; `Value::Nil` removes it.
    pub fn set(&mut self, bag: &str, key: &str, value: Value) -> Result<(), String> {
        am_protocol::valid_bag(bag).map_err(|e| format!("{bag:?}: {e}"))?;
        am_protocol::valid_key(key).map_err(|e| format!("bad state key {key:?}: {e}"))?;
        if am_protocol::value::encode_list(std::slice::from_ref(&value)).len()
            > limits::STATE_VALUE_MAX
        {
            return Err(format!("state {key} too large"));
        }
        let entries = self.bags.entry(bag.to_owned()).or_default();
        let changed = if value == Value::Nil {
            entries.remove(key).is_some()
        } else {
            entries.insert(key.to_owned(), value.clone()).as_ref() != Some(&value)
        };
        if entries.is_empty() {
            self.bags.remove(bag);
        }
        if changed {
            self.changes.push(Change::Bag {
                bag: bag.to_owned(),
                key: key.to_owned(),
                value,
            });
        }
        Ok(())
    }

    pub fn get(&self, bag: &str, key: &str) -> Option<&Value> {
        self.bags.get(bag)?.get(key)
    }

    /// Forgets a bag without telling anyone (a player who left: clients
    /// drop theirs when they hear of it).
    pub fn drop_bag(&mut self, bag: &str) {
        self.bags.remove(bag);
        self.changes
            .retain(|c| !matches!(c, Change::Bag { bag: b, .. } if b == bag));
    }

    /// Removes every key of a bag, telling everyone (a deleted entity: its
    /// id may be given to a new one).
    pub fn clear_bag(&mut self, bag: &str) {
        let keys: Vec<String> = self
            .bags
            .get(bag)
            .map(|kv| kv.keys().cloned().collect())
            .unwrap_or_default();
        for k in keys {
            let _ = self.set(bag, &k, Value::Nil);
        }
    }

    /// Every bag key and value, for a client that just joined.
    pub fn snapshot(&self) -> Vec<(String, String, Value)> {
        self.bags
            .iter()
            .flat_map(|(b, kv)| {
                kv.iter()
                    .map(move |(k, v)| (b.clone(), k.clone(), v.clone()))
            })
            .collect()
    }

    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }
}

const STATE_LUA: &str = r#"
local get, set, writable = ...
local floor, type, tonumber, error, setmetatable = math.floor, type, tonumber, error, setmetatable
local function bag(name)
    local methods = {
        set = function(_, key, value)
            if not writable then
                error("state bags are read-only here: the server sets them", 2)
            end
            set(name, key, value)
        end,
    }
    return setmetatable({}, {
        __index = function(_, key)
            if methods[key] then
                return methods[key]
            end
            return get(name, key)
        end,
        __newindex = function(_, key, value)
            methods.set(nil, key, value)
        end,
    })
end
GlobalState = bag("global")
function Player(id)
    id = tonumber(id)
    if not id or id < 1 or id ~= floor(id) then
        error("Player needs a player id", 2)
    end
    return { state = bag("player:" .. floor(id)) }
end
function Entity(id)
    id = tonumber(id)
    if not id or id < 1 or id > 65535 or id ~= floor(id) then
        error("Entity needs an entity id", 2)
    end
    return { state = bag("entity:" .. floor(id)) }
end
local handlers, last = {}, 0
function AddStateBagChangeHandler(key, bagName, fn)
    if type(fn) ~= "function" then
        error("AddStateBagChangeHandler needs a function", 2)
    end
    last = last + 1
    handlers[last] = { key, bagName, fn }
    return last
end
function RemoveStateBagChangeHandler(id)
    handlers[id] = nil
end
-- The host calls this for every change.
return function(bagName, key, value)
    for i = 1, last do
        local h = handlers[i]
        if h and (h[1] == nil or h[1] == key) and (h[2] == nil or h[2] == bagName) then
            h[3](bagName, key, value, 0, true)
        end
    end
end
"#;

/// Puts `GlobalState`, `Player(id).state`, the state bag change handlers
/// and the ConVar reads (`GetConvar`, `GetConvarInt`) into `lua`; with
/// `writable` (the server) also the bag writes, `SetConvar` and
/// `SetConvarReplicated`. Returns the function [`notify`] calls.
pub fn install(
    lua: &mlua::Lua,
    store: SharedStore,
    writable: bool,
) -> mlua::Result<mlua::RegistryKey> {
    let g = lua.globals();
    let s = store.clone();
    let get = lua.create_function(move |lua, (bag, key): (String, String)| {
        let v = s.lock().unwrap().get(&bag, &key).cloned();
        v.map_or(Ok(mlua::Value::Nil), |v| crate::from_value(lua, &v))
    })?;
    let s = store.clone();
    let set = lua.create_function(move |_, (bag, key, value): (String, String, mlua::Value)| {
        let v = crate::to_value(&value, 0)?;
        s.lock()
            .unwrap()
            .set(&bag, &key, v)
            .map_err(mlua::Error::RuntimeError)
    })?;
    let notify: mlua::Function = lua
        .load(STATE_LUA)
        .set_name("=state")
        .call((get, set, writable))?;

    let s = store.clone();
    g.set(
        "GetConvar",
        lua.create_function(move |_, (name, default): (String, Option<String>)| {
            Ok(s.lock()
                .unwrap()
                .convar(&name)
                .map_or_else(|| default.unwrap_or_default(), str::to_owned))
        })?,
    )?;
    let s = store.clone();
    g.set(
        "GetConvarInt",
        lua.create_function(move |_, (name, default): (String, Option<i64>)| {
            let v = s
                .lock()
                .unwrap()
                .convar(&name)
                .and_then(|v| v.trim().parse().ok());
            Ok(v.or(default).unwrap_or(0))
        })?,
    )?;
    let s = store.clone();
    g.set(
        "GetConvarFloat",
        lua.create_function(move |_, (name, default): (String, Option<f64>)| {
            let v = s
                .lock()
                .unwrap()
                .convar(&name)
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|f| f.is_finite());
            Ok(v.or(default).unwrap_or(0.0))
        })?,
    )?;
    let s = store.clone();
    g.set(
        "GetConvarBool",
        lua.create_function(move |_, (name, default): (String, Option<bool>)| {
            let v = s.lock().unwrap().convar(&name).and_then(convar_bool);
            Ok(v.or(default).unwrap_or(false))
        })?,
    )?;
    if writable {
        for (fname, replicated) in [("SetConvar", false), ("SetConvarReplicated", true)] {
            let s = store.clone();
            g.set(
                fname,
                lua.create_function(move |_, (name, value): (String, mlua::Value)| {
                    let value = match value {
                        mlua::Value::String(v) => v.to_string_lossy(),
                        mlua::Value::Integer(i) => i.to_string(),
                        mlua::Value::Number(n) => n.to_string(),
                        mlua::Value::Boolean(b) => b.to_string(),
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "a ConVar is text, not {}",
                                other.type_name()
                            )));
                        }
                    };
                    s.lock()
                        .unwrap()
                        .set_convar(&name, &value, replicated)
                        .map_err(mlua::Error::RuntimeError)
                })?,
            )?;
        }
    }
    lua.create_registry_value(notify)
}

/// A ConVar read as a switch: `true`/`1`/`yes`/`on` or
/// `false`/`0`/`no`/`off` (any case); anything else is no answer.
fn convar_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Runs the state bag change handlers `install` set up for one change.
pub fn notify(
    lua: &mlua::Lua,
    handlers: &mlua::RegistryKey,
    bag: &str,
    key: &str,
    value: &Value,
) -> mlua::Result<()> {
    let f: mlua::Function = lua.registry_value(handlers)?;
    f.call::<()>((bag, key, crate::from_value(lua, value)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convars_replicate_only_when_asked() {
        let mut s = Store::default();
        s.set_convar("sv_hostname", "Mine", false).unwrap();
        assert!(s.take_changes().is_empty());
        s.set_convar("game_mode", "race", true).unwrap();
        s.set_convar("game_mode", "race", true).unwrap();
        assert_eq!(s.take_changes(), [Change::Convars]);
        assert_eq!(s.replicated(), [("game_mode".into(), "race".into())]);
        // Made server-only again: clients must lose it.
        s.set_convar("game_mode", "race", false).unwrap();
        assert_eq!(s.take_changes(), [Change::Convars]);
        assert!(s.replicated().is_empty());
        assert_eq!(s.convar("sv_hostname"), Some("Mine"));
        assert!(s.set_convar("bad name", "x", false).is_err());
    }

    #[test]
    fn convars_read_as_floats_and_switches() {
        let store = SharedStore::default();
        {
            let mut s = store.lock().unwrap();
            s.set_convar("rate", " 1.5 ", false).unwrap();
            s.set_convar("big", "inf", false).unwrap();
            s.set_convar("pvp", "TRUE", false).unwrap();
            s.set_convar("debug", "0", false).unwrap();
            s.set_convar("odd", "maybe", false).unwrap();
        }
        let lua = mlua::Lua::new();
        install(&lua, store, true).unwrap();
        let v: (f64, f64, f64, f64, bool, bool, bool, bool, bool) = lua
            .load(
                r#"return GetConvarFloat("rate"), GetConvarFloat("big", 2.5), GetConvarFloat("none"),
                          GetConvarFloat("pvp", -1), GetConvarBool("pvp"), GetConvarBool("debug", true),
                          GetConvarBool("odd", true), GetConvarBool("none"), GetConvarBool("none", true)"#,
            )
            .eval()
            .unwrap();
        assert_eq!(v, (1.5, 2.5, 0.0, -1.0, true, false, true, false, true));
    }

    #[test]
    fn entity_bags_are_cleared_for_everyone() {
        let mut s = Store::default();
        s.set("entity:7", "fuel", Value::Int(50)).unwrap();
        s.set("entity:7", "plate", Value::Str("AM 1".into()))
            .unwrap();
        for bad in ["entity:0", "entity:65536", "entity:+7", "entity:x", "car:7"] {
            assert!(s.set(bad, "x", Value::Int(1)).is_err(), "{bad}");
        }
        s.take_changes();
        s.clear_bag("entity:7");
        let changes = s.take_changes();
        assert_eq!(changes.len(), 2);
        assert!(
            changes.iter().all(
                |c| matches!(c, Change::Bag { bag, value: Value::Nil, .. } if bag == "entity:7")
            )
        );
        assert!(s.snapshot().is_empty());
    }

    #[test]
    fn bags_record_real_changes() {
        let mut s = Store::default();
        s.set("global", "round", Value::Int(1)).unwrap();
        s.set("global", "round", Value::Int(1)).unwrap();
        s.set("player:3", "job", Value::Str("taxi".into())).unwrap();
        s.set("global", "round", Value::Nil).unwrap();
        s.set("global", "never", Value::Nil).unwrap();
        assert_eq!(s.take_changes().len(), 3);
        assert_eq!(s.get("player:3", "job"), Some(&Value::Str("taxi".into())));
        assert_eq!(s.snapshot().len(), 1);
        assert!(s.set("player:0", "x", Value::Int(1)).is_err());
        assert!(s.set("someone", "x", Value::Int(1)).is_err());
        s.set("player:3", "job", Value::Str("cop".into())).unwrap();
        s.drop_bag("player:3");
        assert!(s.take_changes().is_empty());
        assert!(s.snapshot().is_empty());
    }
}
