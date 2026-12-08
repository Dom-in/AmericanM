//! Development aid, read-only: where an executable calls its imports.
//!
//! ```text
//! calls <exe> <dll> [function-or-#ordinal ...]
//! ```
//!
//! Reads the PE import table and, for each matching import, scans the
//! executable sections for `call [rip+x]` / `jmp [rip+x]` (FF 15 / FF 25,
//! optionally REX-prefixed) through its IAT slot, printing the count and
//! the RVAs of the call sites. Byte-pattern only: a call through a register
//! loaded from the slot is not seen, so counts are a lower bound.

use std::collections::HashMap;

fn u16_at(b: &[u8], o: usize) -> usize {
    u16::from_le_bytes([b[o], b[o + 1]]) as usize
}
fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

struct Section {
    rva: usize,
    vsize: usize,
    raw: usize,
    rawsize: usize,
    exec: bool,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [exe, dll, wanted @ ..] = args.as_slice() else {
        eprintln!("usage: calls <exe> <dll> [function-or-#ordinal ...]");
        std::process::exit(2);
    };
    let b = std::fs::read(exe).expect("read exe");
    let pe = u32_at(&b, 0x3c);
    let nsec = u16_at(&b, pe + 6);
    let opt = pe + 24;
    let opt_size = u16_at(&b, pe + 20);
    // PE32+: data directory 1 (imports) at optional header + 112 + 8.
    let imp_rva = u32_at(&b, opt + 112 + 8);
    let secs: Vec<Section> = (0..nsec)
        .map(|i| {
            let s = opt + opt_size + i * 40;
            Section {
                vsize: u32_at(&b, s + 8),
                rva: u32_at(&b, s + 12),
                rawsize: u32_at(&b, s + 16),
                raw: u32_at(&b, s + 20),
                exec: u32_at(&b, s + 36) & 0x2000_0000 != 0,
            }
        })
        .collect();
    let off = |rva: usize| {
        secs.iter()
            .find(|s| rva >= s.rva && rva < s.rva + s.vsize.max(s.rawsize))
            .map(|s| s.raw + rva - s.rva)
    };
    let cstr = |o: usize| {
        let end = b[o..].iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf8_lossy(&b[o..o + end]).into_owned()
    };

    // slot RVA -> import name
    let mut slots: HashMap<usize, String> = HashMap::new();
    let mut d = off(imp_rva).expect("import directory");
    loop {
        let (ilt, name, iat) = (u32_at(&b, d), u32_at(&b, d + 12), u32_at(&b, d + 16));
        if name == 0 {
            break;
        }
        if cstr(off(name).unwrap()).eq_ignore_ascii_case(dll) {
            let mut i = 0;
            let thunks = off(if ilt != 0 { ilt } else { iat }).unwrap();
            loop {
                let t =
                    u64::from_le_bytes(b[thunks + i * 8..thunks + i * 8 + 8].try_into().unwrap());
                if t == 0 {
                    break;
                }
                let n = if t >> 63 == 1 {
                    format!("#{}", t & 0xffff)
                } else {
                    cstr(off(t as usize).unwrap() + 2)
                };
                if wanted.is_empty() || wanted.contains(&n) {
                    slots.insert(iat + i * 8, n);
                }
                i += 1;
            }
        }
        d += 20;
    }
    if slots.is_empty() {
        println!("no matching imports from {dll}");
        return;
    }

    let mut sites: HashMap<&str, Vec<usize>> = HashMap::new();
    for s in secs.iter().filter(|s| s.exec) {
        let code = &b[s.raw..s.raw + s.rawsize.min(b.len() - s.raw)];
        for i in 0..code.len().saturating_sub(6) {
            if code[i] == 0xff && (code[i + 1] == 0x15 || code[i + 1] == 0x25) {
                let disp = i32::from_le_bytes(code[i + 2..i + 6].try_into().unwrap());
                let next = s.rva + i + 6;
                let target = (next as i64 + disp as i64) as usize;
                if let Some(n) = slots.get(&target) {
                    sites.entry(n.as_str()).or_default().push(s.rva + i);
                }
            }
        }
    }
    let mut names: Vec<&String> = slots.values().collect();
    names.sort();
    for n in names {
        let v = sites.get(n.as_str()).cloned().unwrap_or_default();
        let shown: Vec<String> = v.iter().take(12).map(|r| format!("{r:#x}")).collect();
        println!("{n:<24} {:>3} call sites  {}", v.len(), shown.join(" "));
    }
}
