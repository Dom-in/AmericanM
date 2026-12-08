//! Finding where the game keeps the local player's world transform, by
//! watching the running process while the player moves. This is the
//! standard technique when, as here, the executable has no type
//! information: no address is assumed; every one is observed.
//!
//! 1. [`Scan::full`]: every 16-byte-aligned place in readable, writable
//!    memory that holds a rigid transform (orthonormal 3x3 rotation, a
//!    position inside the world) becomes a candidate.
//! 2. [`Scan::refine`] after the player stood still ([`Rule::Still`]) or
//!    walked ([`Rule::Moved`]): candidates that behaved otherwise go.
//!    A few rounds leave the player's transform and its copies.
//! 3. [`pointer_chains`]: paths from the title image's static data,
//!    through at most two pointers, to a candidate: what survives a
//!    restart, and what the client reads afterwards.
//!
//! Memory is read with `ReadProcessMemory` on our own process, so a page
//! freed mid-read is a failed read, not a crash.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{Process, SelfProcess, module_range};

/// A readable, writable span of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub base: usize,
    pub size: usize,
}

pub trait Memory {
    fn regions(&self) -> Vec<Region>;
    /// Fills `buf` from `addr`; false if any of it is unreadable.
    fn read(&self, addr: usize, buf: &mut [u8]) -> bool;
}

/// How a transform's 16 floats are arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Four rows of (x, y, z, w): right, forward, up, then position (RAGE
    /// `Mat34V` style).
    RowsPosLast,
    /// Three rows of (r0, r1, r2, t): the translation in each row's w.
    Rows3x4,
}

pub const WORLD_XY: f32 = 20_000.0;
pub const WORLD_Z: f32 = 5_000.0;

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn orthonormal(r: [[f32; 3]; 3]) -> bool {
    r.iter().all(|v| (dot(*v, *v) - 1.0).abs() < 0.02)
        && dot(r[0], r[1]).abs() < 0.02
        && dot(r[0], r[2]).abs() < 0.02
        && dot(r[1], r[2]).abs() < 0.02
}

fn in_world(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite())
        && p[0].abs() < WORLD_XY
        && p[1].abs() < WORLD_XY
        && p[2].abs() < WORLD_Z
        // The origin and unit offsets are what unset and local transforms hold.
        && dot(p, p) > 4.0
}

