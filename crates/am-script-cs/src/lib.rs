//! C# resources on the server: .NET (hosted through hostfxr) running over a
//! resource's Lua script API.
//!
//! A resource lists compiled assemblies as server scripts
//! (`scripts = ["bin/MyResource.dll"]`). The managed side,
//! `AmericanM.Runtime.dll` (in `dotnet/`), loads each into a load context of
//! the resource's own and makes every `BaseScript` in it. What the scripts
//! call (`TriggerClientEvent`, `GetPlayerName`, ...) is the resource's Lua
//! API, reached through one bridge, as JavaScript does: both languages see
//! the same functions, events and exports.
//!
//! Values cross as JSON. Besides plain JSON, `{"__fn": id}` is a C#
//! delegate (made into a Lua function that calls it), `{"__luafn": ref}` a
//! Lua function handed to C#, and `{"__vec": [x, y, z]}` a vector.
//!
//! .NET has no sandbox: C# resources can do whatever the server process
//! can. Only run ones you trust. Every call happens on the server's
//! simulation thread.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use mlua::{Lua, MultiValue, Value};
use serde_json::Value as J;

/// Deepest nesting copied between the languages.
const MAX_DEPTH: usize = 32;

#[cfg(windows)]
type CharT = u16;
#[cfg(not(windows))]
type CharT = u8;

/// A path as hostfxr takes it (NUL-terminated).
fn host_str(s: &std::ffi::OsStr) -> Vec<CharT> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain([0]).collect()
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        s.as_bytes().iter().copied().chain([0]).collect()
    }
}

type InitFn = unsafe extern "C" fn(*const CharT, *const c_void, *mut *mut c_void) -> i32;
type GetDelegateFn = unsafe extern "C" fn(*mut c_void, i32, *mut *mut c_void) -> i32;
type LoadAssemblyFn = unsafe extern "C" fn(
    *const CharT,
    *const CharT,
    *const CharT,
    *const CharT,
    *mut c_void,
    *mut *mut c_void,
) -> i32;
/// `hdt_load_assembly_and_get_function_pointer`.
const LOAD_ASSEMBLY_DELEGATE: i32 = 5;

type BootFn = unsafe extern "C" fn(usize, usize, usize) -> i32;
type ManagedLoadFn = unsafe extern "C" fn(u64, *const u8, i32, *mut *mut u8, *mut i32) -> i32;
type DispatchFn = unsafe extern "C" fn(u64, i64, *const u8, i32, *mut *mut u8, *mut i32) -> i32;
type UnloadFn = unsafe extern "C" fn(u64);
type FreeFn = unsafe extern "C" fn(*mut u8);

struct Managed {
    load: ManagedLoadFn,
    dispatch: DispatchFn,
    unload: UnloadFn,
    free: FreeFn,
}

static RUNTIME: OnceLock<Result<Managed, String>> = OnceLock::new();

/// Where the server looks for `AmericanM.Runtime.dll`: `dotnet/` next to
/// its executable.
pub fn default_runtime_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("dotnet")))
        .unwrap_or_else(|| PathBuf::from("dotnet"))
}

/// Starts .NET with AmericanM's runtime from `dir` (once per process;
/// later calls give the first one's result).
pub fn start(dir: &Path) -> Result<(), String> {
    match RUNTIME.get_or_init(|| boot(dir)) {
        Ok(_) => Ok(()),
        Err(e) => Err(e.clone()),
    }
}

fn runtime() -> Result<&'static Managed, String> {
    match RUNTIME.get() {
        Some(Ok(m)) => Ok(m),
        Some(Err(e)) => Err(e.clone()),
        None => Err("the C# runtime was not started".into()),
    }
}

