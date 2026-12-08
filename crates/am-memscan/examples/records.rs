//! Development aid, read-only: groups fixed-size records in a running
//! process by their first pointer (a vtable, for C++ objects).
//!
//! ```text
//! records <pid> <start-hex> <len-hex> <stride-hex> [byte-offset-hex]
//! records <pid> <start-hex> <len-hex> <stride-hex> *     (pointer arrays)
//! ```
//!
//! Reads `len` bytes from `start` and, for each `stride`-sized record,
//! takes the pointer at +0 and (optionally) the byte at the given offset.
//! Prints each distinct (pointer, byte) with how many records have it and
//! the address of the first. With `*` each record is a pointer to
//! an object, grouped by the object's first pointer instead.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    use std::collections::BTreeMap;
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: records <pid> <start-hex> <len-hex> <stride-hex> [byte-offset-hex]");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let (start, len, stride) = (hex(&a[1]), hex(&a[2]), hex(&a[3]));
    let deref = a.get(4).is_some_and(|s| s == "*");
    let byte = a.get(4).filter(|_| !deref).map(|s| hex(s));
    let mut seen: BTreeMap<(usize, u8), (usize, usize)> = BTreeMap::new();
    let mut rec = vec![0u8; stride];
    let mut at = start;
    while at + stride <= start + len {
        if p.read(at, &mut rec) {
            let mut ptr = usize::from_le_bytes(rec[..8].try_into().unwrap());
            if deref {
                let mut v = [0u8; 8];
                ptr = if ptr != 0 && p.read(ptr, &mut v) {
                    usize::from_le_bytes(v)
                } else {
                    0
                };
            }
            let b = byte.map_or(0, |o| rec[o]);
            if ptr != 0 {
                let e = seen.entry((ptr, b)).or_insert((0, at));
                e.0 += 1;
            }
        }
        at += stride;
    }
    for ((ptr, b), (n, first)) in seen {
        println!("{ptr:#x} byte {b:#04x}: {n} (first {first:#x})");
    }
}

#[cfg(not(windows))]
fn main() {}
