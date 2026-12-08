//! Development aid, read-only: the used slots of an array in the running
//! title, with a look at what each slot's first pointer points to.
//!
//! ```text
//! slots <pid> <address-hex> <count> <stride-hex> [peek-bytes]
//! ```
//!
//! A slot is used when its first 8 bytes are not zero. For each, prints the
//! slot's bytes and, if the first word points somewhere readable, the first
//! `peek-bytes` (default 64) there as hex and text.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: slots <pid> <address-hex> <count> <stride-hex> [peek-bytes]");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let (at, count, stride) = (
        hex(&a[1]),
        a[2].parse::<usize>().expect("count"),
        hex(&a[3]),
    );
    let peek: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(64);
    let show = |b: &[u8]| -> (String, String) {
        (
            b.iter()
                .map(|x| format!("{x:02x}"))
                .collect::<Vec<_>>()
                .join(""),
            b.iter()
                .map(|&x| {
                    if (0x20..0x7f).contains(&x) {
                        x as char
                    } else {
                        '.'
                    }
                })
                .collect(),
        )
    };
    let mut used = 0;
    for i in 0..count {
        let mut s = vec![0u8; stride];
        if !p.read(at + i * stride, &mut s) {
            continue;
        }
        let first = u64::from_le_bytes(s[..8].try_into().unwrap());
        if first == 0 {
            continue;
        }
        used += 1;
        let (h, _) = show(&s);
        println!("[{i}] {h}");
        let mut t = vec![0u8; peek];
        if p.read((first & !0xf) as usize, &mut t) {
            let (h, txt) = show(&t);
            println!("     -> {h}\n        {txt}");
        }
    }
    println!("{used} used");
}

#[cfg(not(windows))]
fn main() {}
