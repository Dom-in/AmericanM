//! Development aid, read-only: where any of a set of 64-bit values is
//! stored in a running process, at addresses with a given remainder modulo
//! 16, with the pointer stored a given distance before each hit.
//!
//! ```text
//! findset <pid> <values-file> <remainder-hex> <back-hex> [max]
//! ```
//!
//! The file holds one hexadecimal value per line. For each hit prints the
//! address, the value and the pointer at `address - back` (for example the
//! vtable of the object whose field holds the value).

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    use std::collections::HashSet;
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: findset <pid> <values-file> <remainder-hex> <back-hex> [max]");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16);
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let values: HashSet<usize> = std::fs::read_to_string(&a[1])
        .expect("values file")
        .lines()
        .filter_map(|l| hex(l).ok())
        .collect();
    let rem = hex(&a[2]).expect("hex") % 16;
    let back = hex(&a[3]).expect("hex");
    let max: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(200);
    let mut found = 0;
    for r in p.regions() {
        let (start, len) = (r.base, r.size);
        let mut buf = vec![0u8; len];
        if !p.read(start, &mut buf) {
            continue;
        }
        let mut o = (16 + rem - start % 16) % 16;
        while o + 8 <= len {
            let v = usize::from_le_bytes(buf[o..o + 8].try_into().unwrap());
            if values.contains(&v) && o >= back {
                let ptr = usize::from_le_bytes(buf[o - back..o - back + 8].try_into().unwrap());
                println!("{:#x} {v:#x} [-{back:#x}] = {ptr:#x}", start + o);
                found += 1;
                if found >= max {
                    return;
                }
            }
            o += 16;
        }
    }
}

#[cfg(not(windows))]
fn main() {}
