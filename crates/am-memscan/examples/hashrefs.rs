//! Development aid, read-only: who holds the hashes of the loaded script
//! programs (to find the title's script threads).
//!
//! ```text
//! hashrefs <pid> <image-base-hex> <pool-address-hex> <slots> <stride-hex> <hash-offset-hex>
//! ```
//!
//! Reads every used slot of the script store's pool (first word: the
//! program object), takes the u32 at `hash-offset` of each program, then
//! scans all writable memory for those values. Each hit is attributed to
//! the closest pointer into the image found at most 0x400 bytes before it
//! (an object's vtable, usually), and hits are grouped by
//! `(vtable, distance)`. A group with about as many members as there are
//! running scripts, each with a different hash, is the thread class.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process};
    use std::collections::{HashMap, HashSet};
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 6 {
        eprintln!("usage: hashrefs <pid> <image-base> <pool> <slots> <stride> <hash-offset>");
        std::process::exit(2);
    }
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let p = Process::open(a[0].parse().expect("pid")).expect("open");
    let (base, pool, slots, stride, off) = (
        hex(&a[1]),
        hex(&a[2]),
        a[3].parse::<usize>().unwrap(),
        hex(&a[4]),
        hex(&a[5]),
    );
    let mut h = [0u8; 0x400];
    p.read(base, &mut h);
    let nt = u32::from_le_bytes(h[0x3c..0x40].try_into().unwrap()) as usize;
    let mut s = [0u8; 4];
    p.read(base + nt + 0x50, &mut s);
    let size = u32::from_le_bytes(s) as usize;
    let mut programs: HashMap<u32, usize> = HashMap::new();
    for i in 0..slots {
        let mut w = [0u8; 8];
        if !p.read(pool + i * stride, &mut w) {
            continue;
        }
        let prog = (u64::from_le_bytes(w) & !0xf) as usize;
        if prog == 0 {
            continue;
        }
        // A program starts with its vtable, in the image; free-list
        // entries hold small numbers instead.
        let mut vt = [0u8; 8];
        let in_image = p.read(prog, &mut vt)
            && (base..base + size).contains(&(u64::from_le_bytes(vt) as usize));
        let mut hb = [0u8; 4];
        if in_image && p.read(prog + off, &mut hb) {
            programs.insert(u32::from_le_bytes(hb), prog);
        }
    }
    println!("{} program hashes", programs.len());
    let prog_set: HashSet<usize> = programs.values().copied().collect();
    // (vtable rva, distance) -> hit addresses and hashes
    let mut groups: HashMap<(usize, usize), Vec<(usize, u32)>> = HashMap::new();
    for r in p.regions() {
        let mut buf = vec![0u8; r.size];
        if !p.read(r.base, &mut buf) {
            continue;
        }
        for i in (0..r.size.saturating_sub(4)).step_by(4) {
            let v = u32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
            if !programs.contains_key(&v) {
                continue;
            }
            let at = r.base + i;
            // Skip the programs themselves.
            if prog_set.contains(&(at - off)) {
                continue;
            }
            let lo = i.saturating_sub(0x400) & !7;
            let mut owner = None;
            let mut j = i & !7;
            while j >= lo && j + 8 <= buf.len() {
                let q = u64::from_le_bytes(buf[j..j + 8].try_into().unwrap()) as usize;
                if (base..base + size).contains(&q) {
                    owner = Some((q - base, i - j));
                    break;
                }
                if j == 0 {
                    break;
                }
                j -= 8;
            }
            let key = owner.unwrap_or((0, 0));
            groups.entry(key).or_default().push((at, v));
        }
    }
    let mut g: Vec<_> = groups.into_iter().collect();
    g.sort_by_key(|(_, v)| std::cmp::Reverse(v.iter().map(|x| x.1).collect::<HashSet<_>>().len()));
    for ((vt, d), hits) in g.iter().take(25) {
        let distinct = hits.iter().map(|x| x.1).collect::<HashSet<_>>().len();
        println!(
            "vtable rva {vt:#x} +{d:#x}: {} hits, {distinct} distinct hashes, first at {:#x}",
            hits.len(),
            hits[0].0
        );
    }
}

#[cfg(not(windows))]
fn main() {}
