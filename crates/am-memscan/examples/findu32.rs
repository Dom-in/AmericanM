//! Development aid, read-only: where a 32-bit value is stored in a running
//! process, at addresses with a given remainder modulo 16.
//!
//! ```text
//! findu32 <pid> <value-hex> <remainder-hex> [back-hex] [max]
//! ```
//!
//! Scans every readable committed region. For each hit prints the address
//! and, with `back`, the pointer stored at `address - back` (for example
//! an object's vtable when the value is a field at that offset).

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: findu32 <pid> <value-hex> <remainder-hex> [back-hex] [max]");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let value = hex(&a[1]) as u32;
    let rem = hex(&a[2]) % 16;
    let back = a.get(3).map(|s| hex(s));
    let max: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(200);
    let mut found = 0;
    for r in p.regions() {
        let (start, len) = (r.base, r.size);
        let mut buf = vec![0u8; len];
        if !p.read(start, &mut buf) {
            continue;
        }
        let first = (16 + rem - start % 16) % 16;
        let mut o = first;
        while o + 4 <= len {
            if u32::from_le_bytes(buf[o..o + 4].try_into().unwrap()) == value {
                let at = start + o;
                match back {
                    Some(b) if o >= b => {
                        let ptr = usize::from_le_bytes(buf[o - b..o - b + 8].try_into().unwrap());
                        println!("{at:#x} [-{b:#x}] = {ptr:#x}");
                    }
                    _ => println!("{at:#x}"),
                }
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
