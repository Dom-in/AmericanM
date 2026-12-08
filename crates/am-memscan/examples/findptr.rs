//! Reverse-engineering aid: where in a running process a 64-bit value is
//! stored (for example, which tables hold a function's address).
//!
//! `findptr <pid> <hex value> [max]`
//!
//! Prints each address (16-byte aligned scan of every readable region,
//! 8-byte steps) and, when the value sits inside a run of values that look
//! like code pointers, nothing more: follow up with `dump`.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: findptr <pid> <hex value> [max]");
        std::process::exit(2);
    }
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let want = u64::from_str_radix(a[1].trim_start_matches("0x"), 16).expect("hex");
    let max: usize = a.get(2).map_or(50, |s| s.parse().expect("max"));
    let mut found = 0;
    let mut buf = vec![0u8; 1 << 20];
    for r in p.regions() {
        let (mut at, end) = (r.base, r.base + r.size);
        while at < end {
            let n = (end - at).min(buf.len());
            if p.read(at, &mut buf[..n]) {
                let (words, _) = buf[..n].as_chunks::<8>();
                for (i, w) in words.iter().enumerate() {
                    if u64::from_le_bytes(*w) == want {
                        println!("{:#x}", at + i * 8);
                        found += 1;
                        if found >= max {
                            return;
                        }
                    }
                }
            }
            at += n;
        }
    }
    if found == 0 {
        println!("not found");
    }
}

#[cfg(not(windows))]
fn main() {}
