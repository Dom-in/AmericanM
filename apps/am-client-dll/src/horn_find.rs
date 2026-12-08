//! Horn finder (`AMERICANM_HORN_FIND=1`): a reverse-engineering aid that
//! looks for where the driven vehicle keeps "the horn is sounding".
//!
//! While the local player drives, the vehicle object and the first bytes of
//! every object it points to are sampled every 100 ms, each sample labelled
//! by whether the horn control (H by default, see [`crate::input`]) is held. Bytes whose values while
//! held never overlap the values while not held are candidates; they go to
//! `logs/horn-find.txt` every two seconds. Samples within 300 ms of the key
//! changing are skipped (the game reacts a frame or more later).

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use am_memscan::{Memory, SelfProcess};

/// Bytes of the vehicle object sampled.
const OBJECT: usize = 0x3000;
/// Pointers followed: those in the object's first bytes, 8-byte aligned.
const POINTERS: usize = 0x1000;
/// Bytes sampled behind each pointer.
const POINTEE: usize = 0x200;
/// Samples needed with the key held and not held before reporting.
const ENOUGH: u16 = 10;
const SETTLE: Duration = Duration::from_millis(300);

/// Which byte values each sampled byte had, held and not held.
pub struct Stats {
    seen: Vec<[[u64; 4]; 2]>,
    count: Vec<[u16; 2]>,
}

/// Where a sampled byte is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// At this offset in the vehicle object.
    Object(usize),
    /// At `.1` in what the pointer at object offset `.0` points to.
    Behind(usize, usize),
}

fn place(i: usize) -> Place {
    if i < OBJECT {
        Place::Object(i)
    } else {
        let j = i - OBJECT;
        Place::Behind(j / POINTEE * 8, j % POINTEE)
    }
}

const SLOTS: usize = OBJECT + POINTERS / 8 * POINTEE;

impl Default for Stats {
    fn default() -> Self {
        Self {
            seen: vec![[[0; 4]; 2]; SLOTS],
            count: vec![[0; 2]; SLOTS],
        }
    }
}

impl Stats {
    /// Records byte `i` of a sample.
    pub fn add(&mut self, i: usize, value: u8, held: bool) {
        let h = usize::from(held);
        self.seen[i][h][usize::from(value >> 6)] |= 1 << (value & 63);
        self.count[i][h] = self.count[i][h].saturating_add(1);
    }

    /// Bytes seen often enough both ways whose values never overlapped,
    /// with the values seen (not held, held).
    pub fn candidates(&self) -> Vec<(Place, Vec<u8>, Vec<u8>)> {
        let values = |s: &[u64; 4]| -> Vec<u8> {
            (0..=255u8)
                .filter(|v| s[usize::from(v >> 6)] & (1 << (v & 63)) != 0)
                .collect()
        };
        (0..SLOTS)
            .filter(|&i| {
                let [a, b] = self.count[i];
                let [x, y] = &self.seen[i];
                a >= ENOUGH && b >= ENOUGH && x.iter().zip(y).all(|(p, q)| p & q == 0)
            })
            .map(|i| (place(i), values(&self.seen[i][0]), values(&self.seen[i][1])))
            .collect()
    }
}

/// Takes one sample of the vehicle at `veh`.
fn sample(mem: &dyn Memory, veh: usize, held: bool, stats: &mut Stats) {
    let mut obj = vec![0u8; OBJECT];
    if !mem.read(veh, &mut obj) {
        return;
    }
    for (i, &v) in obj.iter().enumerate() {
        stats.add(i, v, held);
    }
    let mut behind = [0u8; POINTEE];
    for k in 0..POINTERS / 8 {
        let p = u64::from_le_bytes(obj[k * 8..k * 8 + 8].try_into().unwrap()) as usize;
        if !(0x1_0000..0x7fff_ffff_0000).contains(&p) || !mem.read(p, &mut behind) {
            continue;
        }
        for (j, &v) in behind.iter().enumerate() {
            stats.add(OBJECT + k * POINTEE + j, v, held);
        }
    }
}

fn held() -> bool {
    crate::input::pressed().contains(&"horn")
}

fn report(path: &Path, veh: usize, stats: &Stats, samples: [u32; 2]) {
    let Ok(mut f) = std::fs::File::create(path) else {
        return;
    };
    let c = stats.candidates();
    let _ = writeln!(
        f,
        "vehicle {veh:#x}; samples not held {}, held {}; {} candidates",
        samples[0],
        samples[1],
        c.len()
    );
    for (p, off, on) in c.iter().take(400) {
        let at = match p {
            Place::Object(o) => format!("veh+{o:#x}"),
            Place::Behind(o, j) => format!("[veh+{o:#x}]+{j:#x}"),
        };
        let _ = writeln!(f, "{at}\tnot held {off:02x?}\theld {on:02x?}");
    }
}

/// Runs until the process ends.
pub fn run(home: &Path, base: usize) {
    let out = home.join("logs").join("horn-find.txt");
    let mut stats = Stats::default();
    let mut samples = [0u32; 2];
    let mut current = None;
    let mut was = false;
    let mut changed = Instant::now();
    let mut wrote = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let Some(veh) = crate::game_state::driven_vehicle(&SelfProcess, base) else {
            continue;
        };
        if current != Some(veh) {
            current = Some(veh);
            stats = Stats::default();
            samples = [0; 2];
        }
        let now = held();
        if now != was {
            was = now;
            changed = Instant::now();
        }
        if changed.elapsed() < SETTLE {
            continue;
        }
        sample(&SelfProcess, veh, now, &mut stats);
        samples[usize::from(now)] += 1;
        if wrote.elapsed() >= Duration::from_secs(2) {
            wrote = Instant::now();
            report(&out, veh, &stats, samples);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_byte_that_follows_the_key_is_a_candidate_and_noise_is_not() {
        let mut s = Stats::default();
        for n in 0..20u8 {
            let held = n % 2 == 0;
            s.add(5, u8::from(held), held); // follows the key
            s.add(6, n / 2, held); // changes regardless of the key
            s.add(7, 3, held); // never changes
            s.add(OBJECT + 2 * POINTEE + 4, if held { 0x80 } else { 0 }, held);
        }
        let c = s.candidates();
        let places: Vec<Place> = c.iter().map(|x| x.0).collect();
        assert_eq!(places, vec![Place::Object(5), Place::Behind(16, 4)]);
        assert_eq!((c[0].1.clone(), c[0].2.clone()), (vec![0], vec![1]));
    }

    #[test]
    fn too_few_samples_one_way_report_nothing() {
        let mut s = Stats::default();
        for _ in 0..20 {
            s.add(1, 0, false);
        }
        s.add(1, 1, true);
        assert!(s.candidates().is_empty());
    }
}
