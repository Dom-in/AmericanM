//! Crash reports from inside the game (`logs/crash-<time>.txt`).
//!
//! - A Rust panic in our code: message, place and backtrace.
//! - A fatal exception anywhere in the process (the game, the layer or us):
//!   its code, where it happened as module+offset, the registers (and what
//!   class of object each points at), and the values on the stack that point into code, newest first: enough to tell whose code
//!   crashed and what called it. The filter that was set before ours still
//!   runs afterwards.

use std::path::PathBuf;
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();
#[cfg(windows)]
static PREVIOUS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Names for the usual exception codes.
pub fn code_name(code: u32) -> &'static str {
    match code {
        0xc000_0005 => "access violation",
        0xc000_001d => "illegal instruction",
        0xc000_0094 => "integer divide by zero",
        0xc000_00fd => "stack overflow",
        0xc000_0409 => "stack buffer overrun (fail fast)",
        0xc000_0374 => "heap corruption",
        0x8000_0003 => "breakpoint",
        0xe06d_7363 => "C++ exception",
        _ => "exception",
    }
}

/// The report text for an exception.
pub fn exception_text(
    code: u32,
    at: &str,
    access: Option<(bool, usize)>,
    registers: &[String],
    frames: &[String],
) -> String {
    let mut t = format!(
        "AmericanM client {}: the game process hit an exception\ncode: {code:#010x} ({})\nat: {at}\n",
        am_shared::VERSION,
        code_name(code)
    );
    if let Some((write, addr)) = access {
        t += &format!(
            "{} address {addr:#x}\n",
            if write { "writing" } else { "reading" }
        );
    }
    if !registers.is_empty() {
        t += "\nregisters:\n";
        for r in registers {
            t += &format!("  {r}\n");
        }
    }
    t += "\nstack values pointing into code (newest first):\n";
    for f in frames {
        t += &format!("  {f}\n");
    }
    t
}

/// Turns on both kinds of report, written to `dir`.
pub fn install(dir: PathBuf) {
    if DIR.set(dir.clone()).is_err() {
        return;
    }
    am_shared::crash::install_panic_hook("AmericanM client", dir);
    filter();
    // A test of the reports: crash on purpose after this many seconds.
    if let Some(secs) = std::env::var("AMERICANM_CRASH_TEST")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        let _ = std::thread::Builder::new()
            .name("americanm-crash-test".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(secs));
                // SAFETY: none; this is the deliberate crash asked for.
                unsafe {
                    std::ptr::null_mut::<u64>()
                        .wrapping_add(8)
                        .write_volatile(1)
                };
            });
    }
}

/// Puts our exception filter first again. The game sets its own (its
/// crash uploader) while it starts, after ours; call this once it is up so
/// ours runs and then hands on to the game's.
pub fn filter() {
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering;
        use windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter;
        // SAFETY: sets a process-wide callback; ours only reads and writes
        // a file, then hands on to the previous one.
        let prev = unsafe { SetUnhandledExceptionFilter(Some(on_exception)) };
        let prev = prev.map_or(0, |f| f as usize);
        if prev != on_exception as *const () as usize {
            PREVIOUS.store(prev, Ordering::Release);
        }
    }
}

/// `module+0xoffset` for a code address, if it is in a loaded module.
#[cfg(windows)]
fn describe(addr: usize) -> Option<String> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut m = HMODULE::default();
    // SAFETY: looks the address up; `m` is ours.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            windows::core::PCWSTR(addr as *const u16),
            &mut m,
        )
        .ok()?;
    }
    let mut name = [0u16; 260];
    // SAFETY: `name` is ours.
    let n = unsafe { GetModuleFileNameW(Some(m), &mut name) } as usize;
    let path = String::from_utf16_lossy(&name[..n]);
    let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned();
    Some(format!("{file}+{:#x}", addr - m.0 as usize))
}

