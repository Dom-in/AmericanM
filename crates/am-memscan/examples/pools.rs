//! Development aid, read-only: what the title's entity pools hold.
//!
//! ```text
//! pools <pid> <image-base-hex> <global-rva-hex>...
//! ```
//!
//! Each global points at a pool laid out as the vehicle pool is (storage at
//! +0, element size at +8, capacity at +0xc, per-slot flags at +0x28, the
//! "used" bits at +0x30). Prints the header and, of the used elements, how
//! many there are of each entity type (the byte at +0x30: 2 vehicle,
//! 3 character), by class, with the first element's address and model name hash (archetype at +0x20, its name at +0x60).

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    use std::collections::BTreeMap;
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: pools <pid> <image-base-hex> <global-rva-hex>...");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let image = hex(&a[1]);
    // POOLS_NEAR=x,y,r: also list the elements within r metres of (x, y).
    let near: Option<(f32, f32, f32)> = std::env::var("POOLS_NEAR").ok().map(|v| {
        let n: Vec<f32> = v
            .split(',')
            .map(|s| s.trim().parse().expect("x,y,r"))
            .collect();
        (n[0], n[1], n[2])
    });
    let u = |at: usize, n: usize| -> Option<u64> {
        let mut b = [0u8; 8];
        p.read(at, &mut b[..n]).then(|| u64::from_le_bytes(b))
    };
    for g in &a[2..] {
        let rva = hex(g);
        let Some(pool) = u(image + rva, 8).filter(|p| *p != 0).map(|p| p as usize) else {
            println!("{rva:#x}: no pool");
            continue;
        };
        let (Some(storage), Some(size), Some(cap), Some(flags), Some(used)) = (
            u(pool, 8),
            u(pool + 8, 4),
            u(pool + 0xc, 4),
            u(pool + 0x28, 8),
            u(pool + 0x30, 4),
        ) else {
            println!("{rva:#x}: pool {pool:#x} unreadable");
            continue;
        };
        println!(
            "{rva:#x}: pool {pool:#x} storage {storage:#x} size {size:#x} capacity {cap} flags {flags:#x} used-bits {used:#x}"
        );
        if storage == 0 || flags == 0 || used == 0 || size == 0 || size > 0x10000 {
            continue;
        }
        let mut types: BTreeMap<(u8, u64), (usize, usize, u64)> = BTreeMap::new();
        for i in 0..(cap as usize).min(0x2_0000) {
            let Some(f) = u(flags as usize + i * 4, 4) else {
                break;
            };
            if f & used != used {
                continue;
            }
            let e = storage as usize + i * size as usize;
            let t = u(e + 0x30, 1).unwrap_or(0xff) as u8;
            let class = u(e, 8).unwrap_or(0);
            let model = u(e + 0x20, 8)
                .and_then(|m| u(m as usize + 0x60, 4))
                .unwrap_or(0);
            if let Some((x, y, r)) = near {
                // Position row at +0x70, local to a 32 m cell numbered in
                // the fourth lane.
                let (Some(lx), Some(ly), Some(lz), Some(cell)) = (
                    u(e + 0x70, 4),
                    u(e + 0x74, 4),
                    u(e + 0x78, 4),
                    u(e + 0x7c, 4),
                ) else {
                    continue;
                };
                let wx = f32::from(cell as u16 as i16) * 32.0 + f32::from_bits(lx as u32);
                let wy = f32::from((cell >> 16) as u16 as i16) * 32.0 + f32::from_bits(ly as u32);
                let d = ((wx - x).powi(2) + (wy - y).powi(2)).sqrt();
                if d < r {
                    let mtype = u(e + 0x20, 8)
                        .and_then(|m| u(m as usize + 0x99, 1))
                        .unwrap_or(0xff);
                    println!(
                        "    {e:#x} type {t} model {model:#010x} (model type {}) at ({wx:.1}, {wy:.1}, {:.1}) {d:.1} m",
                        mtype & 7,
                        f32::from_bits(lz as u32)
                    );
                }
            }
            let entry = types.entry((t, class)).or_insert((0, e, model));
            entry.0 += 1;
        }
        for ((t, class), (n, first, model)) in types {
            let rel = (class as usize).wrapping_sub(image);
            println!(
                "  type {t} class rva {rel:#x}: {n} used, first {first:#x} (model {model:#010x})"
            );
        }
    }
}

#[cfg(not(windows))]
fn main() {}