/// The position of a transform stored at `m` in either layout.
pub fn transform_position(m: &[f32; 16]) -> Option<([f32; 3], Layout)> {
    // Only the rotation must be finite: the game keeps other data in the
    // w lanes (build b99f876b packs the player's i16 cell pair into the
    // position row's w, which reads as NaN). `in_world` checks positions.
    let rot = [0, 1, 2, 4, 5, 6, 8, 9, 10];
    if !rot.iter().all(|&i| m[i].is_finite()) {
        return None;
    }
    let rows = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
    if orthonormal(rows) {
        let p = [m[12], m[13], m[14]];
        if in_world(p) {
            return Some((p, Layout::RowsPosLast));
        }
        let t = [m[3], m[7], m[11]];
        if in_world(t) && m[12] == 0.0 && m[13] == 0.0 && m[14] == 0.0 {
            return Some((t, Layout::Rows3x4));
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub addr: usize,
    pub layout: Layout,
    pub pos: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// Moved less than this many metres since the last step.
    Still(f32),
    /// Moved between these many metres.
    Moved(f32, f32),
}

/// Most candidates kept from a full scan (about 100 MB).
pub const MAX_CANDIDATES: usize = 4_000_000;
const CHUNK: usize = 1 << 20;

#[derive(Debug, Default)]
pub struct Scan {
    pub candidates: Vec<Candidate>,
    pub bytes_scanned: u64,
    pub truncated: bool,
}

fn floats(bytes: &[u8]) -> [f32; 16] {
    std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
}

fn read_position(mem: &dyn Memory, c: &Candidate) -> Option<[f32; 3]> {
    let mut b = [0u8; 64];
    if !mem.read(c.addr, &mut b) {
        return None;
    }
    match transform_position(&floats(&b)) {
        Some((p, l)) if l == c.layout => Some(p),
        _ => None,
    }
}

impl Scan {
    /// Every transform in `mem`, skipping `exclude` (our own buffers).
    pub fn full(mem: &dyn Memory, exclude: &[Region]) -> Self {
        let mut s = Scan::default();
        let mut buf = vec![0u8; CHUNK + 64];
        for r in mem.regions() {
            if exclude
                .iter()
                .any(|e| e.base < r.base + r.size && r.base < e.base + e.size)
            {
                continue;
            }
            let end = r.base + r.size;
            let mut at = r.base & !15;
            while at < end {
                let len = (end - at).min(CHUNK + 64);
                let chunk = &mut buf[..len];
                if mem.read(at, chunk) {
                    s.bytes_scanned += len as u64;
                    let mut off = 0;
                    while off + 64 <= len {
                        if let Some((pos, layout)) =
                            transform_position(&floats(&chunk[off..off + 64]))
                        {
                            if s.candidates.len() >= MAX_CANDIDATES {
                                s.truncated = true;
                                return s;
                            }
                            s.candidates.push(Candidate {
                                addr: at + off,
                                layout,
                                pos,
                            });
                        }
                        off += 16;
                    }
                }
                at += CHUNK;
            }
        }
        s
    }

    /// Keeps candidates that still hold a transform and obeyed `rule`;
    /// their positions become the reference for the next step.
    pub fn refine(&mut self, mem: &dyn Memory, rule: Rule) {
        self.candidates.retain_mut(|c| {
            let Some(p) = read_position(mem, c) else {
                return false;
            };
            let d = dot(
                [p[0] - c.pos[0], p[1] - c.pos[1], p[2] - c.pos[2]],
                [p[0] - c.pos[0], p[1] - c.pos[1], p[2] - c.pos[2]],
            )
            .sqrt();
            let keep = match rule {
                Rule::Still(max) => d < max,
                Rule::Moved(lo, hi) => d >= lo && d <= hi,
            };
            c.pos = p;
            keep
        });
    }
}

/// A way to reach a candidate: `base + root`, then for each offset, read a
/// pointer and add the next offset; the last offset lands on the transform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    /// Offset of the first pointer from the start of the title image.
    pub root_rva: usize,
    pub offsets: Vec<usize>,
}

impl std::fmt::Display for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "title+{:#x}", self.root_rva)?;
        for o in &self.offsets {
            write!(f, " -> +{o:#x}")?;
        }
        Ok(())
    }
}

impl Chain {
    /// Reads what `Display` writes: `title+0x10 -> +0x18 -> +0x60`.
    pub fn parse(s: &str) -> Option<Self> {
        let hex = |t: &str| usize::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok();
        let mut parts = s.split("->");
        let root_rva = hex(parts.next()?.trim().strip_prefix("title+")?)?;
        let offsets = parts
            .map(|p| hex(p.trim().strip_prefix('+')?))
            .collect::<Option<Vec<_>>>()?;
        (!offsets.is_empty()).then_some(Self { root_rva, offsets })
    }
}

/// Follows a chain from an image base; the address of the transform.
pub fn follow(mem: &dyn Memory, image_base: usize, chain: &Chain) -> Option<usize> {
    let mut at = image_base + chain.root_rva;
    for (i, o) in chain.offsets.iter().enumerate() {
        let mut b = [0u8; 8];
        if !mem.read(at, &mut b) {
            return None;
        }
        let p = usize::from_le_bytes(b);
        if p == 0 {
            return None;
        }
        at = p.checked_add(*o)?;
        if i + 1 == chain.offsets.len() {
            return Some(at);
        }
    }
    None
}

/// Where in memory 8-byte-aligned values fall in `[t - window, t]` for any
/// target `t`: `(holder address, target index, t - value)`.
fn pointers_into(
    mem: &dyn Memory,
    regions: &[Region],
    targets: &[usize],
    window: usize,
    limit: usize,
) -> Vec<(usize, usize, usize)> {
    let mut sorted: Vec<(usize, usize)> = targets
        .iter()
        .copied()
        .enumerate()
        .map(|(i, t)| (t, i))
        .collect();
    sorted.sort_unstable();
    let mut out = Vec::new();
    let mut buf = vec![0u8; CHUNK];
    for r in regions {
        let end = r.base + r.size;
        let mut at = r.base & !7;
        while at < end {
            let len = (end - at).min(CHUNK) & !7;
            if len == 0 {
                break;
            }
            if mem.read(at, &mut buf[..len]) {
                for (k, w) in buf[..len].as_chunks::<8>().0.iter().enumerate() {
                    let v = usize::from_le_bytes(*w);
                    if v < 0x10000 {
                        continue;
                    }
                    // First target >= v; it must be within the window.
                    let i = sorted.partition_point(|(t, _)| *t < v);
                    let mut j = i;
                    while j < sorted.len() && sorted[j].0 - v <= window {
                        out.push((at + k * 8, sorted[j].1, sorted[j].0 - v));
                        if out.len() >= limit {
                            return out;
                        }
                        j += 1;
                    }
                }
            }
            at += len;
        }
    }
    out
}

