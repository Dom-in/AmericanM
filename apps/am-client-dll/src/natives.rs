//! The script interpreter's native calls (build b99f876b only).
//!
//! Found with `hook::spy_entry` on a native handler (it named the caller)
//! and read in disassembly: the interpreter calls every native as
//! `handler(ctx)` from one place, `call r15` with `lea rcx, [rsp+0xa8]`
//! before it. The context holds the argument pointer at +0, the return
//! value pointer at +8 and the argument count at +0x10. Each handler
//! carries its own 64-bit hash in its code (written out when the count is
//! negative: `mov rcx, imm64; mov [rax], rcx`).
//!
//! For now this is a reverse-engineering aid: with `AMERICANM_NATIVE_LOG=1`
//! the call site goes through [`on_native`], which records the calls (to
//! logs/natives.log through [`take`]) and then calls the handler as before.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::hook;

/// `lea rcx, [rsp+0xa8]; vzeroupper; call r15`, then the call returns to
/// [`AFTER`].
const SITE: usize = 0x03de_7503;
const SITE_BYTES: [u8; 14] = [
    0x48, 0x8d, 0x8c, 0x24, 0xa8, 0x00, 0x00, 0x00, // lea rcx, [rsp+0xa8]
    0xc5, 0xf8, 0x77, // vzeroupper
    0x41, 0xff, 0xd7, // call r15
];
const AFTER: usize = SITE + SITE_BYTES.len();

/// How many calls are recorded at most (the log is for the first minutes).
const KEEP: usize = 200_000;

static IMAGE: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone)]
pub struct Call {
    /// The handler, as an RVA.
    pub handler: usize,
    pub argc: i32,
    /// The first arguments (8-byte slots), as far as `argc` says.
    pub args: Vec<u64>,
}

static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());
/// Whether calls are recorded (`AMERICANM_NATIVE_LOG=1`).
static RECORD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Experiments (`AMERICANM_NATIVE_FORCE=rva=value,...`): the first argument
/// of the handler at each RVA is replaced before the call.
static FORCE: std::sync::OnceLock<Vec<(usize, u64)>> = std::sync::OnceLock::new();
/// Experiments (`AMERICANM_NATIVE_SKIP=rva,...`): handlers not called at all
/// (their return value stays as the script left it).
pub static SKIP: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();

/// Parses `rva=value,...` (hex RVAs, decimal or 0x values).
pub fn parse_force(text: &str) -> Vec<(usize, u64)> {
    let num = |s: &str| {
        let s = s.trim();
        match s.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16).ok(),
            None => s.parse().ok(),
        }
    };
    text.split(',')
        .filter_map(|p| {
            let (r, v) = p.split_once('=')?;
            let r = r.trim();
            let rva = usize::from_str_radix(r.strip_prefix("0x").unwrap_or(r), 16).ok()?;
            Some((rva, num(v)?))
        })
        .collect()
}
static RECORDED: AtomicUsize = AtomicUsize::new(0);

/// The calls recorded since the last call.
pub fn take() -> Vec<Call> {
    CALLS
        .lock()
        .map(|mut c| std::mem::take(&mut *c))
        .unwrap_or_default()
}

/// A handler's hash, read from its code: the `mov rcx, imm64` followed by
/// `mov [rax], rcx` within its first bytes.
pub fn hash_of(code: &[u8]) -> Option<u64> {
    code.windows(13).find_map(|w| {
        (w[0] == 0x48 && w[1] == 0xb9 && w[10] == 0x48 && w[11] == 0x89 && w[12] == 0x08)
            .then(|| u64::from_le_bytes(w[2..10].try_into().unwrap()))
    })
}

/// The hash of the handler at `rva` in the running image.
pub fn hash_at(rva: usize) -> Option<u64> {
    use am_memscan::Memory;
    let mut code = [0u8; 0x200];
    am_memscan::SelfProcess
        .read(IMAGE.load(Ordering::Acquire) + rva, &mut code)
        .then(|| hash_of(&code))?
}

