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
    /// For watched handlers: the first return slot after the call, and
    /// 0x100 bytes behind each argument that points at readable memory.
    pub ret: Option<u64>,
    pub derefs: Vec<Deref>,
}

/// Handlers recorded on every call, with return values and what their
/// pointer arguments point at (`AMERICANM_NATIVE_WATCH=rva,...`).
pub static WATCH: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();

/// Calls recorded when an argument's low 32 bits is one of these
/// (`AMERICANM_NATIVE_ARGS=hex,...`): which handlers take a given hash.
pub static ARGS: std::sync::OnceLock<std::collections::HashSet<u32>> = std::sync::OnceLock::new();

/// Whether any argument of the call at `ctx` is in [`ARGS`], or is in the
/// first 0x100 bytes behind an argument that points at something (popup
/// natives take a struct with the text keys in it).
fn has_arg(ctx: usize, set: &std::collections::HashSet<u32>) -> bool {
    use am_memscan::Memory;
    // SAFETY: the context the interpreter built for this call.
    let args: Vec<u64> = unsafe {
        let argv = (ctx as *const usize).read();
        let argc = ((ctx + 0x10) as *const i32).read().clamp(0, 16) as usize;
        if argv == 0 {
            return false;
        }
        (0..argc)
            .map(|i| ((argv + i * 8) as *const u64).read_unaligned())
            .collect()
    };
    args.iter().any(|&a| {
        if set.contains(&(a as u32)) {
            return true;
        }
        let mut b = [0u8; 0x100];
        (0x1_0000_0000..0x7fff_ffff_0000).contains(&a)
            && am_memscan::SelfProcess.read(a as usize, &mut b)
            && b.as_chunks::<4>()
                .0
                .iter()
                .any(|w| set.contains(&u32::from_le_bytes(*w)))
    })
}

/// Arguments, and 0x100 bytes behind each that points at readable memory.
/// Bytes behind an argument: (argument index, bytes).
type Deref = (usize, Vec<u8>);

