//! Probe mode (`americanm launch --probe`): finds where this build keeps
//! the local player's transform, with the player's help, for milestone M1.
//!
//! In the game window, hold Ctrl+Shift and press:
//!
//! | Key | When | What |
//! |---|---|---|
//! | F1 | standing still | full scan: every transform in memory (a few seconds) |
//! | F2 | after standing still since the last key | drop what moved |
//! | F3 | after walking 5–50 m since the last key | drop what did not move that much |
//! | F4 | once few candidates are left | pointer chains from the title image, written to `probe-report.txt` |
//! | F5 | any time | positions read through the chains in `probe-watch.txt` |
//!
//! A high beep means a step is done, a low beep that it found nothing
//! (start again with F1). Everything is also logged to `logs/probe.log`.
//! Turning the camera without walking and pressing F2 removes camera
//! transforms, which move with the camera but not with the player.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use am_memscan::{Chain, Memory, Region, Rule, Scan, SelfProcess, follow, pointer_chains};

const FEW: usize = 64;

struct Probe {
    home: PathBuf,
    image: Region,
    log: Option<std::fs::File>,
    scan: Option<Scan>,
}

impl Probe {
    fn say(&mut self, text: &str) {
        if let Some(f) = &mut self.log {
            let _ = writeln!(f, "{text}");
            let _ = f.flush();
        }
    }

    fn step(&mut self, key: u8) {
        let started = Instant::now();
        let mem = SelfProcess;
        let ok = match key {
            1 => {
                self.say("F1 full scan…");
                let s = Scan::full(&mem, &[]);
                self.say(&format!(
                    "  {} candidates in {:.2} GiB, {:.1} s{}",
                    s.candidates.len(),
                    s.bytes_scanned as f64 / (1u64 << 30) as f64,
                    started.elapsed().as_secs_f64(),
                    if s.truncated {
                        " (truncated: refine, then scan again)"
                    } else {
                        ""
                    }
                ));
                let ok = !s.candidates.is_empty();
                self.scan = Some(s);
                ok
            }
            2 | 3 => {
                let rule = if key == 2 {
                    Rule::Still(0.05)
                } else {
                    Rule::Moved(2.0, 300.0)
                };
                let Some(mut s) = self.scan.take() else {
                    self.say("no scan yet: Ctrl+Shift+F1 first");
                    return beep(false);
                };
                let before = s.candidates.len();
                s.refine(&mem, rule);
                let after = s.candidates.len();
                self.say(&format!("F{key} {rule:?}: {before} -> {after} candidates"));
                if after <= FEW {
                    let list: Vec<String> = s
                        .candidates
                        .iter()
                        .map(|c| {
                            format!(
                                "  {:#x} {:?} ({:.2}, {:.2}, {:.2})",
                                c.addr, c.layout, c.pos[0], c.pos[1], c.pos[2]
                            )
                        })
                        .collect();
                    self.say(&list.join("\n"));
                }
                self.scan = Some(s);
                after > 0
            }
            4 => self.report(),
            5 => self.watch(),
            _ => return,
        };
        beep(ok);
    }

    fn report(&mut self) -> bool {
        let Some(s) = &self.scan else {
            self.say("no scan yet");
            return false;
        };
        if s.candidates.is_empty() || s.candidates.len() > FEW {
            let n = s.candidates.len();
            self.say(&format!(
                "F4 needs 1-{FEW} candidates, have {n}: keep refining (F2/F3)"
            ));
            return false;
        }
        let targets: Vec<usize> = s.candidates.iter().map(|c| c.addr).collect();
        let started = Instant::now();
        let chains = pointer_chains(&SelfProcess, self.image, &targets, 0x1000);
        let mut out = format!(
            "# AmericanM probe report\n# image {:#x}+{:#x}, build {}\n# {} chains in {:.1} s. Lines starting with `title+` can go into probe-watch.txt.\n",
            self.image.base,
            self.image.size,
            std::env::var("AMERICANM_GAME_BUILD").unwrap_or_default(),
            chains.len(),
            started.elapsed().as_secs_f64()
        );
        for c in &s.candidates {
            out += &format!(
                "\n## {:#x} {:?} ({:.2}, {:.2}, {:.2})\n",
                c.addr, c.layout, c.pos[0], c.pos[1], c.pos[2]
            );
            // The likeliest first: fewest hops, then the smallest offsets
            // (stray pointers near the object tend to have large ones).
            let mut mine: Vec<_> = chains
                .iter()
                .filter(|(t, _)| *t == c.addr)
                .map(|(_, chain)| chain)
                .collect();
            mine.sort_by_key(|ch| (ch.offsets.len(), ch.offsets.iter().sum::<usize>()));
            for chain in mine.into_iter().take(50) {
                out += &format!("{chain}\n");
            }
        }
        let path = self.home.join("probe-report.txt");
        let ok = std::fs::write(&path, out).is_ok();
        self.say(&format!(
            "F4 wrote {} ({} chains)",
            path.display(),
            chains.len()
        ));
        ok && !chains.is_empty()
    }

