//! Development aid, read-only: the entries of a pointer array in a running
//! process whose objects have a given vtable.
//!
//! ```text
//! pool <pid> <array-hex> <count> <vtable-hex> [offset-hex]
//! ```
//!
//! For each of the `count` pointers at `array`, reads the object it points
//! to; when the object's first pointer is `vtable`, prints the index, the
//! object's address and (optionally) the 64-bit value at `offset` in it.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: pool <pid> <array-hex> <count> <vtable-hex> [offset-hex]");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let (array, count, vtable) = (
        hex(&a[1]),
        a[2].parse::<usize>().expect("count"),
        hex(&a[3]),
    );
    let off = a.get(4).map(|s| hex(s));
    let q = |at: usize| {
        let mut v = [0u8; 8];
        p.read(at, &mut v).then(|| usize::from_le_bytes(v))
    };
    for i in 0..count {
        let Some(obj) = q(array + i * 8).filter(|o| *o != 0) else {
            continue;
        };
        if q(obj) != Some(vtable) {
            continue;
        }
        match off {
            Some(o) => println!("{i:#x} {obj:#x} +{o:#x} = {:#x}", q(obj + o).unwrap_or(0)),
            None => println!("{i:#x} {obj:#x}"),
        }
    }
}

#[cfg(not(windows))]
fn main() {}