fn capture(ctx: usize) -> (i32, Vec<u64>, Vec<Deref>) {
    use am_memscan::Memory;
    // SAFETY: the context the interpreter built for this call.
    let (argv, argc) = unsafe {
        (
            (ctx as *const usize).read(),
            ((ctx + 0x10) as *const i32).read(),
        )
    };
    let n = argc.clamp(0, 16) as usize;
    let args: Vec<u64> = (0..n)
        // SAFETY: `argc` slots of 8 bytes at `argv`.
        .map(|i| unsafe { ((argv + i * 8) as *const u64).read_unaligned() })
        .collect();
    let derefs = args
        .iter()
        .enumerate()
        .filter(|(_, a)| (0x10000..0x7fff_ffff_0000).contains(*a))
        .filter_map(|(i, a)| {
            let mut b = vec![0u8; 0x100];
            am_memscan::SelfProcess
                .read(*a as usize, &mut b)
                .then_some((i, b))
        })
        .collect();
    (argc, args, derefs)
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
/// Handlers left out when a game script calls them (see [`mute`]).
static MUTED: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();

/// From now on the natives at `rvas` do nothing when a game script calls
/// them, and the script gets 0 back. [`call`] still reaches them. Once.
pub fn mute(rvas: Vec<usize>) {
    let _ = MUTED.set(rvas);
}
static RECORDED: AtomicUsize = AtomicUsize::new(0);
/// With `AMERICANM_NATIVE_LOG=new`: only the first call of each handler is
/// recorded, so the log is a timeline of when the game starts using each
/// native (a popup appearing shows up as the handlers it needs).
static FIRSTS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SEEN: Mutex<Option<std::collections::HashSet<usize>>> = Mutex::new(None);

/// Whether this is the first call of `rva` (and remembers it).
fn first_call(rva: usize) -> bool {
    SEEN.lock()
        .map(|mut s| s.get_or_insert_with(Default::default).insert(rva))
        .unwrap_or(false)
}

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

/// A native call of ours, made on a script thread (see [`call`]).
struct Job {
    rva: usize,
    args: Vec<u64>,
    done: std::sync::mpsc::Sender<[u64; 4]>,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Calls the native whose handler is at `rva` with `args` (8-byte slots),
/// on the next script thread that calls any native (natives expect to run
/// there). Returns the first 32 bytes of the result, or `None` if no
/// script ran within two seconds or the hook is not in.
pub fn call(rva: usize, args: &[u64]) -> Option<[u64; 4]> {
    if IMAGE.load(Ordering::Acquire) == 0 || args.len() > 32 {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    JOBS.lock().ok()?.push(Job {
        rva,
        args: args.to_vec(),
        done: tx,
    });
    PENDING.store(true, Ordering::Release);
    rx.recv_timeout(std::time::Duration::from_secs(2)).ok()
}

/// Calls the native at `rva` once per argument list, all on one script
/// thread visit (in chunks, so no single native call is held up long).
/// Returns how many calls ran.
pub fn call_each(rva: usize, calls: &[Vec<u64>]) -> usize {
    const CHUNK: usize = 512;
    let mut ran = 0;
    for chunk in calls.chunks(CHUNK) {
        if IMAGE.load(Ordering::Acquire) == 0 {
            break;
        }
        let mut waits = Vec::with_capacity(chunk.len());
        if let Ok(mut jobs) = JOBS.lock() {
            for args in chunk.iter().filter(|a| a.len() <= 32) {
                let (tx, rx) = std::sync::mpsc::channel();
                jobs.push(Job {
                    rva,
                    args: args.clone(),
                    done: tx,
                });
                waits.push(rx);
            }
        }
        PENDING.store(true, Ordering::Release);
        for rx in waits {
            if rx.recv_timeout(std::time::Duration::from_secs(2)).is_err() {
                return ran;
            }
            ran += 1;
        }
    }
    ran
}

/// An argument of an experiment call (`AMERICANM_NATIVE_CALL`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Arg {
    Raw(u64),
    /// The player's position on an axis (0 x, 1 y, 2 z) plus an offset, as
    /// the bits of an f32.
    Pos(usize, f32),
    /// The player's x and y plus offsets, packed into one slot (x low, y
    /// high), as vector arguments come.
    PosXY(f32, f32),
    /// A float, as its bits.
    Float(f32),
    /// A pointer to one of our zeroed 4 KiB buffers (`buf0`..`buf3`), for
    /// arguments that are addresses of the caller's structs.
    Buf(usize),
}

static BUFS: Mutex<[[u64; 512]; 4]> = Mutex::new([[0; 512]; 4]);

/// The first words of buffer `i` (after a call wrote to it).
pub fn buf_words(i: usize, n: usize) -> Vec<u64> {
    BUFS.lock()
        .map(|b| b[i.min(3)][..n.min(512)].to_vec())
        .unwrap_or_default()
}

/// Sets word `w` of buffer `i` (before a call reads it).
pub fn set_buf_word(i: usize, w: usize, v: u64) {
    if let Ok(mut b) = BUFS.lock() {
        b[i.min(3)][w.min(511)] = v;
    }
}

/// Parses `rva:arg,arg;rva:...`: hex RVA; arguments are hex (`0x..`),
/// decimal integers, floats (`1.5f`), or `x`, `y`, `z` with an optional
/// `+n`/`-n` (the player's position), `xy+dx+dy` (x and y packed into one
/// slot) or `buf0`..`buf3`. Hex wins over the float suffix: `0x2f` is hex.
pub fn parse_calls(spec: &str) -> Vec<(usize, Vec<Arg>)> {
    spec.split(';')
        .filter_map(|c| {
            let (rva, args) = c.split_once(':').unwrap_or((c, ""));
            let rva = rva.trim();
            let rva = usize::from_str_radix(rva.strip_prefix("0x").unwrap_or(rva), 16).ok()?;
            let args = args
                .split(',')
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map(|a| {
                    if let Some(rest) = a.strip_prefix("xy") {
                        // `xy`, `xy+dx`, `xy+dx+dy` (signed offsets).
                        let mut offs = [0.0f32; 2];
                        let nums: Vec<f32> = rest
                            .replace('-', " -")
                            .replace('+', " ")
                            .split_whitespace()
                            .filter_map(|n| n.parse().ok())
                            .collect();
                        for (o, n) in offs.iter_mut().zip(nums) {
                            *o = n;
                        }
                        return Some(Arg::PosXY(offs[0], offs[1]));
                    }
                    let axis = match a.as_bytes()[0] {
                        b'x' => Some(0),
                        b'y' => Some(1),
                        b'z' => Some(2),
                        _ => None,
                    };
                    if let Some(axis) = axis {
                        let off = a[1..].trim_start_matches('+').parse::<f32>().unwrap_or(0.0);
                        return Some(Arg::Pos(axis, off));
                    }
                    if let Some(i) = a.strip_prefix("buf").and_then(|d| d.parse::<usize>().ok()) {
                        return (i < 4).then_some(Arg::Buf(i));
                    }
                    if let Some(h) = a.strip_prefix("0x") {
                        return u64::from_str_radix(h, 16).ok().map(Arg::Raw);
                    }
                    if let Some(f) = a.strip_suffix('f') {
                        return f.parse().ok().map(Arg::Float);
                    }
                    a.parse::<i64>().ok().map(|v| Arg::Raw(v as u64))
                })
                .collect::<Option<Vec<_>>>()?;
            Some((rva, args))
        })
        .collect()
}

/// The 8-byte slots for `args` with the player at `pos`.
pub fn slots(args: &[Arg], pos: [f32; 3]) -> Vec<u64> {
    args.iter()
        .map(|a| match *a {
            Arg::Raw(v) => v,
            Arg::Pos(i, off) => u64::from((pos[i] + off).to_bits()),
            Arg::Float(f) => u64::from(f.to_bits()),
            Arg::PosXY(dx, dy) => {
                u64::from((pos[0] + dx).to_bits()) | u64::from((pos[1] + dy).to_bits()) << 32
            }
            Arg::Buf(i) => BUFS.lock().map_or(0, |mut b| b[i].as_mut_ptr() as u64),
        })
        .collect()
}

/// Runs the queued calls (on the script thread that just made a call).
fn run_jobs() {
    let jobs = JOBS
        .lock()
        .map(|mut j| std::mem::take(&mut *j))
        .unwrap_or_default();
    PENDING.store(false, Ordering::Release);
    let image = IMAGE.load(Ordering::Acquire);
    for job in jobs {
        let mut argv = [0u64; 32];
        argv[..job.args.len()].copy_from_slice(&job.args);
        let mut ret = [0u64; 4];
        // The context the interpreter builds: arguments at +0, the result
        // at +8, the count at +0x10; the rest zero.
        let mut ctx = [0u64; 32];
        ctx[0] = argv.as_mut_ptr() as u64;
        ctx[1] = ret.as_mut_ptr() as u64;
        ctx[2] = job.args.len() as u64;
        // SAFETY: a handler of this build called as the interpreter calls
        // it, from a script thread; the caller of [`call`] chose it.
        unsafe {
            std::mem::transmute::<usize, extern "C" fn(usize)>(image + job.rva)(
                ctx.as_mut_ptr() as usize
            )
        };
        let _ = job.done.send(ret);
    }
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
    let rva = handler.wrapping_sub(IMAGE.load(Ordering::Acquire));
    let watched = WATCH.get().is_some_and(|w| w.contains(&rva))
        || ARGS.get().is_some_and(|s| has_arg(ctx, s));
    let recording = RECORD.load(Ordering::Relaxed)
        && if FIRSTS_ONLY.load(Ordering::Relaxed) {
            first_call(rva)
        } else {
            RECORDED.fetch_add(1, Ordering::Relaxed) < KEEP
        };
    if watched || recording {
        let (argc, args, derefs) = capture(ctx);
        let derefs = if watched { derefs } else { Vec::new() };
        if let Ok(mut c) = CALLS.lock() {
            c.push(Call {
                handler: rva,
                argc,
                args,
                ret: None,
                derefs,
            });
        }
    }
    if let Some(skip) = SKIP.get()
        && skip.contains(&rva)
    {
        return;
    }
    if MUTED.get().is_some_and(|m| m.contains(&rva)) {
        // SAFETY: the return slot the interpreter gave this call.
        unsafe {
            let r = ((ctx + 8) as *const usize).read() as *mut u64;
            if !r.is_null() {
                r.write_unaligned(0);
            }
        }
        if PENDING.load(Ordering::Acquire) {
            run_jobs();
        }
        return;
    }
    // SAFETY: the call the interpreter was about to make.
    unsafe { std::mem::transmute::<usize, extern "C" fn(usize)>(handler)(ctx) };
    if watched {
        // SAFETY: the return slot the interpreter gave this call.
        let ret = unsafe {
            let r = ((ctx + 8) as *const usize).read();
            (r != 0).then(|| (r as *const u64).read_unaligned())
        };
        if let Ok(mut c) = CALLS.lock()
            && let Some(last) = c.iter_mut().rev().find(|c| c.handler == rva)
        {
            last.ret = ret;
        }
    }
    if PENDING.load(Ordering::Acquire) {
        run_jobs();
    }
}

/// Sends the interpreter's native calls through [`on_native`].
pub fn install(
    image: usize,
    record: bool,
    firsts_only: bool,
    force: Vec<(usize, u64)>,
) -> Result<(), String> {
    IMAGE.store(image, Ordering::Release);
    RECORD.store(record, Ordering::Relaxed);
    FIRSTS_ONLY.store(firsts_only, Ordering::Relaxed);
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
    fn call_specs() {
        let c = parse_calls("4a80260:0x8000002f,1.5f,xy+6-2,z+1,buf1,-3");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].0, 0x4a80260);
        let s = slots(&c[0].1, [10.0, 20.0, 30.0]);
        assert_eq!(s[0], 0x8000_002f);
        assert_eq!(s[1], u64::from(1.5f32.to_bits()));
        assert_eq!(
            s[2],
            u64::from(16.0f32.to_bits()) | u64::from(18.0f32.to_bits()) << 32
        );
        assert_eq!(s[3], u64::from(31.0f32.to_bits()));
        assert_eq!(s[5], (-3i64) as u64);
    }

    #[test]
    fn experiment_calls_parse_and_fill_the_position() {
        let c = parse_calls("4504730:0x0a1b6cbe; 4bc8f60:0xa1b6cbe,x+3,y,z-1,1.5f,0,1");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], (0x450_4730, vec![Arg::Raw(0x0a1b_6cbe)]));
        let s = slots(&c[1].1, [10.0, 20.0, 5.0]);
        assert_eq!(s[1], u64::from(13.0f32.to_bits()));
        assert_eq!(s[3], u64::from(4.0f32.to_bits()));
        assert_eq!(s[4], u64::from(1.5f32.to_bits()));
        assert_eq!(&s[5..], &[0, 1]);
        assert!(parse_calls("zz:1").is_empty());
    }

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
