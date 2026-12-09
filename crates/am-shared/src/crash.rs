//! Crash reports: text files in a `logs` folder, `crash-<unix seconds>.txt`.
//!
//! They stay on this PC; nothing is sent anywhere. The launcher points at
//! a new one after the game exits.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Writes `text` as a new report in `dir`; its path.
pub fn write(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // Two crashes in one second (a panic, then the abort it causes) keep
    // both reports.
    let mut path = dir.join(format!("crash-{t}.txt"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("crash-{t}-{n}.txt"));
        n += 1;
    }
    std::fs::write(&path, text)?;
    Ok(path)
}

/// The report for a Rust panic.
pub fn panic_text(program: &str, info: &std::panic::PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_owned());
    format!(
        "{program} {} panicked\nthread: {}\nat: {}\nmessage: {message}\n\nbacktrace:\n{}\n",
        crate::VERSION,
        thread.name().unwrap_or("(unnamed)"),
        info.location()
            .map_or_else(|| "(unknown)".to_owned(), ToString::to_string),
        std::backtrace::Backtrace::force_capture()
    )
}

/// Also writes a report for every panic (the previous hook still runs).
pub fn install_panic_hook(program: &'static str, dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = write(&dir, &panic_text(program, info));
        previous(info);
    }));
}

/// Reports in `dir` written at or after `since` (unix seconds), oldest
/// first.
pub fn since(dir: &Path, since: u64) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(u64, PathBuf)> = rd
        .filter_map(|e| {
            let p = e.ok()?.path();
            let name = p.file_name()?.to_str()?;
            let t: u64 = name
                .strip_prefix("crash-")?
                .strip_suffix(".txt")?
                .split('-')
                .next()?
                .parse()
                .ok()?;
            (t >= since).then_some((t, p))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_get_their_own_files_and_are_found_by_time() {
        let dir = tempfile::tempdir().unwrap();
        let a = write(dir.path(), "one").unwrap();
        let b = write(dir.path(), "two").unwrap();
        assert_ne!(a, b);
        std::fs::write(dir.path().join("crash-5.txt"), "old").unwrap();
        std::fs::write(dir.path().join("client.log"), "").unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let found = since(dir.path(), now - 60);
        assert_eq!(found.len(), 2);
        assert!(found.contains(&a) && found.contains(&b));
        assert_eq!(since(dir.path(), 0).len(), 3);
    }
}
