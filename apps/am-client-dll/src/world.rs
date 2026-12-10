//! The shared clock and weather (build b99f876b only).
//!
//! The server owns them ([`am_protocol::WorldState`]); this module puts
//! them into the game on the main thread and lets the game's own clock run
//! in between.
//!
//! Found by watching writes and reading the code around them:
//! * The game clock is six `u32` at `CLOCK`: day (1-31), month (0-11),
//!   year, hour, minute, second. Lighting follows it at once. (The clock
//!   records near `0x74df888` are copies published from it.)
//! * Weather types are a table of `WEATHER_COUNT` entries of
//!   `WEATHER_STRIDE` bytes at `*WEATHER_TYPES`, each starting with the
//!   joaat hash of its name.
//! * `SET_WEATHER` (`fn(index, flags)`) makes a type current and keeps it:
//!   it sets the previous and next type to it, clears any transition and
//!   records it at `WEATHER_FORCED`. Without it the game picks the weather
//!   from a schedule of its own, which differs between players.

use std::sync::Mutex;
use std::time::Instant;

use am_protocol::{DateTime, WorldState};

const CLOCK: usize = 0x0ab5_cdc4;
const WEATHER_COUNT: usize = 0x0ab4_5e80;
const WEATHER_TYPES: usize = 0x0ab4_5eb8;
const WEATHER_STRIDE: usize = 0x38;
const WEATHER_FORCED: usize = 0x0ab4_61cc;
const SET_WEATHER: usize = 0x0237_1e60;

/// The game clock is put right when it is this many game seconds off. It
/// runs at its own rate (about 5000 ms per game minute by day, twice as
/// fast at night) and does not keep a time written every frame; small
/// corrections would only make the sun jump.
const CLOCK_SLACK: i64 = 90;

struct State {
    world: WorldState,
    at: Instant,
    /// The clock was written since this state arrived.
    clock_set: bool,
    /// The weather's type index, once looked up.
    weather: Option<Option<u32>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What changed since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

/// [`apply`], noting what it changed.
///
/// # Safety
/// As for [`apply`].
pub unsafe fn tick(image: usize) {
    // SAFETY: the caller's promise.
    if let Some(n) = unsafe { apply(image) }
        && let Ok(mut notes) = NOTES.lock()
    {
        notes.push(n);
    }
}

/// Forgets the shared world (the session ended): the game's own clock
/// and weather carry on from where they are.
pub fn clear() {
    if let Ok(mut s) = STATE.lock() {
        *s = None;
    }
}

/// A new shared state from the server.
pub fn set(world: WorldState) {
    if !world.valid() {
        return;
    }
    if let Ok(mut s) = STATE.lock() {
        // A resend of the same world only corrects the clock if it drifted
        // past the slack; the first state always sets it.
        let (clock_set, weather) = match s.as_ref() {
            Some(old) if old.world.weather == world.weather => (old.clock_set, old.weather),
            Some(old) => (old.clock_set, None),
            None => (false, None),
        };
        *s = Some(State {
            world,
            at: Instant::now(),
            clock_set,
            weather,
        });
    }
}

/// The game clock's six fields now.
///
/// # Safety
/// `image` is the mapped title of build b99f876b.
unsafe fn read_clock(image: usize) -> [u32; 6] {
    let clock = (image + CLOCK) as *const u32;
    // SAFETY: the caller's promise; six u32 at CLOCK.
    std::array::from_fn(|i| unsafe { clock.add(i).read_volatile() })
}

/// The clock for scripts: day (1-31), month (0-11), year, hour, minute,
/// second. In a session it is the shared time the server keeps, so it
/// never runs backwards when the game clock is put right and all players
/// read the same; otherwise the game clock, `None` while it reads as no
/// date.
pub fn clock(mem: &dyn am_memscan::Memory, image: usize) -> Option<[u32; 6]> {
    if let Some(t) = STATE
        .lock()
        .ok()
        .and_then(|s| s.as_ref().map(|s| s.world.time_after(s.at.elapsed())))
    {
        return Some(clock_fields(t));
    }
    let mut b = [0u8; 24];
    if !mem.read(image + CLOCK, &mut b) {
        return None;
    }
    let f: [u32; 6] = std::array::from_fn(|i| {
        u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])
    });
    let ok = (1..=31).contains(&f[0]) && f[1] < 12 && f[3] < 24 && f[4] < 60 && f[5] < 60;
    ok.then_some(f)
}