/// Finds hostfxr: under `DOTNET_ROOT`, else where .NET installs itself.
fn find_hostfxr() -> Result<PathBuf, String> {
    let mut roots: Vec<PathBuf> = std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    #[cfg(windows)]
    roots.extend(std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("dotnet")));
    #[cfg(not(windows))]
    roots.extend(
        [
            "/usr/share/dotnet",
            "/usr/lib/dotnet",
            "/usr/local/share/dotnet",
        ]
        .iter()
        .map(PathBuf::from),
    );
    let file = if cfg!(windows) {
        "hostfxr.dll"
    } else if cfg!(target_os = "macos") {
        "libhostfxr.dylib"
    } else {
        "libhostfxr.so"
    };
    for root in roots {
        let Ok(dirs) = std::fs::read_dir(root.join("host").join("fxr")) else {
            continue;
        };
        let version = |p: &Path| -> Vec<u64> {
            p.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .split(['.', '-'])
                .map(|x| x.parse().unwrap_or(0))
                .collect()
        };
        let best = dirs
            .filter_map(|d| d.ok().map(|d| d.path()))
            .filter(|d| d.join(file).is_file())
            .max_by_key(|d| version(d));
        if let Some(d) = best {
            return Ok(d.join(file));
        }
    }
    Err("the .NET 8 runtime (or newer) was not found; install it or set DOTNET_ROOT".into())
}

fn boot(dir: &Path) -> Result<Managed, String> {
    let assembly = dir.join("AmericanM.Runtime.dll");
    let config = dir.join("AmericanM.Runtime.runtimeconfig.json");
    if !assembly.is_file() || !config.is_file() {
        return Err(format!("{} is missing", assembly.display()));
    }
    let fxr = find_hostfxr()?;
    // SAFETY: hostfxr's own exports, called as documented; the library is
    // kept loaded for the life of the process.
    unsafe {
        let lib = libloading::Library::new(&fxr).map_err(|e| format!("{}: {e}", fxr.display()))?;
        let init: libloading::Symbol<InitFn> = lib
            .get(b"hostfxr_initialize_for_runtime_config\0")
            .map_err(|e| e.to_string())?;
        let get: libloading::Symbol<GetDelegateFn> = lib
            .get(b"hostfxr_get_runtime_delegate\0")
            .map_err(|e| e.to_string())?;
        let mut ctx = std::ptr::null_mut();
        let rc = init(
            host_str(config.as_os_str()).as_ptr(),
            std::ptr::null(),
            &mut ctx,
        );
        if !(0..=2).contains(&rc) || ctx.is_null() {
            return Err(format!("starting .NET failed ({rc:#x})"));
        }
        let mut load = std::ptr::null_mut();
        let rc = get(ctx, LOAD_ASSEMBLY_DELEGATE, &mut load);
        if rc != 0 || load.is_null() {
            return Err(format!("no .NET loader ({rc:#x})"));
        }
        let load: LoadAssemblyFn = std::mem::transmute(load);
        let asm = host_str(assembly.as_os_str());
        let ty = host_str("AmericanM.Host, AmericanM.Runtime".as_ref());
        let get_fn = |name: &str| -> Result<usize, String> {
            let mut f = std::ptr::null_mut();
            // (const char_t*)-1: a method marked UnmanagedCallersOnly.
            let unmanaged = usize::MAX as *const CharT;
            let rc = load(
                asm.as_ptr(),
                ty.as_ptr(),
                host_str(name.as_ref()).as_ptr(),
                unmanaged,
                std::ptr::null_mut(),
                &mut f,
            );
            if rc != 0 || f.is_null() {
                return Err(format!("AmericanM.Runtime has no {name} ({rc:#x})"));
            }
            Ok(f as usize)
        };
        let boot: BootFn = std::mem::transmute(get_fn("Boot")?);
        let managed = Managed {
            load: std::mem::transmute::<usize, ManagedLoadFn>(get_fn("Load")?),
            dispatch: std::mem::transmute::<usize, DispatchFn>(get_fn("Dispatch")?),
            unload: std::mem::transmute::<usize, UnloadFn>(get_fn("Unload")?),
            free: std::mem::transmute::<usize, FreeFn>(get_fn("Free")?),
        };
        let rc = boot(
            invoke as *const () as usize,
            call_ref as *const () as usize,
            free_native as *const () as usize,
        );
        if rc != 0 {
            return Err(format!("AmericanM.Runtime did not start ({rc})"));
        }
        std::mem::forget(lib);
        Ok(managed)
    }
}

