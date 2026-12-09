//! The time functions of Lua's `os` library, and nothing else from it:
//! `os.time`, `os.date`, `os.clock` and `os.difftime`. The rest of `os`
//! (programs, files, environment, exit) stays out of the sandbox.
//!
//! Dates are UTC: a server's local time zone is a fact about the machine,
//! not about the game, so `os.date("%H:%M")` and `os.date("!%H:%M")` agree.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mlua::{Lua, Table};

/// A broken-down UTC time: what `os.date("*t")` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tm {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    min: i64,
    sec: i64,
    /// 1 = Sunday.
    wday: i64,
    /// 1 = 1 January.
    yday: i64,
}

/// Days from 1970-01-01 to the first of `month` (1-12) of `year`.
fn days_to_month(year: i64, month: i64) -> i64 {
    // Counting years from March puts the leap day last.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn tm_of(t: i64) -> Tm {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    // Find the year and month by stepping from an estimate.
    let mut year = 1970 + days.div_euclid(365);
    while days_to_month(year, 1) > days {
        year -= 1;
    }
    while days_to_month(year + 1, 1) <= days {
        year += 1;
    }
    let mut month = 12;
    while days_to_month(year, month) > days {
        month -= 1;
    }
    Tm {
        year,
        month,
        day: days - days_to_month(year, month) + 1,
        hour: secs / 3600,
        min: secs / 60 % 60,
        sec: secs % 60,
        // 1970-01-01 was a Thursday (5 counting Sunday as 1).
        wday: (days + 4).rem_euclid(7) + 1,
        yday: days - days_to_month(year, 1) + 1,
    }
}