/// The weather the server set, while in a session.
pub fn weather() -> Option<String> {
    STATE.lock().ok()?.as_ref().map(|s| s.world.weather.clone())
}

/// This game's hour and minute (the debug menu's).
///
/// # Safety
/// As for [`read_clock`].
pub unsafe fn local_hour(image: usize) -> Option<(u32, u32)> {
    // SAFETY: the caller's promise.
    let f = unsafe { read_clock(image) };
    (f[3] < 24 && f[4] < 60).then_some((f[3], f[4]))
}

/// Moves this game's clock by `secs` (the debug menu's): the shared world
/// if there is one (until the server's next state puts it right), else
/// the game clock itself. Main thread.
///
/// # Safety
/// As for [`read_clock`].
pub unsafe fn shift_local(image: usize, secs: i64) {
    if let Ok(mut g) = STATE.lock()
        && let Some(s) = g.as_mut()
    {
        s.world.time = s.world.time_after(s.at.elapsed()) + secs;
        s.at = Instant::now();
        s.clock_set = false;
        return;
    }
    // SAFETY: the caller's promise.
    unsafe {
        let Some(t) = clock_time(read_clock(image)) else {
            return;
        };
        let clock = (image + CLOCK) as *mut u32;
        for (i, v) in clock_fields(t + secs).into_iter().enumerate() {
            clock.add(i).write_volatile(v);
        }
    }
}

/// Makes `name` this game's weather (the debug menu's), as
/// [`shift_local`] does the clock. Main thread.
///
/// # Safety
/// As for [`read_clock`].
pub unsafe fn weather_local(image: usize, name: &str) {
    if let Ok(mut g) = STATE.lock()
        && let Some(s) = g.as_mut()
    {
        s.world.weather = name.into();
        s.weather = None;
        return;
    }
    // SAFETY: the caller's promise; as `apply` looks the type up.
    unsafe {
        let count = ((image + WEATHER_COUNT) as *const u32).read_volatile() as usize;
        let table = ((image + WEATHER_TYPES) as *const usize).read_volatile();
        if table == 0 || count > 4096 {
            return;
        }
        let hash = joaat(name);
        if let Some(i) = (0..count)
            .find(|i| ((table + i * WEATHER_STRIDE) as *const u32).read_volatile() == hash)
        {
            crate::boot::call::<extern "C" fn(u32, u32)>(SET_WEATHER)(i as u32, 0);
        }
    }
}

pub use am_protocol::joaat;

/// The game clock's six fields for a time: day, month (0-11), year, hour,
/// minute, second.
fn clock_fields(t: i64) -> [u32; 6] {
    let d = DateTime::from_seconds(t);
    [
        d.day,
        d.month - 1,
        d.year as u32,
        d.hour,
        d.minute,
        d.second,
    ]
}

/// Seconds since 1970 from the game clock's fields, if they make a date.
fn clock_time(f: [u32; 6]) -> Option<i64> {
    DateTime {
        year: f[2] as i32,
        month: f[1] + 1,
        day: f[0],
        hour: f[3],
        minute: f[4],
        second: f[5],
    }
    .to_seconds()
}

