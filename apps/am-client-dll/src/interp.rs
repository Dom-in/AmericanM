//! Where another player's character is drawn: a short history of the
//! states their game sent, played back a little in the past so there are
//! always two real states to move between (instead of guessing ahead from
//! a noisy velocity). Past the newest state it carries on along the last
//! movement for a moment, then stops. A jump too big to be walked is
//! taken at once.
//!
//! Platform-free; times are seconds on any clock that only goes forward.

use std::collections::VecDeque;

/// How far in the past (s) characters are drawn: two states at 20 Hz.
pub const DELAY: f32 = 0.1;
/// Longest (s) a character carries on past the newest state.
pub const EXTRAPOLATE: f32 = 0.15;
/// A move between two states farther than this (m) is a teleport: no
/// sliding across it.
pub const SNAP: f32 = 8.0;
/// States kept per player.
const KEEP: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    t: f32,
    pos: [f32; 3],
    heading: f32,
}

/// What to draw at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub heading: f32,
    /// Horizontal metres a second between the states around it (0 once
    /// past the newest and its carry-on).
    pub speed: f32,
}

#[derive(Debug, Default)]
pub struct Track {
    samples: VecDeque<Sample>,
}

impl Track {
    /// A state received at `t`. Older or same-time states are ignored.
    pub fn push(&mut self, t: f32, pos: [f32; 3], heading: f32) {
        if !t.is_finite() || pos.iter().any(|v| !v.is_finite()) {
            return;
        }
        if let Some(last) = self.samples.back() {
            if t <= last.t {
                return;
            }
            if dist(last.pos, pos) > SNAP {
                self.samples.clear();
            }
        }
        self.samples.push_back(Sample { t, pos, heading });
        while self.samples.len() > KEEP {
            self.samples.pop_front();
        }
    }

    /// The pose at `now` (drawn `DELAY` behind it), once there is a state.
    pub fn at(&self, now: f32) -> Option<Pose> {
        let t = now - DELAY;
        let first = self.samples.front()?;
        if self.samples.len() == 1 || t <= first.t {
            return Some(Pose {
                pos: first.pos,
                heading: first.heading,
                speed: 0.0,
            });
        }
        // Between two states.
        for w in self.samples.iter().collect::<Vec<_>>().windows(2) {
            let (a, b) = (w[0], w[1]);
            if t <= b.t {
                let k = (t - a.t) / (b.t - a.t);
                return Some(Pose {
                    pos: lerp(a.pos, b.pos, k),
                    heading: lerp_angle(a.heading, b.heading, k),
                    speed: hspeed(a, b),
                });
            }
        }
        // Past the newest: on along the last movement, briefly.
        let n = self.samples.len();
        let (a, b) = (self.samples[n - 2], self.samples[n - 1]);
        let over = t - b.t;
        if over > EXTRAPOLATE {
            return Some(Pose {
                pos: b.pos,
                heading: b.heading,
                speed: 0.0,
            });
        }
        let k = 1.0 + over / (b.t - a.t);
        Some(Pose {
            pos: lerp(a.pos, b.pos, k),
            heading: b.heading,
            speed: hspeed(&a, &b),
        })
    }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

fn hspeed(a: &Sample, b: &Sample) -> f32 {
    (b.pos[0] - a.pos[0]).hypot(b.pos[1] - a.pos[1]) / (b.t - a.t)
}

fn lerp(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}

/// Turns the short way round.
fn lerp_angle(a: f32, b: f32, k: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = (b - a + PI).rem_euclid(TAU) - PI;
    a + d * k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk() -> Track {
        // 1.4 m/s along +y, a state every 50 ms.
        let mut t = Track::default();
        for i in 0..10 {
            t.push(i as f32 * 0.05, [0.0, i as f32 * 0.07, 0.0], 0.0);
        }
        t
    }

    #[test]
    fn plays_back_between_real_states() {
        let t = walk();
        let p = t.at(0.3 + DELAY).unwrap();
        assert!((p.pos[1] - 0.42).abs() < 1e-4, "{p:?}");
        assert!((p.speed - 1.4).abs() < 1e-3);
        let p = t.at(0.325 + DELAY).unwrap();
        assert!((p.pos[1] - 0.455).abs() < 1e-4, "{p:?}");
    }

    #[test]
    fn carries_on_briefly_then_stops() {
        let t = walk();
        // Newest state at 0.45 s, y 0.63.
        let p = t.at(0.55 + DELAY).unwrap();
        assert!((p.pos[1] - 0.77).abs() < 1e-3 && p.speed > 1.0, "{p:?}");
        let p = t.at(1.0 + DELAY).unwrap();
        assert_eq!((p.pos[1], p.speed), (0.63, 0.0));
    }

    #[test]
    fn teleports_are_not_slid_across() {
        let mut t = walk();
        t.push(0.5, [100.0, 0.0, 0.0], 0.0);
        let p = t.at(0.45 + DELAY).unwrap();
        assert_eq!(p.pos, [100.0, 0.0, 0.0]);
        // Old and bad states are dropped.
        t.push(0.4, [0.0; 3], 0.0);
        t.push(0.6, [f32::NAN, 0.0, 0.0], 0.0);
        assert_eq!(t.at(5.0).unwrap().pos, [100.0, 0.0, 0.0]);
    }

    #[test]
    fn headings_turn_the_short_way() {
        let mut t = Track::default();
        t.push(0.0, [0.0; 3], 3.0);
        t.push(0.1, [0.0; 3], -3.0);
        let h = t.at(0.05 + DELAY).unwrap().heading;
        // Halfway from 3.0 to -3.0 through ±π, not through 0.
        assert!(h.abs() > 3.1, "{h}");
        assert!(Track::default().at(1.0).is_none());
    }
}
