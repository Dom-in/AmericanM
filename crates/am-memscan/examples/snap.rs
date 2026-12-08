//! Development aid, read-only: saves a range of a running process's memory
//! to a file (unreadable pages as zeros), for comparing snapshots.
//!
//! ```text
//! snap <pid> <start-hex> <len-hex> <out-file>
//! ```

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: snap <pid> <start-hex> <len-hex> <out-file>");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let (start, len) = (hex(&a[1]), hex(&a[2]));
    const PAGE: usize = 0x1000;
    let mut out = vec![0u8; len];
    for (i, chunk) in out.chunks_mut(PAGE).enumerate() {
        let _ = p.read(start + i * PAGE, chunk);
    }
    std::fs::write(&a[3], &out).expect("write");
}

#[cfg(not(windows))]
fn main() {}
