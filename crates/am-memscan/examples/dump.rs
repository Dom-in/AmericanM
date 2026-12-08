//! Development aid, read-only: hex and text dump of the running title.
//!
//! ```text
//! dump <pid> <image-base-hex> <rva-hex> <len> [*]      bytes at image + rva
//! dump <pid> <image-base-hex> <rva-hex> <len> * <off>  bytes at [image + rva] + off
//! dump <pid> - <address-hex> <len>                     bytes at an address
//! ```

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: dump <pid> <image-base-hex|-> <rva-hex> <len> [* [off-hex]]");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let mut at = if a[1] == "-" {
        hex(&a[2])
    } else {
        hex(&a[1]) + hex(&a[2])
    };
    let len: usize = a[3].parse().expect("len");
    if a.get(4).is_some_and(|s| s == "*") {
        let mut w = [0u8; 8];
        assert!(p.read(at, &mut w), "pointer unreadable");
        at = u64::from_le_bytes(w) as usize + a.get(5).map_or(0, |s| hex(s));
        println!("-> {at:#x}");
    }
    let mut buf = vec![0u8; len];
    if !p.read(at, &mut buf) {
        println!("unreadable");
        return;
    }
    for (i, row) in buf.chunks(16).enumerate() {
        let h: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
        let t: String = row
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("{:#014x}  {:<48} {t}", at + i * 16, h.join(" "));
    }
}

#[cfg(not(windows))]
fn main() {}
