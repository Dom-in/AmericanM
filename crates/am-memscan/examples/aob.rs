//! Development aid, read-only: find byte patterns in a PE image.
//!
//! ```text
//! aob <image> <patterns.tsv>
//! ```
//!
//! Each line of the file is `name<TAB>pattern`, the pattern as hex bytes
//! with `??` for any byte. Prints, per pattern, how many times it occurs in
//! the executable sections and the RVA of each (up to 4).

fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let b = std::fs::read(&a[0]).expect("image");
    let list = std::fs::read_to_string(&a[1]).expect("patterns");
    let pe = u32_at(&b, 0x3c);
    let nsec = u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize;
    let opt = u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize;
    let mut code = Vec::new(); // (rva, bytes)
    for i in 0..nsec {
        let s = pe + 24 + opt + i * 40;
        if u32_at(&b, s + 36) & 0x2000_0000 != 0 {
            let (vs, va, rs, raw) = (
                u32_at(&b, s + 8),
                u32_at(&b, s + 12),
                u32_at(&b, s + 16),
                u32_at(&b, s + 20),
            );
            code.push((va, &b[raw..raw + vs.min(rs)]));
        }
    }
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let Some((name, pat)) = line.split_once('\t') else {
            continue;
        };
        let pat: Vec<Option<u8>> = pat
            .split_whitespace()
            .map(|t| u8::from_str_radix(t, 16).ok())
            .collect();
        // Anchor on the first fixed byte.
        let Some(first) = pat.iter().position(Option::is_some) else {
            continue;
        };
        let anchor = pat[first].unwrap();
        let mut hits = Vec::new();
        for (va, bytes) in &code {
            let mut i = 0;
            while let Some(p) = bytes[i..].iter().position(|&x| x == anchor) {
                let at = i + p;
                i = at + 1;
                if at < first || at - first + pat.len() > bytes.len() {
                    continue;
                }
                let s = at - first;
                if pat
                    .iter()
                    .enumerate()
                    .all(|(k, v)| v.is_none_or(|v| bytes[s + k] == v))
                {
                    hits.push(va + s);
                }
            }
        }
        let shown: Vec<String> = hits.iter().take(4).map(|h| format!("{h:#x}")).collect();
        println!("{name}\t{} match(es)\t{}", hits.len(), shown.join(" "));
    }
}