extern "C" fn on_native(ctx: usize, handler: usize) {
    if let Some(force) = FORCE.get() {
        let rva = handler.wrapping_sub(IMAGE.load(Ordering::Acquire));
        if let Some(&(_, v)) = force.iter().find(|(r, _)| *r == rva) {
            // SAFETY: the context the interpreter built; a native with an
            // argument has its first 8-byte slot at `argv`.
            unsafe {
                let argc = ((ctx + 0x10) as *const i32).read();
                let argv = (ctx as *const usize).read();
                if argc >= 1 && argv != 0 {
                    (argv as *mut u64).write_unaligned(v);
                }
            }
        }
    }
    if RECORD.load(Ordering::Relaxed) && RECORDED.fetch_add(1, Ordering::Relaxed) < KEEP {
        // SAFETY: the context the interpreter built for this call.
        let (argv, argc) = unsafe {
            (
                (ctx as *const usize).read(),
                ((ctx + 0x10) as *const i32).read(),
            )
        };
        let n = argc.clamp(0, 8) as usize;
        let args = (0..n)
            // SAFETY: `argc` slots of 8 bytes at `argv`.
            .map(|i| unsafe { ((argv + i * 8) as *const u64).read_unaligned() })
            .collect();
        if let Ok(mut c) = CALLS.lock() {
            c.push(Call {
                handler: handler.wrapping_sub(IMAGE.load(Ordering::Acquire)),
                argc,
                args,
            });
        }
    }
    if let Some(skip) = SKIP.get()
        && skip.contains(&handler.wrapping_sub(IMAGE.load(Ordering::Acquire)))
    {
        return;
    }
    // SAFETY: the call the interpreter was about to make.
    unsafe { std::mem::transmute::<usize, extern "C" fn(usize)>(handler)(ctx) };
}

/// Sends the interpreter's native calls through [`on_native`].
pub fn install(image: usize, record: bool, force: Vec<(usize, u64)>) -> Result<(), String> {
    IMAGE.store(image, Ordering::Release);
    RECORD.store(record, Ordering::Relaxed);
    let _ = FORCE.set(force);
    let site = image + SITE;
    // SAFETY: this build's code, read before it is changed.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, SITE_BYTES.len()) };
    if found != SITE_BYTES {
        return Err(format!("native call site at {SITE:#x} is not as expected"));
    }
    // lea rcx, [rsp+0xa8]; mov rdx, r15; mov rax, on_native; call rax;
    // jmp back. The stack is as the interpreter left it for its own call.
    let mut thunk = Vec::with_capacity(32);
    thunk.extend_from_slice(&SITE_BYTES[..8]);
    thunk.extend_from_slice(&[0x4c, 0x89, 0xfa]);
    thunk.extend_from_slice(&[0x48, 0xb8]);
    thunk.extend_from_slice(&(on_native as *const () as u64).to_le_bytes());
    thunk.extend_from_slice(&[0xff, 0xd0]);
    // SAFETY: the site was checked above; the interpreter has not run yet
    // (this is called when the title is mapped).
    unsafe { hook::patch_with_thunk(site, SITE_BYTES.len(), &thunk, image + AFTER) }
        .map_err(|e| format!("native call site: {e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn force_list_parses() {
        assert_eq!(
            parse_force("4a89720=1, 0x4a89780=0x2,bad,4a897e0=x"),
            vec![(0x4a8_9720, 1), (0x4a8_9780, 2)]
        );
    }

    #[test]
    fn finds_the_hash_in_a_handler() {
        // From build b99f876b's end-loading-screen handler.
        let code = [
            0x48, 0x8b, 0x01, 0x48, 0xb9, 0x81, 0x62, 0xe8, 0x03, 0x20, 0x25, 0x79, 0x77, 0x48,
            0x89, 0x08, 0xeb, 0xcd,
        ];
        assert_eq!(hash_of(&code), Some(0x7779_2520_03e8_6281));
        assert_eq!(hash_of(&[0x90; 32]), None);
    }
}
