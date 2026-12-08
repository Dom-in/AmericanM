//! Development aid, read-only: instructions that use a memory displacement.
//!
//! ```text
//! disp <image> <displacement-hex> [write]
//! ```
//!
//! Decodes every executable section linearly and prints each instruction
//! whose memory operand has the displacement (for example a field offset
//! such as 0x29d0). With `write`, only those that store to that memory.
//! Linear decoding can lose sync around data in code; nearby hits are
//! worth checking with `disasm`.

use iced_x86::{
    Decoder, DecoderOptions, Formatter, InstructionInfoFactory, IntelFormatter, OpAccess,
};

fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: disp <image> <displacement-hex> [write]");
        std::process::exit(2);
    }
    let b = std::fs::read(&args[0]).expect("read image");
    let want = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).expect("hex displacement");
    let write_only = args.get(2).is_some_and(|a| a == "write");
    const BASE: u64 = 0x1_4000_0000;
    let pe = u32_at(&b, 0x3c);
    let nsec = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
    let opt_size = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
    let mut f = IntelFormatter::new();
    let mut info = InstructionInfoFactory::new();
    for i in 0..nsec {
        let s = pe + 24 + opt_size + i * 40;
        let (vsize, va, rawsize, raw, flags) = (
            u32_at(&b, s + 8),
            u32_at(&b, s + 12),
            u32_at(&b, s + 16),
            u32_at(&b, s + 20),
            u32_at(&b, s + 36),
        );
        if flags & 0x2000_0000 == 0 {
            continue; // not executable
        }
        let len = vsize.min(rawsize).min(b.len().saturating_sub(raw));
        let mut d = Decoder::with_ip(
            64,
            &b[raw..raw + len],
            BASE + va as u64,
            DecoderOptions::NONE,
        );
        let mut text = String::new();
        while d.can_decode() {
            let ins = d.decode();
            if ins.memory_displacement64() != want || ins.memory_base() == iced_x86::Register::RIP {
                continue;
            }
            if write_only {
                let w = info.info(&ins).used_memory().iter().any(|m| {
                    matches!(
                        m.access(),
                        OpAccess::Write
                            | OpAccess::ReadWrite
                            | OpAccess::CondWrite
                            | OpAccess::ReadCondWrite
                    )
                });
                if !w {
                    continue;
                }
            }
            text.clear();
            f.format(&ins, &mut text);
            println!("{:#x}  {text}", ins.ip() - BASE);
        }
    }
}
