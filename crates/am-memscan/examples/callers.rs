//! Development aid, read-only: which script natives reach a function.
//!
//! ```text
//! callers <image> <rva-hex> [depth]
//! ```
//!
//! Indexes every direct `call`/`jmp rel32` in the executable sections whose
//! target begins a function (from .pdata), then walks up from the RVA's
//! function, at most `depth` calls (default 5). A function holding the
//! handler signature `mov rcx, imm64; mov [rax], rcx` is a native handler:
//! each one reached is printed with its hash and the chain to it. Fan-in
//! wider than 64 callers at one step is cut (shared helpers).

use std::collections::{HashMap, HashSet, VecDeque};

fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

struct Section {
    va: usize,
    size: usize,
    raw: usize,
    exec: bool,
}

fn sections(b: &[u8]) -> Vec<Section> {
    let pe = u32_at(b, 0x3c);
    let nsec = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
    let opt = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
    (0..nsec)
        .map(|i| {
            let s = pe + 24 + opt + i * 40;
            Section {
                va: u32_at(b, s + 12),
                size: u32_at(b, s + 16).min(u32_at(b, s + 8).max(u32_at(b, s + 16))),
                raw: u32_at(b, s + 20),
                exec: u32_at(b, s + 36) & 0x2000_0000 != 0,
            }
        })
        .collect()
}

fn offset(secs: &[Section], rva: usize) -> Option<usize> {
    secs.iter()
        .find(|s| (s.va..s.va + s.size).contains(&rva))
        .map(|s| s.raw + rva - s.va)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: callers <image> <rva-hex> [depth]");
        std::process::exit(2);
    }
    let b = std::fs::read(&a[0]).expect("image");
    let rva = usize::from_str_radix(a[1].trim_start_matches("0x"), 16).expect("hex");
    let depth: usize = a.get(2).map_or(5, |d| d.parse().expect("depth"));
    let secs = sections(&b);

    // Functions: .pdata entries, each part resolved to the function it
    // belongs to through chained unwind info.
    let pe = u32_at(&b, 0x3c);
    let dir = pe + 24 + 112 + 3 * 8;
    let (pdata, size) = (u32_at(&b, dir), u32_at(&b, dir + 4));
    let start = offset(&secs, pdata).expect("no .pdata");
    let mut parts: Vec<(usize, usize, usize)> = Vec::new(); // begin, end, function
    for i in 0..size / 12 {
        let o = start + i * 12;
        let (begin, end, mut unwind) = (u32_at(&b, o), u32_at(&b, o + 4), u32_at(&b, o + 8));
        let mut func = begin;
        for _ in 0..16 {
            let Some(u) = offset(&secs, unwind) else {
                break;
            };
            if (b[u] >> 3) & 4 == 0 {
                break;
            }
            let parent = u + 4 + (b[u + 2] as usize).div_ceil(2) * 4;
            func = u32_at(&b, parent);
            unwind = u32_at(&b, parent + 8);
        }
        parts.push((begin, end, func));
    }
    parts.sort_unstable();
    let starts: HashSet<usize> = parts.iter().map(|p| p.2).collect();
    let owner = |at: usize| -> Option<usize> {
        let i = parts.partition_point(|p| p.0 <= at).checked_sub(1)?;
        (at < parts[i].1).then_some(parts[i].2)
    };

    // Calls and handler signatures.
    let mut up: HashMap<usize, HashSet<usize>> = HashMap::new();
    let mut hashes: HashMap<usize, u64> = HashMap::new();
    for s in secs.iter().filter(|s| s.exec) {
        let code = &b[s.raw..(s.raw + s.size).min(b.len())];
        for i in 0..code.len().saturating_sub(13) {
            let at = s.va + i;
            if code[i] == 0xe8 || code[i] == 0xe9 {
                let rel = i32::from_le_bytes(code[i + 1..i + 5].try_into().unwrap());
                let to = (at as i64 + 5 + rel as i64) as usize;
                if starts.contains(&to)
                    && let Some(f) = owner(at)
                    && f != to
                {
                    up.entry(to).or_default().insert(f);
                }
            } else if code[i] == 0x48
                && code[i + 1] == 0xb9
                && code[i + 10..i + 13] == [0x48, 0x89, 0x08]
                && let Some(f) = owner(at)
            {
                hashes.insert(
                    f,
                    u64::from_le_bytes(code[i + 2..i + 10].try_into().unwrap()),
                );
            }
        }
    }
    eprintln!(
        "{} functions, {} called, {} handlers",
        starts.len(),
        up.len(),
        hashes.len()
    );

    let Some(root) = owner(rva) else {
        println!("no function covers {rva:#x}");
        return;
    };
    let mut from: HashMap<usize, usize> = HashMap::new();
    let mut queue = VecDeque::from([(root, 0usize)]);
    let mut seen = HashSet::from([root]);
    while let Some((f, d)) = queue.pop_front() {
        if let Some(h) = hashes.get(&f) {
            let mut chain = vec![f];
            let mut c = f;
            while let Some(&n) = from.get(&c) {
                chain.push(n);
                c = n;
            }
            let chain: Vec<String> = chain.iter().map(|c| format!("{c:#x}")).collect();
            println!("handler {f:#x} hash {h:#018x}: {}", chain.join(" -> "));
            continue;
        }
        if d == depth {
            continue;
        }
        let Some(callers) = up.get(&f) else { continue };
        if callers.len() > 64 && f != root {
            println!("  ({f:#x}: {} callers, not followed)", callers.len());
            continue;
        }
        for &c in callers {
            if seen.insert(c) {
                from.insert(c, f);
                queue.push_back((c, d + 1));
            }
        }
    }
}
