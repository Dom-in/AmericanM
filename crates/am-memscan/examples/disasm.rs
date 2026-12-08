//! Development aid, read-only: disassembles a mapped PE image (larp's
//! prepared copy of the title) at an RVA.
//!
//! ```text
//! disasm <image> <rva-hex> [instructions]      linear, from the RVA
//! disasm <image> <rva-hex> calls [max]          direct calls of the function
//! ```
//!
//! The image file is laid out as in memory or as on disk; sections are
//! looked up by RVA either way. `calls` follows the function linearly
//! until `ret`/`int3` padding (or `max` instructions) and lists each
//! direct `call` target.

use iced_x86::{Decoder, DecoderOptions, FlowControl, Formatter, IntelFormatter, Mnemonic};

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
        eprintln!("usage: disasm <image> <rva-hex> [count | calls [max]]");
        std::process::exit(2);
    }
    let b = std::fs::read(&args[0]).expect("read image");
    let rva = usize::from_str_radix(args[1].trim_start_matches("0x"), 16).expect("hex rva");
    let calls = args.get(2).is_some_and(|a| a == "calls");
    let count: usize = args
        .get(if calls { 3 } else { 2 })
        .and_then(|s| s.parse().ok())
        .unwrap_or(if calls { 4000 } else { 40 });
    let off = offset(&b, rva).expect("rva not in a section");
    const BASE: u64 = 0x1_4000_0000;
    let mut d = Decoder::with_ip(64, &b[off..], BASE + rva as u64, DecoderOptions::NONE);
    let mut f = IntelFormatter::new();
    f.options_mut().set_first_operand_char_index(8);
    let mut text = String::new();
    let mut n = 0;
    while d.can_decode() && n < count {
        let ins = d.decode();
        n += 1;
        if calls {
            if ins.mnemonic() == Mnemonic::Call && ins.is_call_near() {
                println!(
                    "{:#x}: call {:#x}",
                    ins.ip() - BASE,
                    ins.near_branch_target() - BASE
                );
            } else if ins.flow_control() == FlowControl::Call
                || ins.flow_control() == FlowControl::IndirectCall
            {
                text.clear();
                f.format(&ins, &mut text);
                println!("{:#x}: {text}", ins.ip() - BASE);
            }
            if ins.flow_control() == FlowControl::Return || ins.mnemonic() == Mnemonic::Int3 {
                // Keep going past returns inside the function; stop at padding.
                if ins.mnemonic() == Mnemonic::Int3 {
                    break;
                }
            }
            continue;
        }
        text.clear();
        f.format(&ins, &mut text);
        let bytes: String = b[off + (ins.ip() - BASE) as usize - rva..][..ins.len()]
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        let target = if ins.is_call_near() || ins.is_jmp_near() || ins.is_jcc_short_or_near() {
            format!("    ; -> rva {:#x}", ins.near_branch_target() - BASE)
        } else if ins.is_ip_rel_memory_operand() {
            format!("    ; [rva {:#x}]", ins.ip_rel_memory_address() - BASE)
        } else {
            String::new()
        };
        println!("{:#09x}  {bytes:<24} {text}{target}", ins.ip() - BASE);
    }
}