/// Pointer paths of length one or two from the title image (`image`) to
/// each of `targets`, with each step pointing at most `window` bytes below
/// what it leads to (the start of the object holding it).
pub fn pointer_chains(
    mem: &dyn Memory,
    image: Region,
    targets: &[usize],
    window: usize,
) -> Vec<(usize, Chain)> {
    let in_image = |a: usize| a >= image.base && a < image.base + image.size;
    let heap: Vec<Region> = mem.regions();
    let image_regions: Vec<Region> = heap
        .iter()
        .filter_map(|r| {
            let lo = r.base.max(image.base);
            let hi = (r.base + r.size).min(image.base + image.size);
            (lo < hi).then(|| Region {
                base: lo,
                size: hi - lo,
            })
        })
        .collect();
    let mut chains = Vec::new();
    // One level: a static pointing at the object itself.
    let level1 = pointers_into(mem, &heap, targets, window, 200_000);
    for &(holder, t, off) in &level1 {
        if in_image(holder) {
            chains.push((
                targets[t],
                Chain {
                    root_rva: holder - image.base,
                    offsets: vec![off],
                },
            ));
        }
    }
    // Two levels: a static pointing at an object that points at it.
    let holders: Vec<usize> = level1
        .iter()
        .filter(|(h, _, _)| !in_image(*h))
        .map(|(h, _, _)| *h)
        .collect();
    let level2 = pointers_into(mem, &image_regions, &holders, window, 200_000);
    for (root, hi, off2) in level2 {
        let (_, t, off1) = level1
            .iter()
            .filter(|(h, _, _)| !in_image(*h))
            .nth(hi)
            .copied()
            .unwrap();
        chains.push((
            targets[t],
            Chain {
                root_rva: root - image.base,
                offsets: vec![off2, off1],
            },
        ));
    }
    chains.sort_by_key(|(_, c)| (c.offsets.len(), c.root_rva));
    chains.dedup();
    chains
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transform(pos: [f32; 3], yaw: f32) -> [f32; 16] {
        let (s, c) = yaw.sin_cos();
        [
            c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, pos[0], pos[1], pos[2], 1.0,
        ]
    }

    #[test]
    fn recognises_transforms_and_rejects_noise() {
        assert_eq!(
            transform_position(&transform([100.0, -200.0, 30.0], 0.7))
                .unwrap()
                .0,
            [100.0, -200.0, 30.0]
        );
        // Local (bone) transforms near the origin, a scaled matrix, garbage.
        assert!(transform_position(&transform([0.5, 0.0, 0.0], 0.0)).is_none());
        let mut scaled = transform([100.0, 0.0, 0.0], 0.0);
        scaled[0] = 2.0;
        assert!(transform_position(&scaled).is_none());
        assert!(transform_position(&[1.0; 16]).is_none());
        let mut m = transform([0.0; 3], 0.3);
        m[3] = 500.0;
        m[7] = 600.0;
        m[11] = 10.0;
        m[15] = 1.0;
        assert_eq!(
            transform_position(&m),
            Some(([500.0, 600.0, 10.0], Layout::Rows3x4))
        );
    }

    #[test]
    fn accepts_packed_w_lanes_as_the_game_stores_them() {
        // The local player's matrix as read from build b99f876b: w lanes
        // hold other data, the position row's w an i16 pair (a NaN).
        let words: [u32; 16] = [
            0x3f7683e1, 0x3e8a1386, 0x1f312bf1, 0x00000000, //
            0xbe8a1386, 0x3f7683e1, 0x206ab663, 0xbd6d9170, //
            0x1ea529e3, 0xa06df616, 0x3f7fffff, 0xbd6d9170, //
            0xc1d42856, 0xbff88d28, 0x4144b24c, 0xffa5ffaa,
        ];
        let m = words.map(f32::from_bits);
        let (p, layout) = transform_position(&m).expect("recognised");
        assert_eq!(layout, Layout::RowsPosLast);
        assert!((p[0] + 26.52).abs() < 0.01 && (p[1] + 1.942).abs() < 0.01);
        // A NaN in the rotation is still refused.
        let mut bad = m;
        bad[5] = f32::NAN;
        assert!(transform_position(&bad).is_none());
    }

    #[test]
    fn chains_print_and_parse_back() {
        let c = Chain {
            root_rva: 0x507_3c20,
            offsets: vec![0x18, 0x60],
        };
        assert_eq!(c.to_string(), "title+0x5073c20 -> +0x18 -> +0x60");
        assert_eq!(Chain::parse(&c.to_string()), Some(c));
        assert_eq!(Chain::parse("title+0x10"), None);
        assert_eq!(Chain::parse("base+0x10 -> +0x8"), None);
    }

    /// Against this test process's real memory: a "player" on the heap, a
    /// static pointing at an object that points at it, and a decoy.
    #[cfg(windows)]
    #[test]
    fn finds_the_moving_transform_and_its_pointer_chain() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ROOT: AtomicUsize = AtomicUsize::new(0);

        #[repr(C, align(16))]
        struct Ped {
            _head: [u8; 0x60],
            matrix: [f32; 16],
        }
        #[repr(C)]
        struct Factory {
            _pad: [usize; 3],
            local: *mut Ped,
        }
        let mut ped = Box::new(Ped {
            _head: [0; 0x60],
            matrix: transform([1234.5, -2345.25, 31.0], 0.4),
        });
        let decoy = Box::new(Ped {
            _head: [0; 0x60],
            matrix: transform([-4321.75, 987.5, 12.0], 1.1),
        });
        let factory = Box::new(Factory {
            _pad: [0; 3],
            local: &mut *ped,
        });
        ROOT.store(&*factory as *const Factory as usize, Ordering::SeqCst);

        let mem = SelfProcess;
        let mut scan = Scan::full(&mem, &[]);
        eprintln!(
            "scanned {} KiB, {} candidates",
            scan.bytes_scanned >> 10,
            scan.candidates.len()
        );
        let ped_m = ped.matrix.as_ptr() as usize;
        assert!(scan.candidates.iter().any(|c| c.addr == ped_m));
        scan.refine(&mem, Rule::Still(0.05));
        ped.matrix[12] += 6.0;
        ped.matrix[13] -= 3.0;
        scan.refine(&mem, Rule::Moved(2.0, 200.0));
        let found: Vec<usize> = scan.candidates.iter().map(|c| c.addr).collect();
        assert!(found.contains(&ped_m), "player transform lost");
        assert!(
            !found.contains(&(decoy.matrix.as_ptr() as usize)),
            "decoy kept"
        );

        let image = module_range(None).unwrap();
        let chains = pointer_chains(&mem, image, &[ped_m], 0x400);
        let want = Chain {
            root_rva: ROOT.as_ptr() as usize - image.base,
            offsets: vec![0x18, 0x60],
        };
        assert!(
            chains.iter().any(|(_, c)| *c == want),
            "{want} not among {} chains",
            chains.len()
        );
        assert_eq!(follow(&mem, image.base, &want), Some(ped_m));
        drop(factory);
    }
}

#[cfg(all(test, windows))]
mod bench {
    /// `cargo test -p am-memscan --release -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn full_scan_throughput() {
        let n = 1usize << 28; // 1 GiB of f32
        let mut v: Vec<f32> = Vec::with_capacity(n);
        let mut x = 0x1234_5678u32;
        for _ in 0..n {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            v.push((x as f32 / u32::MAX as f32) * 2.0 - 1.0);
        }
        let t = std::time::Instant::now();
        let s = super::Scan::full(&super::SelfProcess, &[]);
        let secs = t.elapsed().as_secs_f64();
        eprintln!(
            "{:.2} GiB in {secs:.2} s = {:.2} GiB/s, {} candidates",
            s.bytes_scanned as f64 / (1u64 << 30) as f64,
            s.bytes_scanned as f64 / (1u64 << 30) as f64 / secs,
            s.candidates.len()
        );
        drop(v);
    }
}