/// Seconds for a date whose fields may be out of range (`day = 32` is the
/// first of the next month), as Lua's `os.time` takes them.
fn time_of(year: i64, month: i64, day: i64, hour: i64, min: i64, sec: i64) -> Option<i64> {
    let m0 = month.checked_sub(1)?;
    let year = year.checked_add(m0.div_euclid(12))?;
    if !(-1_000_000..=1_000_000).contains(&year) {
        return None;
    }
    let month = m0.rem_euclid(12) + 1;
    let days = days_to_month(year, month).checked_add(day.checked_sub(1)?)?;
    days.checked_mul(86_400)?
        .checked_add(hour.checked_mul(3600)?)?
        .checked_add(min.checked_mul(60)?)?
        .checked_add(sec)
}

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `os.date`'s format codes (the C `strftime` ones Lua scripts use).
fn format(fmt: &str, tm: &Tm) -> Result<String, String> {
    let day_name = DAYS[(tm.wday - 1) as usize];
    let month_name = MONTHS[(tm.month - 1) as usize];
    let hour12 = match tm.hour % 12 {
        0 => 12,
        h => h,
    };
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let code = chars.next().ok_or("os.date: format ends with '%'")?;
        let piece = match code {
            'Y' => tm.year.to_string(),
            'y' => format!("{:02}", tm.year.rem_euclid(100)),
            'C' => format!("{:02}", tm.year.div_euclid(100)),
            'm' => format!("{:02}", tm.month),
            'd' => format!("{:02}", tm.day),
            'e' => format!("{:2}", tm.day),
            'j' => format!("{:03}", tm.yday),
            'H' => format!("{:02}", tm.hour),
            'I' => format!("{hour12:02}"),
            'M' => format!("{:02}", tm.min),
            'S' => format!("{:02}", tm.sec),
            'p' => (if tm.hour < 12 { "AM" } else { "PM" }).into(),
            'a' => day_name[..3].into(),
            'A' => day_name.into(),
            'b' | 'h' => month_name[..3].into(),
            'B' => month_name.into(),
            'w' => (tm.wday - 1).to_string(),
            'u' => (if tm.wday == 1 { 7 } else { tm.wday - 1 }).to_string(),
            'D' | 'x' => format!(
                "{:02}/{:02}/{:02}",
                tm.month,
                tm.day,
                tm.year.rem_euclid(100)
            ),
            'F' => format!("{}-{:02}-{:02}", tm.year, tm.month, tm.day),
            'T' | 'X' => format!("{:02}:{:02}:{:02}", tm.hour, tm.min, tm.sec),
            'R' => format!("{:02}:{:02}", tm.hour, tm.min),
            'c' => format!(
                "{} {} {:2} {:02}:{:02}:{:02} {}",
                &day_name[..3],
                &month_name[..3],
                tm.day,
                tm.hour,
                tm.min,
                tm.sec,
                tm.year
            ),
            'Z' => "UTC".into(),
            'z' => "+0000".into(),
            'n' => "\n".into(),
            't' => "\t".into(),
            '%' => "%".into(),
            other => return Err(format!("os.date: unknown format '%{other}'")),
        };
        out.push_str(&piece);
    }
    Ok(out)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A whole number from a Lua value (an integer, or a float without a
/// fraction).
fn whole(v: mlua::Value, what: &str) -> mlua::Result<Option<i64>> {
    Ok(match v {
        mlua::Value::Nil => None,
        mlua::Value::Integer(i) => Some(i),
        mlua::Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(n as i64),
        mlua::Value::String(s) => Some(s.to_str()?.trim().parse().map_err(|_| {
            mlua::Error::runtime(format!("os.time: field '{what}' is not a whole number"))
        })?),
        _ => {
            return Err(mlua::Error::runtime(format!(
                "os.time: field '{what}' is not a whole number"
            )));
        }
    })
}

/// Puts `os` (time functions only) into `lua`.
pub fn install(lua: &Lua) -> mlua::Result<()> {
    let os: Table = lua.create_table()?;
    os.set(
        "time",
        lua.create_function(|_, t: Option<Table>| {
            let Some(t) = t else { return Ok(now()) };
            let field = |name: &str, default: Option<i64>| -> mlua::Result<i64> {
                whole(t.get(name)?, name)?.or(default).ok_or_else(|| {
                    mlua::Error::runtime(format!("os.time: field '{name}' missing in date table"))
                })
            };
            time_of(
                field("year", None)?,
                field("month", None)?,
                field("day", None)?,
                field("hour", Some(12))?,
                field("min", Some(0))?,
                field("sec", Some(0))?,
            )
            .ok_or_else(|| mlua::Error::runtime("os.time: date out of range"))
        })?,
    )?;
    os.set(
        "date",
        lua.create_function(|lua, (fmt, t): (Option<String>, Option<i64>)| {
            let fmt = fmt.unwrap_or_else(|| "%c".into());
            let fmt = fmt.strip_prefix('!').unwrap_or(&fmt);
            let tm = tm_of(t.unwrap_or_else(now));
            if fmt.starts_with("*t") {
                let r = lua.create_table()?;
                r.set("year", tm.year)?;
                r.set("month", tm.month)?;
                r.set("day", tm.day)?;
                r.set("hour", tm.hour)?;
                r.set("min", tm.min)?;
                r.set("sec", tm.sec)?;
                r.set("wday", tm.wday)?;
                r.set("yday", tm.yday)?;
                r.set("isdst", false)?;
                return Ok(mlua::Value::Table(r));
            }
            let s = format(fmt, &tm).map_err(mlua::Error::runtime)?;
            Ok(mlua::Value::String(lua.create_string(s)?))
        })?,
    )?;
    let start = Instant::now();
    os.set(
        "clock",
        lua.create_function(move |_, ()| Ok(start.elapsed().as_secs_f64()))?,
    )?;
    os.set(
        "difftime",
        lua.create_function(|_, (a, b): (f64, Option<f64>)| Ok(a - b.unwrap_or(0.0)))?,
    )?;
    lua.globals().set("os", os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_seconds_agree() {
        for t in [0, 951_782_400, 1_700_000_000, -86_400, 4_102_444_800] {
            let tm = tm_of(t);
            assert_eq!(
                time_of(tm.year, tm.month, tm.day, tm.hour, tm.min, tm.sec),
                Some(t)
            );
            let p = am_protocol::DateTime::from_seconds(t);
            assert_eq!(
                (tm.year, tm.month, tm.day),
                (i64::from(p.year), i64::from(p.month), i64::from(p.day))
            );
        }
        // 2000-02-29, a Tuesday, day 60 of a leap year.
        let tm = tm_of(951_782_400);
        assert_eq!((tm.wday, tm.yday), (3, 60));
        // Out-of-range fields roll over, as in Lua.
        assert_eq!(time_of(2024, 13, 1, 0, 0, 0), time_of(2025, 1, 1, 0, 0, 0));
        assert_eq!(time_of(2024, 1, 32, 0, 0, 0), time_of(2024, 2, 1, 0, 0, 0));
        assert_eq!(time_of(2024, 3, 0, 0, 0, 0), time_of(2024, 2, 29, 0, 0, 0));
        assert_eq!(time_of(i64::MAX, 1, 1, 0, 0, 0), None);
    }

    #[test]
    fn os_has_only_time() {
        let lua = Lua::new_with(mlua::StdLib::STRING, mlua::LuaOptions::default()).unwrap();
        install(&lua).unwrap();
        let (date, t, back, iso, missing): (String, i64, i64, String, bool) = lua
            .load(
                r#"
                local t = os.time({ year = 2026, month = 12, day = 9, hour = 18, min = 5, sec = 7 })
                local d = os.date("*t", t)
                return os.date("%A %d %B %Y, %I:%M:%S %p (%j) %%", t), t,
                       os.time(d), os.date("!%F %T", t), os.execute == nil and os.getenv == nil
                "#,
            )
            .eval()
            .unwrap();
        assert_eq!(date, "Wednesday 09 December 2026, 06:05:07 PM (343) %");
        assert_eq!(t, 1_796_839_507);
        assert_eq!(back, t);
        assert_eq!(iso, "2026-12-09 18:05:07");
        assert!(missing);
        let (clock, diff, now_ok): (f64, f64, bool) = lua
            .load("return os.clock(), os.difftime(10, 4), os.time() > 1700000000")
            .eval()
            .unwrap();
        assert!(clock >= 0.0);
        assert_eq!(diff, 6.0);
        assert!(now_ok);
        let err = |code: &str| lua.load(code).exec().unwrap_err().to_string();
        assert!(err("os.date('%Q')").contains("unknown format"));
        assert!(err("os.time({ year = 2026 })").contains("'month' missing"));
        assert!(err("os.time({ year = 2026, month = 1, day = 1.5 })").contains("whole number"));
    }
}
