//! Development aid, read-only: jump tables in a PE image.
//!
//! ```text
//! switches <image> [min-cases]
//! ```
//!
//! Linear sweep over the executable sections. Prints:
//! - `switch <rva> cases=<n> table=<rva>`: `cmp reg, n-1` then `ja`, then
//!   a table address (`lea reg, [rip+table]`) and an indirect `jmp`, for
//!   tables of at least `min-cases` (default 100);
//! - `shared <table> sites=<k>`: tables that several indirect jumps use,
//!   as threaded interpreters do (one dispatch per handler).

use std::collections::HashMap;

use iced_x86::{Decoder, DecoderOptions, FlowControl, Mnemonic, OpKind};

fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let b = std::fs::read(&args[0]).expect("read image");
    let min: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(100);
    let pe = u32_at(&b, 0x3c);
    let nsec = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
    let opt_size = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
    let mut shared: HashMap<u64, Vec<u64>> = HashMap::new();
    for i in 0..nsec {
        let s = pe + 24 + opt_size + i * 40;
        let (vsize, va, rawsize, raw) = (
            u32_at(&b, s + 8),
            u32_at(&b, s + 12),
            u32_at(&b, s + 16),
            u32_at(&b, s + 20),
        );
        if u32_at(&b, s + 36) & 0x2000_0000 == 0 {
            continue;
        }
        let len = vsize.min(rawsize).min(b.len() - raw);
        let mut d = Decoder::with_ip(64, &b[raw..raw + len], va as u64, DecoderOptions::NONE);
        let mut cmp: Option<(u64, u64)> = None; // (rva, cases)
        let mut armed: Option<(u64, u64, u32)> = None; // after ja: (rva, cases, k)
        let mut table: Option<(u64, u32)> = None; // last rip-relative lea, age
        while d.can_decode() {
            let ins = d.decode();
            if let Some((t, age)) = table {
                table = (age < 4).then_some((t, age + 1));
            }
            if ins.mnemonic() == Mnemonic::Lea && ins.is_ip_rel_memory_operand() {
                table = Some((ins.ip_rel_memory_address(), 0));
            }
            if ins.flow_control() == FlowControl::IndirectBranch {
                if let Some((t, _)) = table {
                    shared.entry(t).or_default().push(ins.ip());
                    if let Some((at, cases, _)) = armed {
                        println!("switch {at:#x} cases={cases} table={t:#x}");
                    }
                }
                armed = None;
            }
            if let Some((at, cases, k)) = armed {
                armed = (k < 8).then_some((at, cases, k + 1));
            }
            if let Some((at, cases)) = cmp.take()
                && ins.mnemonic() == Mnemonic::Ja
            {
                armed = Some((at, cases, 0));
            }
            if ins.mnemonic() == Mnemonic::Cmp
                && ins.op0_kind() == OpKind::Register
                && matches!(
                    ins.op1_kind(),
                    OpKind::Immediate8to32
                        | OpKind::Immediate32
                        | OpKind::Immediate8to64
                        | OpKind::Immediate32to64
                )
            {
                let n = ins.immediate(1);
                if (min.saturating_sub(1)..4096).contains(&n) {
                    cmp = Some((ins.ip(), n + 1));
                }
            }
        }
    }
    let mut v: Vec<_> = shared.into_iter().filter(|(_, s)| s.len() >= 8).collect();
    v.sort_by_key(|(_, s)| std::cmp::Reverse(s.len()));
    for (t, s) in v.iter().take(30) {
        println!("shared {t:#x} sites={} first={:#x}", s.len(), s[0]);
    }
}