/// A resource's Lua state and the Lua functions handed to its C#.
struct State {
    lua: Lua,
    refs: HashMap<i64, mlua::Function>,
    next_ref: i64,
}

static STATES: Mutex<Option<HashMap<u64, State>>> = Mutex::new(None);
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

fn with_states<R>(f: impl FnOnce(&mut HashMap<u64, State>) -> R) -> R {
    let mut g = STATES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

fn lua_of(handle: u64) -> Option<Lua> {
    with_states(|s| s.get(&handle).map(|st| st.lua.clone()))
}

/// A resource's C# side.
pub struct CsResource {
    handle: u64,
}

impl CsResource {
    /// Ties C# to a resource's Lua state. [`start`] must have succeeded.
    pub fn new(lua: &Lua) -> Result<Self, String> {
        runtime()?;
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        with_states(|s| {
            s.insert(
                handle,
                State {
                    lua: lua.clone(),
                    refs: HashMap::new(),
                    next_ref: 1,
                },
            )
        });
        Ok(Self { handle })
    }

    /// Loads an assembly and starts the scripts in it.
    pub fn load(&self, dll: &Path) -> Result<(), String> {
        let m = runtime()?;
        let path = dll.to_string_lossy().into_owned();
        let mut out = std::ptr::null_mut();
        let mut len = 0;
        // SAFETY: the managed entry point with its documented arguments.
        let rc = unsafe {
            (m.load)(
                self.handle,
                path.as_ptr(),
                path.len() as i32,
                &mut out,
                &mut len,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        Err(take_managed(m, out, len))
    }
}

impl Drop for CsResource {
    fn drop(&mut self) {
        if let Ok(m) = runtime() {
            // SAFETY: the managed entry point.
            unsafe { (m.unload)(self.handle) };
        }
        with_states(|s| s.remove(&self.handle));
    }
}

/// Text from a buffer the managed side made; given back to it.
fn take_managed(m: &Managed, p: *mut u8, len: i32) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `len` bytes the managed side allocated; freed by it after.
    let text = unsafe {
        String::from_utf8_lossy(std::slice::from_raw_parts(p, len.max(0) as usize)).into_owned()
    };
    // SAFETY: its own buffer, freed once.
    unsafe { (m.free)(p) };
    text
}

/// A buffer for the managed side; it gives it back with [`free_native`].
fn give(text: String, out: *mut *mut u8, out_len: *mut i32) {
    let b = text.into_bytes().into_boxed_slice();
    let len = b.len();
    let p = Box::into_raw(b) as *mut u8;
    // SAFETY: the caller's out pointers.
    unsafe {
        *out = p;
        *out_len = len as i32;
    }
}

extern "C" fn free_native(p: *mut u8, len: i32) {
    if p.is_null() {
        return;
    }
    // SAFETY: a buffer `give` made, of that length.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len.max(0) as usize)) });
}

fn text_at(p: *const u8, len: i32) -> String {
    if p.is_null() || len <= 0 {
        return String::new();
    }
    // SAFETY: `len` bytes from the managed side, valid for this call.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len as usize) }).into_owned()
}

/// Runs `f`, answering the managed side with its JSON or its error.
fn answer(out: *mut *mut u8, out_len: *mut i32, f: impl FnOnce() -> Result<J, String>) -> i32 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("the server failed in this call".into()));
    match r {
        Ok(v) => {
            give(v.to_string(), out, out_len);
            0
        }
        Err(e) => {
            give(e, out, out_len);
            1
        }
    }
}

