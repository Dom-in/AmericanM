//! Development aid: a sampling profiler for the running title, to find
//! which code is busy (for example the script interpreter) without symbols.
//!
//! ```text
//! sample <pid> <image-base-hex> <image-file> [samples] [interval-ms]
//! ```
//!
//! Each sample pauses every thread of the process for a moment, reads its
//! instruction pointer and the top 16 KiB of its stack, and resumes it.
//! Return addresses (stack words that point into the image right after a
//! `call`) are counted per thread, so a frame that is on a thread's stack
//! in most samples stands out. Prints, per busy thread, the most frequent
//! return addresses as RVAs with the call before each. Reads only; the
//! threads run on after each sample.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    use std::collections::HashMap;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_FLAGS, GetThreadContext};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Threading::{
        OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
        THREAD_SUSPEND_RESUME,
    };

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: sample <pid> <image-base-hex> <image-file> [samples] [interval-ms]");
        std::process::exit(2);
    }
    let pid: u32 = args[0].parse().expect("pid");
    let base = usize::from_str_radix(args[1].trim_start_matches("0x"), 16).expect("base");
    let file = std::fs::read(&args[2]).expect("image file");
    let samples: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(200);
    let interval: u64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(20);
    let p = Process::open(pid).expect("open process");
    let size = {
        let mut h = [0u8; 0x400];
        assert!(p.read(base, &mut h), "image header");
        let nt = u32::from_le_bytes(h[0x3c..0x40].try_into().unwrap()) as usize;
        u32::from_le_bytes(h[nt + 0x50..nt + 0x54].try_into().unwrap()) as usize
    };
    let in_image = |a: u64| (base as u64..(base + size) as u64).contains(&a);
    // Section lookup in the file for "is there a call right before this".
    let sec = |rva: usize| -> Option<usize> {
        let b = &file;
        let u = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize;
        let pe = u(0x3c);
        let n = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
        let opt = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
        (0..n).find_map(|i| {
            let s = pe + 24 + opt + i * 40;
            let exec = u(s + 36) & 0x2000_0000 != 0;
            let (vs, va, raw) = (u(s + 8), u(s + 12), u(s + 20));
            (exec && (va..va + vs).contains(&rva)).then(|| raw + rva - va)
        })
    };
    let after_call = |rva: usize| -> bool {
        let Some(o) = sec(rva) else { return false };
        let b = &file;
        (o >= 5 && b[o - 5] == 0xe8)
            || (o >= 6 && b[o - 6] == 0xff && b[o - 5] & 0x38 == 0x10)
            || (o >= 2 && b[o - 2] == 0xff && b[o - 1] & 0xf8 == 0xd0)
            || (o >= 3 && b[o - 3] == 0xff && b[o - 2] & 0x38 == 0x10)
            || (o >= 7 && b[o - 7] == 0xff && b[o - 6] & 0x38 == 0x10)
            || (o >= 3 && b[o - 3] == 0x41 && b[o - 2] == 0xff)
    };

    // thread id -> (samples seen, rip counts, return-address counts)
    type Counts = HashMap<usize, u32>;
    let mut per: HashMap<u32, (u32, Counts, Counts)> = HashMap::new();
    for _ in 0..samples {
        // SAFETY: snapshot and thread handles are used and closed here.
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
                continue;
            };
            let mut te = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut ok = Thread32First(snap, &mut te).is_ok();
            while ok {
                if te.th32OwnerProcessID == pid
                    && let Ok(h) = OpenThread(
                        THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                        false,
                        te.th32ThreadID,
                    )
                {
                    if SuspendThread(h) != u32::MAX {
                        let mut ctx = CONTEXT {
                            ContextFlags: CONTEXT_FLAGS(0x0010_0003), // CONTROL | INTEGER (AMD64)
                            ..Default::default()
                        };
                        let got = GetThreadContext(h, &mut ctx).is_ok();
                        let mut stack = vec![0u8; 16 * 1024];
                        let read = got && p.read(ctx.Rsp as usize, &mut stack[..])
                            || got && p.read(ctx.Rsp as usize, &mut stack[..4096]);
                        ResumeThread(h);
                        if got {
                            let e = per.entry(te.th32ThreadID).or_default();
                            e.0 += 1;
                            if in_image(ctx.Rip) {
                                *e.1.entry(ctx.Rip as usize - base).or_default() += 1;
                            }
                            if read {
                                let mut seen = std::collections::HashSet::new();
                                for w in stack.as_chunks::<8>().0 {
                                    let a = u64::from_le_bytes(*w);
                                    if in_image(a) {
                                        let rva = a as usize - base;
                                        if after_call(rva) && seen.insert(rva) {
                                            *e.2.entry(rva).or_default() += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let _ = CloseHandle(h);
                }
                ok = Thread32Next(snap, &mut te).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        std::thread::sleep(std::time::Duration::from_millis(interval));
    }
    let mut threads: Vec<_> = per.into_iter().collect();
    threads.sort_by_key(|(_, (_, rips, _))| std::cmp::Reverse(rips.values().sum::<u32>()));
    for (tid, (n, rips, rets)) in threads {
        let busy: u32 = rips.values().sum();
        if busy == 0 {
            continue;
        }
        println!("thread {tid}: {n} samples, {busy} in the image");
        let mut r: Vec<_> = rips.into_iter().collect();
        r.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (rva, c) in r.iter().take(6) {
            println!("  rip {rva:#x} x{c}");
        }
        let mut r: Vec<_> = rets.into_iter().collect();
        r.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (rva, c) in r.iter().take(25) {
            println!("  ret {rva:#x} x{c}");
        }
    }
}

#[cfg(not(windows))]
fn main() {}
