//! Development aid, read-only: model infos in the running title (build
//! b99f876b).
//!
//! ```text
//! models <pid> <image-base-hex> <name-hash-hex>...   those models
//! models <pid> <image-base-hex> -count               models by type
//! ```
//!
//! The model pool (global 0x76d5c98, slot size 0x76d5ca0, in-use bits
//! 0x76d5cc0) holds a model info per slot; its name hash is at +0x60 and its
//! type in the low 3 bits of +0x99. For each named model prints the slot,
//! the info's address and its bytes from +0x40 to +0xc0.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: models <pid> <image-base-hex> <name-hash-hex>...|-count");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let image = hex(&a[1]);
    let u = |at: usize, n: usize| -> Option<u64> {
        let mut b = [0u8; 8];
        p.read(at, &mut b[..n]).then(|| u64::from_le_bytes(b))
    };
    let pool = u(image + 0x76d_5c98, 8).expect("pool") as usize;
    let size = u(image + 0x76d_5ca0, 4).expect("size") as usize;
    let bits = u(image + 0x76d_5cc0, 8).expect("bits") as usize;
    let mut all = Vec::new(); // (slot, info, name, type)
    for i in 0..0x10_0000usize {
        let Some(byte) = u(bits + i / 8, 1) else {
            break;
        };
        if byte >> (i % 8) & 1 == 0 {
            continue;
        }
        let Some(info) = u(pool + i * size, 8).map(|v| v as usize) else {
            break;
        };
        let name = u(info + 0x60, 4).unwrap_or(0) as u32;
        let ty = u(info + 0x99, 1).unwrap_or(0xff) as u8 & 7;
        all.push((i, info, name, ty));
    }
    if a[2] == "-count" {
        let mut by = std::collections::BTreeMap::<u8, usize>::new();
        for m in &all {
            *by.entry(m.3).or_default() += 1;
        }
        println!("{} models: {by:?}", all.len());
        return;
    }
    if a[2] == "-byte" {
        // models <pid> <base> -byte <offset-hex>: of the type 1 models, how
        // many have each value of the byte at that offset.
        let off = hex(&a[3]);
        let mut by = std::collections::BTreeMap::<u8, usize>::new();
        for m in all.iter().filter(|m| m.3 == 1) {
            *by.entry(u(m.1 + off, 1).unwrap_or(0) as u8).or_default() += 1;
        }
        println!("{by:x?}");
        return;
    }
    if a[2] == "-set" {
        // models <pid> <base> -set <offset-hex>: the type 1 models whose
        // qword at that offset is not 0 (how many, and the first few).
        let off = hex(&a[3]);
        let set: Vec<_> = all
            .iter()
            .filter(|m| m.3 == 1 && u(m.1 + off, 8).is_some_and(|v| v != 0))
            .collect();
        println!(
            "{} of {} set",
            set.len(),
            all.iter().filter(|m| m.3 == 1).count()
        );
        for m in set.iter().take(8) {
            println!("  {:#010x} slot {:#x}", m.2, m.0);
        }
        let unset: Vec<_> = all
            .iter()
            .filter(|m| m.3 == 1 && u(m.1 + off, 8) == Some(0))
            .take(4)
            .collect();
        for m in unset {
            println!("  unset: {:#010x} slot {:#x}", m.2, m.0);
        }
        return;
    }
    for h in &a[2..] {
        let want = hex(h) as u32;
        let Some(&(i, info, _, ty)) = all.iter().find(|m| m.2 == want) else {
            println!("{want:#010x}: not in the pool");
            continue;
        };
        println!("{want:#010x}: slot {i:#x} info {info:#x} type {ty}");
        let mut b = [0u8; 0x80];
        if p.read(info + 0x40, &mut b) {
            for (r, row) in b.chunks(16).enumerate() {
                let s: Vec<String> = row.iter().map(|x| format!("{x:02x}")).collect();
                println!("  +{:#04x} {}", 0x40 + r * 16, s.join(" "));
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {}