/// Puts the shared clock and weather into the game. Main thread, after
/// the world has loaded. Returns what it changed, for the log.
///
/// # Safety
/// `image` is the mapped title of build b99f876b.
unsafe fn apply(image: usize) -> Option<String> {
    let mut guard = STATE.lock().ok()?;
    let s = guard.as_mut()?;
    let mut said = Vec::new();
    // SAFETY: this build's globals (see the module notes), main thread.
    unsafe {
        let clock = (image + CLOCK) as *mut u32;
        let now: [u32; 6] = std::array::from_fn(|i| clock.add(i).read_volatile());
        let want = s.world.time_after(s.at.elapsed());
        let off = clock_time(now).map(|t| (t - want).abs());
        if !s.clock_set || off.is_none_or(|o| o > CLOCK_SLACK) {
            for (i, v) in clock_fields(want).into_iter().enumerate() {
                clock.add(i).write_volatile(v);
            }
            s.clock_set = true;
            let d = DateTime::from_seconds(want);
            said.push(format!(
                "clock {:04}-{:02}-{:02} {:02}:{:02}",
                d.year, d.month, d.day, d.hour, d.minute
            ));
        }

        let index = *s.weather.get_or_insert_with(|| {
            let count = ((image + WEATHER_COUNT) as *const u32).read_volatile() as usize;
            let table = ((image + WEATHER_TYPES) as *const usize).read_volatile();
            let hash = joaat(&s.world.weather);
            if table == 0 || count > 4096 {
                return None;
            }
            (0..count)
                .find(|i| ((table + i * WEATHER_STRIDE) as *const u32).read_volatile() == hash)
                .map(|i| i as u32)
        });
        match index {
            Some(i) => {
                if ((image + WEATHER_FORCED) as *const u32).read_volatile() != i {
                    crate::boot::call::<extern "C" fn(u32, u32)>(SET_WEATHER)(i, 0);
                    said.push(format!("weather {} (type {i})", s.world.weather));
                }
            }
            None if s.clock_set && said.len() == 1 => {
                said.push(format!(
                    "weather {} is not a type of this game",
                    s.world.weather
                ));
            }
            None => {}
        }
    }
    (!said.is_empty()).then(|| said.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_names_hash_like_the_game() {
        // Read from this build's weather table.
        assert_eq!(joaat("SUNNY"), 0x614a_1f91);
        assert_eq!(joaat("CLOUDS"), 0x30fd_af5c);
        assert_eq!(joaat("OVERCAST"), 0xbb89_8d2d);
        assert_eq!(joaat("RAIN"), 0x54a6_9840);
    }

    #[test]
    fn clock_fields_use_a_zero_based_month() {
        // 2019-07-21 14:05:09, as the game showed it: 21, 6, 2019, ...
        let f = clock_fields(1_563_717_909);
        assert_eq!(f, [21, 6, 2019, 14, 5, 9]);
        assert_eq!(clock_time(f), Some(1_563_717_909));
        assert_eq!(clock_time([0, 6, 2019, 14, 5, 9]), None);
    }
}

#[test]
fn scripts_read_the_shared_clock_in_a_session() {
    /// Game memory where the clock reads 2019-07-21 03:00:00.
    struct Game;
    impl am_memscan::Memory for Game {
        fn regions(&self) -> Vec<am_memscan::Region> {
            Vec::new()
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            if addr != CLOCK || buf.len() != 24 {
                return false;
            }
            for (i, v) in [21u32, 6, 2019, 3, 0, 0].iter().enumerate() {
                buf[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            true
        }
    }
    clear();
    assert_eq!(clock(&Game, 0), Some([21, 6, 2019, 3, 0, 0]));
    // The server's 14:05:09; its clock stands still, so the test is exact.
    set(WorldState {
        time: 1_563_717_909,
        minute_ms: 0,
        weather: "SUNNY".into(),
    });
    assert_eq!(clock(&Game, 0), Some([21, 6, 2019, 14, 5, 9]));
    clear();
    assert_eq!(clock(&Game, 0), Some([21, 6, 2019, 3, 0, 0]));
}
