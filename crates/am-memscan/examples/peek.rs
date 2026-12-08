//! Development aid: looks at the running game from outside, read-only.
//!
//! ```text
//! peek <pid> <image-base-hex> <global-rva-hex> [watch <offset-hex>...]
//! ```
//!
//! Reads the pointer at `image + rva` (for build b99f876b, larp's
//! `LOCAL_PLAYER` at 0xab56e38 holds the local player's ped), then lists
//! every transform-looking matrix inside the first 0x1000 bytes of that
//! object and of the objects its first 0x200 bytes point to. With `watch`,
//! prints the positions at the given offsets twice a second instead.

#[cfg(windows)]
fn main() {
    use am_memscan::{Memory, Process, transform_position};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let hex = |s: &str| usize::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
    let [pid, image, rva, rest @ ..] = args.as_slice() else {
        eprintln!("usage: peek <pid> <image-base-hex> <global-rva-hex> [watch <offset-hex>...]");
        std::process::exit(2);
    };
    let mem = Process::open(pid.parse().expect("pid")).expect("open process (read-only)");
    let global = hex(image) + hex(rva);
    let read_u64 = |a: usize| {
        let mut b = [0u8; 8];
        mem.read(a, &mut b).then(|| u64::from_le_bytes(b) as usize)
    };
    let matrix_at = |a: usize| {
        let mut b = [0u8; 64];
        if !mem.read(a, &mut b) {
            return None;
        }
        let mut m = [0f32; 16];
        for (i, v) in m.iter_mut().enumerate() {
            *v = f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().ok()?);
        }
        Some(m)
    };

    if let [cmd, target] = rest
        && cmd == "find-ptr"
    {
        // Every 8-byte-aligned copy of `image + target` in read-write memory,
        // with the eight qwords around it (a table shows as a run of
        // pointers into the image, perhaps beside hashes).
        let value = (hex(image) + hex(target)) as u64;
        let img = hex(image) as u64;
        let mut hits = 0;
        for r in mem.regions() {
            let mut buf = vec![0u8; r.size];
            if !mem.read(r.base, &mut buf) {
                continue;
            }
            for o in (0..r.size.saturating_sub(8)).step_by(8) {
                if u64::from_le_bytes(buf[o..o + 8].try_into().unwrap()) != value {
                    continue;
                }
                hits += 1;
                println!("at {:#x}:", r.base + o);
                for k in o.saturating_sub(32)..(o + 40).min(r.size - 7) {
                    if k % 8 != 0 {
                        continue;
                    }
                    let q = u64::from_le_bytes(buf[k..k + 8].try_into().unwrap());
                    let note = if (img..img + 0xb06d000).contains(&q) {
                        format!("  image+{:#x}", q - img)
                    } else {
                        String::new()
                    };
                    println!("   {:+4}: {q:#018x}{note}", k as i64 - o as i64);
                }
            }
        }
        println!("{hits} copies of {value:#x}");
        return;
    }

    if let [cmd, count] = rest
        && cmd == "pool"
    {
        // Every record within `count` of the player's in its array (stride
        // 0x100, matrix at +0x40), at 10 Hz: prints each whose cell word
        // changes, with its local position before and after.
        let count: usize = count.parse().expect("count");
        let ped = read_u64(global).expect("player record");
        let first = ped.saturating_sub(count * 0x100);
        let mut last = vec![None::<([f32; 3], u32)>; count * 2];
        loop {
            for (i, slot) in last.iter_mut().enumerate() {
                let rec = first + i * 0x100;
                let now = matrix_at(rec + 0x40)
                    .filter(|m| transform_position(m).is_some())
                    .map(|m| ([m[12], m[13], m[14]], m[15].to_bits()));
                if let (Some((a, wa)), Some((b, wb))) = (*slot, now)
                    && wa != wb
                {
                    let c = |w: u32| (w as u16 as i16, (w >> 16) as u16 as i16);
                    println!(
                        "{rec:#x} cell {:?} -> {:?}  local ({:.2}, {:.2}) -> ({:.2}, {:.2})",
                        c(wa),
                        c(wb),
                        a[0],
                        a[1],
                        b[0],
                        b[1]
                    );
                }
                *slot = now;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    if let [cmd, off] = rest
        && cmd == "cells"
    {
        // Prints the matrix at `off`'s position row and its w lane read as
        // two i16, at 20 Hz, whenever that word changes (with the sample
        // before it), to see how local positions and cells relate.
        let off = hex(off);
        let sample = || {
            let ped = read_u64(global)?;
            let m = matrix_at(ped + off)?;
            let w = m[15].to_bits();
            Some((
                [m[12], m[13], m[14]],
                (w as u16 as i16, (w >> 16) as u16 as i16),
            ))
        };
        let mut last: Option<([f32; 3], (i16, i16))> = None;
        let show = |s: &([f32; 3], (i16, i16))| {
            format!(
                "local ({:8.3}, {:8.3}, {:8.3}) cell ({}, {})",
                s.0[0], s.0[1], s.0[2], s.1.0, s.1.1
            )
        };
        loop {
            if let Some(s) = sample() {
                match last {
                    Some(l) if l.1 != s.1 => println!("  {}\n> {}", show(&l), show(&s)),
                    None => println!("start {}", show(&s)),
                    _ => {}
                }
                last = Some(s);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    if let [cmd, offsets @ ..] = rest
        && cmd == "watch"
    {
        let offsets: Vec<usize> = offsets.iter().map(|o| hex(o)).collect();
        loop {
            let ped = read_u64(global).unwrap_or(0);
            let mut line = format!("ped {ped:#x}");
            for &o in &offsets {
                match matrix_at(ped + o).and_then(|m| transform_position(&m)) {
                    Some((p, _)) => {
                        line += &format!("  +{o:#x} ({:.2}, {:.2}, {:.2})", p[0], p[1], p[2])
                    }
                    None => line += &format!("  +{o:#x} -"),
                }
            }
            println!("{line}");
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    let Some(ped) = read_u64(global).filter(|&p| p != 0) else {
        println!("global {global:#x}: null (no player yet)");
        return;
    };
    let mut head = [0u8; 0xa0];
    mem.read(ped, &mut head);
    println!(
        "object {ped:#x}: type byte +0x30 = {}, handle +0x9c = {:#x}",
        head[0x30],
        u32::from_le_bytes(head[0x9c..0xa0].try_into().unwrap())
    );
    let list = |base: usize, len: usize, label: &str| {
        for off in (0..len).step_by(4) {
            if let Some((p, layout)) = matrix_at(base + off).and_then(|m| transform_position(&m)) {
                println!(
                    "  {label}+{off:#x}: {layout:?} ({:.2}, {:.2}, {:.2})",
                    p[0], p[1], p[2]
                );
            }
        }
    };
    list(ped, 0x1000, "");
    for off in (0..0x200).step_by(8) {
        if let Some(p) = read_u64(ped + off).filter(|&p| p > 0x10000 && p % 8 == 0) {
            list(p, 0x400, &format!("[+{off:#x} -> {p:#x}]"));
        }
    }
}

#[cfg(not(windows))]
fn main() {}