/// From C#: calls the resource's Lua global `name`; its results as a
/// JSON array.
extern "C" fn invoke(
    handle: u64,
    name: *const u8,
    name_len: i32,
    json: *const u8,
    json_len: i32,
    out: *mut *mut u8,
    out_len: *mut i32,
) -> i32 {
    let name = text_at(name, name_len);
    let json = text_at(json, json_len);
    answer(out, out_len, || {
        let lua = lua_of(handle).ok_or("the resource is gone")?;
        let (f, this) = callable(&lua, &name)
            .ok_or_else(|| format!("{} is not a function here", name.replace('\0', ".")))?;
        call_with(&lua, handle, &f, this, &json)
    })
}

/// The function a name from C# stands for: a global, or a path into
/// tables with its parts split by `\0` (`exports\0bank\0pay`). A table
/// with `__call` (as `exports`) is called with itself first.
fn callable(lua: &Lua, name: &str) -> Option<(mlua::Function, Option<Value>)> {
    let mut parts = name.split('\0');
    let mut v: Value = lua.globals().get(parts.next()?).ok()?;
    for part in parts {
        let Value::Table(t) = v else { return None };
        v = t.get(part).ok()?;
    }
    match v {
        Value::Function(f) => Some((f, None)),
        Value::Table(t) => {
            let call = t.metatable()?.raw_get::<mlua::Function>("__call").ok()?;
            Some((call, Some(Value::Table(t))))
        }
        _ => None,
    }
}

/// From C#: calls a Lua function it was handed.
extern "C" fn call_ref(
    handle: u64,
    reference: i64,
    json: *const u8,
    json_len: i32,
    out: *mut *mut u8,
    out_len: *mut i32,
) -> i32 {
    let json = text_at(json, json_len);
    answer(out, out_len, || {
        let (lua, f) = with_states(|s| {
            let st = s.get(&handle)?;
            Some((st.lua.clone(), st.refs.get(&reference)?.clone()))
        })
        .ok_or("that Lua function is gone")?;
        call_with(&lua, handle, &f, None, &json)
    })
}

fn call_with(
    lua: &Lua,
    handle: u64,
    f: &mlua::Function,
    this: Option<Value>,
    json: &str,
) -> Result<J, String> {
    let args: J = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let J::Array(args) = args else {
        return Err("arguments are not a list".into());
    };
    let args = this
        .into_iter()
        .map(Ok)
        .chain(args.iter().map(|a| to_lua(lua, handle, a, 0)))
        .collect::<mlua::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let results = f
        .call::<MultiValue>(MultiValue::from_vec(args))
        .map_err(|e| lua_message(&e))?;
    let out = results
        .iter()
        .map(|v| to_json(handle, v, 0))
        .collect::<mlua::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(J::Array(out))
}

fn lua_message(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => lua_message(cause),
        mlua::Error::RuntimeError(m) => m.clone(),
        other => other.to_string(),
    }
}

/// A JSON value from C# as a Lua value.
fn to_lua(lua: &Lua, handle: u64, v: &J, depth: usize) -> mlua::Result<Value> {
    if depth > MAX_DEPTH {
        return Err(mlua::Error::runtime("value nested too deeply"));
    }
    Ok(match v {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => Value::String(lua.create_string(s)?),
        J::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, handle, x, depth + 1)?)?;
            }
            Value::Table(t)
        }
        J::Object(o) => {
            if let (1, Some(id)) = (o.len(), o.get("__fn").and_then(J::as_i64)) {
                return Ok(Value::Function(csharp_function(lua, handle, id)?));
            }
            if let (1, Some(r)) = (o.len(), o.get("__luafn").and_then(J::as_i64)) {
                let f = with_states(|s| s.get(&handle)?.refs.get(&r).cloned());
                return Ok(f.map_or(Value::Nil, Value::Function));
            }
            if let (1, Some(J::Array(n))) = (o.len(), o.get("__vec")) {
                let make = format!("vector{}", n.len());
                if let Ok(Value::Function(f)) = lua.globals().get::<Value>(make.as_str()) {
                    let xs: Vec<f64> = n.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect();
                    return f.call::<Value>(MultiValue::from_vec(
                        xs.into_iter().map(Value::Number).collect(),
                    ));
                }
            }
            let t = lua.create_table()?;
            for (k, x) in o {
                t.raw_set(k.as_str(), to_lua(lua, handle, x, depth + 1)?)?;
            }
            Value::Table(t)
        }
    })
}