#[cfg(windows)]
unsafe extern "system" fn on_exception(
    info: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    use am_memscan::Memory;
    // SAFETY: the system passes valid exception pointers.
    let (code, addr, params, rsp, regs) = unsafe {
        let rec = &*(*info).ExceptionRecord;
        let ctx = &*(*info).ContextRecord;
        (
            rec.ExceptionCode.0 as u32,
            rec.ExceptionAddress as usize,
            (rec.NumberParameters >= 2).then(|| {
                (
                    rec.ExceptionInformation[0] == 1,
                    rec.ExceptionInformation[1],
                )
            }),
            ctx.Rsp as usize,
            [
                ("rax", ctx.Rax),
                ("rbx", ctx.Rbx),
                ("rcx", ctx.Rcx),
                ("rdx", ctx.Rdx),
                ("rsi", ctx.Rsi),
                ("rdi", ctx.Rdi),
                ("rbp", ctx.Rbp),
                ("rsp", ctx.Rsp),
                ("r8", ctx.R8),
                ("r9", ctx.R9),
                ("r10", ctx.R10),
                ("r11", ctx.R11),
                ("r12", ctx.R12),
                ("r13", ctx.R13),
                ("r14", ctx.R14),
                ("r15", ctx.R15),
            ],
        )
    };
    let registers: Vec<String> = regs
        .iter()
        .map(|(name, v)| {
            let v = *v as usize;
            let mut first = [0u8; 8];
            let what = describe(v).or_else(|| {
                // An object: its first word is its class's function table.
                (v > 0x10000 && am_memscan::SelfProcess.read(v, &mut first))
                    .then(|| describe(usize::from_le_bytes(first)))
                    .flatten()
                    .map(|d| format!("-> {d}"))
            });
            format!("{name:<3} {v:#018x} {}", what.unwrap_or_default())
                .trim_end()
                .to_owned()
        })
        .collect();
    let at = describe(addr).unwrap_or_else(|| format!("{addr:#x}"));
    let mut frames = Vec::new();
    // In pieces: a short thread's stack ends soon after `rsp`.
    let mut piece = [0u8; 0x100];
    'scan: for at in (rsp..rsp + 0x4000).step_by(piece.len()) {
        if !am_memscan::SelfProcess.read(at, &mut piece) {
            break;
        }
        for q in piece.as_chunks::<8>().0 {
            let v = u64::from_le_bytes(*q) as usize;
            if v > 0x10000
                && let Some(d) = describe(v)
            {
                frames.push(d);
                if frames.len() >= 48 {
                    break 'scan;
                }
            }
        }
    }
    let access = if code == 0xc000_0005 { params } else { None };
    if let Some(dir) = DIR.get() {
        let _ =
            am_shared::crash::write(dir, &exception_text(code, &at, access, &registers, &frames));
    }
    match Some(PREVIOUS.load(std::sync::atomic::Ordering::Acquire)).filter(|&p| p != 0) {
        Some(p) => {
            // SAFETY: the filter that was installed before ours.
            let prev: windows::Win32::System::Diagnostics::Debug::LPTOP_LEVEL_EXCEPTION_FILTER =
                unsafe { std::mem::transmute(p) };
            prev.map_or(0, |f| unsafe { f(info) })
        }
        // EXCEPTION_CONTINUE_SEARCH: the system's own handling.
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_reports_name_the_code_and_the_access() {
        let t = exception_text(
            0xc000_0005,
            "game.dll+0x1234",
            Some((true, 0x40)),
            &["rax 0x0000000000000040".into()],
            &["game.dll+0x99".into()],
        );
        assert!(t.contains("code: 0xc0000005 (access violation)"), "{t}");
        assert!(t.contains("at: game.dll+0x1234"));
        assert!(t.contains("writing address 0x40"));
        assert!(t.contains("registers:\n  rax 0x0000000000000040\n"));
        assert!(t.contains("  game.dll+0x99\n"));
    }
}
