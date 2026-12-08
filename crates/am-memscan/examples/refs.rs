//! Development aid, read-only: code that refers to an RVA.
//!
//! ```text
//! refs <exe> <rva-hex> [context-bytes]
//! ```
//!
//! Brute force over the executable sections: every 4-byte window whose
//! value, added to the address right after it, lands on the RVA is a
//! candidate rip-relative reference (`lea`, `mov`, `call`, `jmp`; exact
//! when the displacement ends the instruction, as it does for those).
//! Prints each with the bytes around it. Absolute 8-byte copies of
//! `0x140000000 + rva` anywhere in the file are listed too.

fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (exe, rva, ctx) = match args.as_slice() {
        [e, r] => (e, r, 8usize),
        [e, r, c] => (e, r, c.parse().expect("context")),
        _ => {
            eprintln!("usage: refs <exe> <rva-hex> [context-bytes]");
            std::process::exit(2);
        }
    };
    let want = usize::from_str_radix(rva.trim_start_matches("0x"), 16).expect("hex rva");
    let b = std::fs::read(exe).expect("read exe");
    let pe = u32_at(&b, 0x3c);
    let nsec = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
    let opt = pe + 24;
    let opt_size = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
    let hex = |s: &[u8]| {
        s.iter()
            .map(|x| format!("{x:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut found = 0;
    for i in 0..nsec {
        let s = opt + opt_size + i * 40;
        let (rawsize, sec_rva, raw) = (u32_at(&b, s + 16), u32_at(&b, s + 12), u32_at(&b, s + 20));
        if u32_at(&b, s + 36) & 0x2000_0000 == 0 {
            continue;
        }
        let code = &b[raw..(raw + rawsize).min(b.len())];
        for j in 0..code.len().saturating_sub(4) {
            let disp = i32::from_le_bytes(code[j..j + 4].try_into().unwrap()) as i64;
            if (sec_rva + j + 4) as i64 + disp == want as i64 {
                let from = j.saturating_sub(ctx);
                println!(
                    "rel  at {:#x}: {} [{}]",
                    sec_rva + j,
                    hex(&code[from..j]),
                    hex(&code[j..(j + 4 + ctx).min(code.len())])
                );
                found += 1;
            }
        }
    }
    let abs = (0x1_4000_0000u64 + want as u64).to_le_bytes();
    for (o, w) in b.windows(8).enumerate() {
        if w == abs {
            println!("abs  at file offset {o:#x}");
            found += 1;
        }
    }
    if found == 0 {
        println!("no references to {want:#x}");
    }
}
