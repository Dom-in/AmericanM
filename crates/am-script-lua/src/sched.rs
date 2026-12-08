//! Script threads and timers, the same on the server and in the game:
//! `CreateThread(fn)` starts a coroutine, `Wait(ms)` suspends it,
//! `SetTimeout(ms, fn)` runs `fn` once later (`ClearTimeout(id)` cancels
//! it). The host calls [`Scheduler::resume_due`] every tick and resumes
//! what is due, each resume under the resource's time budget.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::{Function, Lua, RegistryKey, Thread};

/// Threads one resource may have at once (timers count).
pub const MAX_THREADS: usize = 256;

struct Running {
    thread: Thread,
    wake: Instant,
}

/// A resource's threads.
pub struct Scheduler {
    /// Started since the last tick: they first run on the next one.
    spawned: Arc<Mutex<Vec<RegistryKey>>>,
    running: Vec<Running>,
    /// `running`'s length, for `CreateThread`'s limit.
    live: Arc<AtomicUsize>,
}

impl Scheduler {
    /// Puts `CreateThread`, `Wait`, `SetTimeout` and `ClearTimeout` into
    /// `lua`'s globals.
    pub fn install(lua: &Lua) -> mlua::Result<Self> {
        let spawned: Arc<Mutex<Vec<RegistryKey>>> = Arc::default();
        let s = spawned.clone();
        let live: Arc<AtomicUsize> = Arc::default();
        let running = live.clone();
        lua.globals().set(
            "CreateThread",
            lua.create_function(move |lua, f: Function| {
                let t = lua.create_thread(f)?;
                let mut spawned = s.lock().unwrap();
                if spawned.len() + running.load(Ordering::Relaxed) >= MAX_THREADS {
                    return Err(mlua::Error::RuntimeError("too many threads".into()));
                }
                spawned.push(lua.create_registry_value(t)?);
                Ok(())
            })?,
        )?;
        // `coroutine.yield` from Lua: resume_due reads the milliseconds.
        lua.load(
            r#"
            local yield, yieldable, floor = coroutine.yield, coroutine.isyieldable, math.floor
            local CreateThread = CreateThread
            function Wait(ms)
                if not yieldable() then
                    error("Wait is only allowed inside CreateThread", 2)
                end
                ms = tonumber(ms) or 0
                yield(ms > 0 and floor(ms) or 0)
            end
            local pending, last = {}, 0
            function SetTimeout(ms, fn)
                if type(fn) ~= "function" then
                    error("SetTimeout needs a function", 2)
                end
                last = last + 1
                local id = last
                pending[id] = true
                CreateThread(function()
                    Wait(ms)
                    if pending[id] then
                        pending[id] = nil
                        fn()
                    end
                end)
                return id
            end
            function ClearTimeout(id)
                pending[id] = nil
            end
            "#,
        )
        .set_name("=threads")
        .exec()?;
        Ok(Self {
            spawned,
            running: Vec::new(),
            live,
        })
    }

    /// Resumes every thread due at `now`. `arm` starts a call's time
    /// budget; a thread that fails is dropped and its error passed to
    /// `failed`.
    pub fn resume_due(
        &mut self,
        lua: &Lua,
        now: Instant,
        arm: impl Fn(),
        mut failed: impl FnMut(mlua::Error),
    ) {
        let spawned: Vec<_> = std::mem::take(&mut *self.spawned.lock().unwrap());
        for key in spawned {
            if let Ok(thread) = lua.registry_value::<Thread>(&key) {
                self.running.push(Running { thread, wake: now });
            }
            let _ = lua.remove_registry_value(key);
        }
        let mut keep = Vec::with_capacity(self.running.len());
        for mut r in std::mem::take(&mut self.running) {
            if r.wake > now {
                keep.push(r);
                continue;
            }
            arm();
            match r.thread.resume::<Option<i64>>(()) {
                Ok(ms) if r.thread.status() == mlua::ThreadStatus::Resumable => {
                    r.wake = now + Duration::from_millis(ms.unwrap_or(0).max(0) as u64);
                    keep.push(r);
                }
                Ok(_) => {}
                Err(e) => failed(e),
            }
        }
        // Threads started during this tick run from the next one.
        self.running = keep;
        self.live.store(self.running.len(), Ordering::Relaxed);
    }

    /// Threads running or waiting to start.
    pub fn count(&self) -> usize {
        self.running.len() + self.spawned.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua() -> (Lua, Scheduler) {
        let lua = Lua::new();
        let s = Scheduler::install(&lua).unwrap();
        (lua, s)
    }

    fn run(lua: &Lua, s: &mut Scheduler, at: Instant) -> Vec<String> {
        let mut errors = Vec::new();
        s.resume_due(lua, at, || {}, |e| errors.push(e.to_string()));
        errors
    }

    #[test]
    fn timers_fire_once_and_can_be_cleared() {
        let (lua, mut s) = lua();
        lua.load(
            r#"
            fired = {}
            SetTimeout(100, function() fired[#fired + 1] = "a" end)
            local b = SetTimeout(100, function() fired[#fired + 1] = "b" end)
            SetTimeout(300, function() fired[#fired + 1] = "c" end)
            ClearTimeout(b)
            "#,
        )
        .exec()
        .unwrap();
        let t0 = Instant::now();
        let fired =
            |lua: &Lua| -> Vec<String> { lua.load("return fired").eval::<Vec<String>>().unwrap() };
        assert!(run(&lua, &mut s, t0).is_empty());
        assert!(fired(&lua).is_empty());
        run(&lua, &mut s, t0 + Duration::from_millis(150));
        assert_eq!(fired(&lua), ["a"]);
        run(&lua, &mut s, t0 + Duration::from_millis(400));
        assert_eq!(fired(&lua), ["a", "c"]);
        assert_eq!(s.count(), 0);
    }

    #[test]
    fn thread_errors_are_reported_and_the_rest_go_on() {
        let (lua, mut s) = lua();
        lua.load(
            r#"
            n = 0
            CreateThread(function() error("boom") end)
            CreateThread(function() while true do n = n + 1; Wait(0) end end)
            "#,
        )
        .exec()
        .unwrap();
        let t0 = Instant::now();
        let errors = run(&lua, &mut s, t0);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("boom"));
        run(&lua, &mut s, t0);
        assert_eq!(lua.load("return n").eval::<i64>().unwrap(), 2);
        assert_eq!(s.count(), 1);
    }

    #[test]
    fn wait_outside_a_thread_fails() {
        let (lua, _s) = lua();
        let e = lua.load("Wait(10)").exec().unwrap_err().to_string();
        assert!(e.contains("only allowed inside CreateThread"), "{e}");
    }
}