    fn watch(&mut self) -> bool {
        let path = self.home.join("probe-watch.txt");
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.say(&format!("F5: no {}", path.display()));
            return false;
        };
        let mut any = false;
        let mut lines = vec!["F5 watch:".to_owned()];
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("title+"))
        {
            let Some(chain) = Chain::parse(line) else {
                continue;
            };
            let pos = follow(&SelfProcess, self.image.base, &chain).and_then(|a| {
                let mut b = [0u8; 64];
                SelfProcess.read(a, &mut b).then(|| {
                    let m: [f32; 16] = std::array::from_fn(|i| {
                        f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
                    });
                    am_memscan::transform_position(&m)
                })?
            });
            any |= pos.is_some();
            lines.push(match pos {
                Some((p, l)) => format!("  {chain}  ({:.2}, {:.2}, {:.2}) {l:?}", p[0], p[1], p[2]),
                None => format!("  {chain}  -"),
            });
        }
        self.say(&lines.join("\n"));
        any
    }
}

fn beep(ok: bool) {
    if cfg!(test) {
        return;
    }
    use windows::Win32::System::Diagnostics::Debug::Beep;
    // SAFETY: plays a tone; blocks this probe thread only.
    let _ = unsafe { if ok { Beep(1200, 120) } else { Beep(300, 350) } };
}

/// The game window is in front: keys pressed in other programs are ignored.
fn ours_in_front() -> bool {
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: queries only.
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

fn down(vk: u16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: reads key state only.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

/// Runs until the process ends.
pub fn run(home: &Path, image: Region) {
    const VK_SHIFT: u16 = 0x10;
    const VK_CONTROL: u16 = 0x11;
    const VK_F1: u16 = 0x70;
    let log = std::fs::create_dir_all(home.join("logs"))
        .ok()
        .and_then(|_| std::fs::File::create(home.join("logs/probe.log")).ok());
    let mut p = Probe {
        home: home.to_owned(),
        image,
        log,
        scan: None,
    };
    p.say(&format!("probe ready; title image {:#x}+{:#x}. Hold Ctrl+Shift: F1 scan, F2 still, F3 moved, F4 report, F5 watch", image.base, image.size));
    let mut held = [false; 5];
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let chord = down(VK_CONTROL) && down(VK_SHIFT) && ours_in_front();
        for (i, h) in held.iter_mut().enumerate() {
            let now = chord && down(VK_F1 + i as u16);
            if now && !*h {
                p.step(i as u8 + 1);
            }
            *h = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static WORLD: AtomicUsize = AtomicUsize::new(0);

    #[repr(C, align(16))]
    struct Ped {
        _head: [u8; 0x90],
        matrix: [f32; 16],
    }

    #[test]
    fn scan_refine_report_and_watch_without_the_game() {
        let home = tempfile::tempdir().unwrap();
        let image = am_memscan::module_range(None).unwrap();
        let mut ped = Box::new(Ped {
            _head: [0; 0x90],
            matrix: [
                0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -811.5, 2243.25, 18.0,
                1.0,
            ],
        });
        let holder: Box<[usize; 4]> = Box::new([0, 0, &*ped as *const Ped as usize, 0]);
        WORLD.store(holder.as_ptr() as usize, Ordering::SeqCst);

        let mut p = Probe {
            home: home.path().to_owned(),
            image,
            log: None,
            scan: None,
        };
        // Tests running alongside make and move transforms of their own
        // (and can fill the scan up), so do as a player would: refine
        // until few are left, and start over when ours was lost.
        let mut left = 0;
        for _ in 0..3 {
            p.step(1);
            p.step(2);
            for _ in 0..5 {
                ped.matrix[12] += 9.0;
                p.step(3);
                p.step(2);
                left = p.scan.as_ref().unwrap().candidates.len();
                if left <= FEW {
                    break;
                }
            }
            if left > 0 {
                break;
            }
        }
        assert!((1..=FEW).contains(&left), "{left} candidates left");

        p.step(4);
        let report = std::fs::read_to_string(home.path().join("probe-report.txt")).unwrap();
        let want = Chain {
            root_rva: WORLD.as_ptr() as usize - image.base,
            offsets: vec![0x10, 0x90],
        };
        assert!(report.contains(&want.to_string()), "{report}");

        std::fs::write(
            home.path().join("probe-watch.txt"),
            format!("# mine\n{want}\n"),
        )
        .unwrap();
        assert!(p.watch());
        drop(holder);
    }
}