/// A Lua function that runs C# delegate `id`.
fn csharp_function(lua: &Lua, handle: u64, id: i64) -> mlua::Result<mlua::Function> {
    lua.create_function(move |lua, args: MultiValue| {
        let m = runtime().map_err(mlua::Error::runtime)?;
        let source = lua.globals().get::<Value>("source").unwrap_or(Value::Nil);
        let call = serde_json::json!({
            "args": args.iter().map(|a| to_json(handle, a, 0)).collect::<mlua::Result<Vec<_>>>()?,
            "source": to_json(handle, &source, 0).unwrap_or(J::Null),
        })
        .to_string();
        let mut out = std::ptr::null_mut();
        let mut len = 0;
        // SAFETY: the managed entry point with its documented arguments.
        let rc = unsafe {
            (m.dispatch)(
                handle,
                id,
                call.as_ptr(),
                call.len() as i32,
                &mut out,
                &mut len,
            )
        };
        let text = take_managed(m, out, len);
        if rc != 0 {
            return Err(mlua::Error::runtime(text));
        }
        let v: J = serde_json::from_str(&text).map_err(mlua::Error::external)?;
        to_lua(lua, handle, &v, 0)
    })
}

/// A Lua value as JSON for C#.
fn to_json(handle: u64, v: &Value, depth: usize) -> mlua::Result<J> {
    if depth > MAX_DEPTH {
        return Err(mlua::Error::runtime("value nested too deeply"));
    }
    Ok(match v {
        Value::Nil => J::Null,
        Value::Boolean(b) => J::Bool(*b),
        Value::Integer(i) => J::from(*i),
        Value::Number(n) => serde_json::Number::from_f64(*n)
            .map(J::Number)
            .ok_or_else(|| mlua::Error::runtime("numbers must be finite"))?,
        Value::String(s) => J::String(s.to_string_lossy()),
        Value::Function(f) => {
            let r = with_states(|s| {
                let st = s.get_mut(&handle)?;
                let r = st.next_ref;
                st.next_ref += 1;
                st.refs.insert(r, f.clone());
                Some(r)
            })
            .ok_or_else(|| mlua::Error::runtime("the resource is gone"))?;
            serde_json::json!({ "__luafn": r })
        }
        Value::Table(t) => {
            let name: Option<String> = t
                .metatable()
                .and_then(|m| m.raw_get::<Option<String>>("__name").ok().flatten());
            if let Some(n @ ("vector2" | "vector3" | "vector4")) = name.as_deref() {
                let count = n[6..].parse::<usize>().unwrap_or(3);
                let xs = ["x", "y", "z", "w"][..count]
                    .iter()
                    .map(|k| t.raw_get::<f64>(*k).map(J::from))
                    .collect::<mlua::Result<Vec<_>>>()?;
                return Ok(serde_json::json!({ "__vec": xs }));
            }
            let len = t.raw_len();
            let pairs: Vec<(Value, Value)> = t.clone().pairs().collect::<mlua::Result<_>>()?;
            // An empty table comes through as `[]`, like FiveM's json; C# also takes
            // it where a dictionary is wanted.
            if pairs.len() == len {
                let mut a = Vec::with_capacity(len);
                for i in 1..=len {
                    a.push(to_json(handle, &t.raw_get::<Value>(i)?, depth + 1)?);
                }
                J::Array(a)
            } else {
                let mut o = serde_json::Map::new();
                for (k, x) in pairs {
                    let key = match k {
                        Value::String(s) => s.to_string_lossy(),
                        Value::Integer(i) => i.to_string(),
                        Value::Number(n) => n.to_string(),
                        _ => continue,
                    };
                    o.insert(key, to_json(handle, &x, depth + 1)?);
                }
                J::Object(o)
            }
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "a {} cannot be passed to C#",
                other.type_name()
            )));
        }
    })
}
