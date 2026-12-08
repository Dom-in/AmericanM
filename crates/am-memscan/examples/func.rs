//! Development aid, read-only: the function that contains an RVA, from the
//! image's exception directory (.pdata).
//!
//! ```text
//! func <image> <rva-hex>
//! ```
//!
//! Prints the begin and end RVA of the runtime function entry covering the
//! RVA and, following chained unwind info, of the function it belongs to.

fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

/// File offset of an RVA.
fn offset(b: &[u8], rva: usize) -> Option<usize> {
    let pe = u32_at(b, 0x3c);
    let nsec = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
    let opt_size = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
    for i in 0..nsec {
        let s = pe + 24 + opt_size + i * 40;
        let (vsize, va, rawsize, raw) = (
            u32_at(b, s + 8),
            u32_at(b, s + 12),
            u32_at(b, s + 16),
            u32_at(b, s + 20),
        );
        if (va..va + vsize.max(rawsize)).contains(&rva) {
            return Some(raw + (rva - va));
        }
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: func <image> <rva-hex>");
        std::process::exit(2);
    }
    let b = std::fs::read(&args[0]).expect("read image");
    let rva = usize::from_str_radix(args[1].trim_start_matches("0x"), 16).expect("hex rva");
    let pe = u32_at(&b, 0x3c);
    // PE32+ optional header: data directories start at +112; exception is #3.
    let dir = pe + 24 + 112 + 3 * 8;
    let (pdata, size) = (u32_at(&b, dir), u32_at(&b, dir + 4));
    let start = offset(&b, pdata).expect("no .pdata");
    let entries: Vec<(usize, usize, usize)> = (0..size / 12)
        .map(|i| {
            let o = start + i * 12;
            (u32_at(&b, o), u32_at(&b, o + 4), u32_at(&b, o + 8))
        })
        .collect();
    let Some(&(mut begin, mut end, mut unwind)) =
        entries.iter().find(|(s, e, _)| (*s..*e).contains(&rva))
    else {
        println!("no function entry covers {rva:#x}");
        return;
    };
    println!("entry {begin:#x}..{end:#x}");
    // Chained unwind info (flag 4): the parent entry follows the codes.
    for _ in 0..16 {
        let Some(u) = offset(&b, unwind) else { break };
        let flags = b[u] >> 3;
        if flags & 4 == 0 {
            break;
        }
        let codes = b[u + 2] as usize;
        let parent = u + 4 + codes.div_ceil(2) * 4;
        (begin, end, unwind) = (
            u32_at(&b, parent),
            u32_at(&b, parent + 4),
            u32_at(&b, parent + 8),
        );
        println!("part of {begin:#x}..{end:#x}");
    }
}
