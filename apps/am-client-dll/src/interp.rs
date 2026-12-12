//! Where another player's character is drawn: a short history of the
//! states their game sent, played back a little in the past so there are
//! (nearly) always two real states to move between.
//!
//! States are spaced by the **sender's** clock, not by when they arrived:
//! the network and the server's ticks deliver them in bursts and gaps, and
//! timing by arrival would show those as changes of speed. How far in the
//! past to play is learned from how late states come, and changes slowly
//! enough not to be seen.
//!
//! Past the newest state a character carries on for a moment, then stands.
//! A jump too big to be walked is taken at once.
//!
//! Platform-free; times are seconds on any clock that only goes forward.

use std::collections::VecDeque;

/// Longest (s) a character carries on past the newest state.
pub const EXTRAPOLATE: f64 = 0.15;
/// A move between two states farther than this (m) is a teleport: no
/// sliding across it.
pub const SNAP: f32 = 8.0;
/// States kept per player.
const KEEP: usize = 32;
/// How many of the latest states the playback delay is learned from (3 s
/// at 20 Hz), and the share of them that must have come in time.
const LEARN: usize = 60;
const IN_TIME: f64 = 0.95;
/// Added to the learned delay (s): about a frame.
const MARGIN: f64 = 0.015;
/// Never more than this (s) behind the quickest state.
const MAX_DELAY: f64 = 0.5;
/// The delay before anything is known of the connection: two states at
/// 20 Hz.
const FIRST_DELAY: f64 = 0.1;
/// Seconds the delay changes per second: playback runs at most this much
/// too fast or too slow.
const SLEW: f64 = 0.08;
/// After a character was carried past the newest state, what that was off
/// by shrinks by this much a second (e-fold) instead of showing as a leap.
const BLEND: f64 = 8.0;
/// A delay this wrong (s) is put right at once.
const RESYNC: f64 = 1.0;
/// A gap this long (ms) on the sender's clock, or a step back, starts over.
const RESTART_MS: i32 = 2000;
/// Speeds are measured over at least this long (s) where there is the
/// history: positions are sampled between the sender's frames, so two
/// neighbouring states give a noisy speed.
const SPEED_OVER: f64 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    /// On the sender's clock, from the first state.
    t: f64,
    pos: [f32; 3],
    heading: f32,
}

/// What to draw at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub heading: f32,
    /// Metres a second around this moment (0 once past the newest state
    /// and its carry-on).
    pub vel: [f32; 3],
}

impl Pose {
    /// Horizontal metres a second.
    pub fn speed(&self) -> f32 {
        self.vel[0].hypot(self.vel[1])
    }
}

#[derive(Debug, Default)]
pub struct Track {
    samples: VecDeque<Sample>,
    /// The sender's clock at the newest state.
    last_ms: u32,
    /// For each recent state: how late it came to be moved towards (its
    /// arrival less the sending of the one before it), and its own transit.
    /// Both include the unknown difference between the two clocks.
    late: VecDeque<(f64, f64)>,
    /// Our clock less the sender's moment being shown, and when that was.
    delay: Option<(f64, f64)>,
    /// How the character was last drawn and the sender's moment it showed,
    /// if that was past the newest state; and what is still left of having
    /// been wrong there.
    ahead: Option<(Pose, f64)>,
    off: [f32; 3],
}

impl Track {
    /// A state stamped `sent_ms` on the sender's (wrapping) clock, received
    /// at `arrived`. Repeated and overtaken ones are ignored.
    pub fn push(&mut self, sent_ms: u32, arrived: f64, pos: [f32; 3], heading: f32) {
        if !arrived.is_finite() || !heading.is_finite() || pos.iter().any(|v| !v.is_finite()) {
            return;
        }
        let mut t = 0.0;
        if let Some(last) = self.samples.back().copied() {
            let step = sent_ms.wrapping_sub(self.last_ms) as i32;
            if (-RESTART_MS..=0).contains(&step) {
                return;
            }
            if step.unsigned_abs() > RESTART_MS as u32 {
                *self = Track::default();
            } else {
                t = last.t + f64::from(step) / 1000.0;
                self.late.push_back((arrived - last.t, arrived - t));
                while self.late.len() > LEARN {
                    self.late.pop_front();
                }
                if dist(last.pos, pos) > SNAP {
                    self.samples.clear();
                }
            }
        }
        self.last_ms = sent_ms;
        if self.delay.is_none() {
            self.delay = Some((arrived - t + FIRST_DELAY, arrived));
        }
        self.samples.push_back(Sample { t, pos, heading });
        while self.samples.len() > KEEP {
            self.samples.pop_front();
        }
    }

    /// The delay that has nearly every state there before it is needed.
    fn wanted_delay(&self) -> Option<f64> {
        let mut need: Vec<f64> = self.late.iter().map(|l| l.0).collect();
        if need.is_empty() {
            return None;
        }
        need.sort_by(f64::total_cmp);
        let i = ((need.len() - 1) as f64 * IN_TIME).floor() as usize;
        let quickest = self.late.iter().map(|l| l.1).fold(f64::MAX, f64::min);
        Some((need[i] + MARGIN).min(quickest + MAX_DELAY))
    }

    /// The pose to draw at `now`, once there is a state.
    pub fn at(&mut self, now: f64) -> Option<Pose> {
        let (mut delay, last) = self.delay?;
        if let Some(want) = self.wanted_delay() {
            let off = want - delay;
            let most = (now - last).max(0.0) * SLEW;
            delay += if off.abs() > RESYNC {
                off
            } else {
                off.clamp(-most, most)
            };
        }
        self.delay = Some((delay, now.max(last)));
        let t = now - delay;
        let mut pose = self.pose(t)?;
        if let Some((drawn, then)) = self.ahead.take() {
            // Off from where it would be by now, had nothing new come.
            let on = (t - then) as f32;
            let would: [f32; 3] = std::array::from_fn(|i| drawn.pos[i] + drawn.vel[i] * on);
            self.off = if dist(would, pose.pos) > SNAP {
                [0.0; 3]
            } else {
                std::array::from_fn(|i| would[i] - pose.pos[i])
            };
        }
        let left = (-(now - last).max(0.0) * BLEND).exp() as f32;
        for i in 0..3 {
            self.off[i] *= left;
            pose.pos[i] += self.off[i];
        }
        if self.samples.back().is_some_and(|s| t > s.t) {
            self.ahead = Some((pose, t));
            // All of it counted again from here.
            self.off = [0.0; 3];
        }
        Some(pose)
    }

    /// How far behind the newest possible state characters are drawn (s).
    pub fn lag(&self) -> f64 {
        let quickest = self.late.iter().map(|l| l.1).fold(f64::MAX, f64::min);
        match self.delay {
            Some((d, _)) if !self.late.is_empty() => d - quickest,
            _ => FIRST_DELAY,
        }
    }

    /// The pose at `t` on the sender's clock.
    fn pose(&self, t: f64) -> Option<Pose> {
        let first = self.samples.front()?;
        let still = |s: &Sample| Pose {
            pos: s.pos,
            heading: s.heading,
            vel: [0.0; 3],
        };
        if self.samples.len() == 1 || t <= first.t {
            return Some(still(first));
        }
        // The state after `t`, if it has come.
        if let Some(i) = self.samples.iter().position(|s| t <= s.t) {
            let (a, b) = (self.samples[i - 1], self.samples[i]);
            let k = ((t - a.t) / (b.t - a.t)) as f32;
            return Some(Pose {
                pos: lerp(a.pos, b.pos, k),
                heading: lerp_angle(a.heading, b.heading, k),
                vel: self.velocity(i),
            });
        }
        // Past the newest: on at its speed, briefly, then standing there.
        let n = self.samples.len() - 1;
        let b = self.samples[n];
        let vel = self.velocity(n);
        let over = (t - b.t).min(EXTRAPOLATE) as f32;
        Some(Pose {
            pos: std::array::from_fn(|i| b.pos[i] + vel[i] * over),
            heading: b.heading,
            vel: if t - b.t > EXTRAPOLATE { [0.0; 3] } else { vel },
        })
    }

    /// The speed of getting to state `i`, over `SPEED_OVER` before it.
    fn velocity(&self, i: usize) -> [f32; 3] {
        let b = self.samples[i];
        let from = (0..i)
            .rev()
            .find(|j| b.t - self.samples[*j].t >= SPEED_OVER - 1e-6)
            .unwrap_or(0);
        let a = self.samples[from];
        // Never over less than a frame: two states sent at once are noise.
        let dt = (b.t - a.t).max(0.016) as f32;
        std::array::from_fn(|i| (b.pos[i] - a.pos[i]) / dt)
    }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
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

    /// A repeatable 0..1.
    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(self.0 >> 8) / f64::from(1u32 << 24)
        }
    }

    /// What was drawn of a 7 m/s sprint along +y, at 60 frames a second:
    /// (time, y, speed). `trip` gives each state's way here in seconds, or
    /// `None` when it is lost; the server passes the newest state on every
    /// 50 ms, repeats included.
    fn sprint(
        secs: f64,
        mut trip: impl FnMut(f64) -> Option<f64>,
    ) -> (Vec<(f64, f32, f32)>, Track) {
        const START: u32 = u32::MAX - 3000; // the sender's clock wraps on the way
        let mut arrivals: Vec<(f64, u32, f32)> = Vec::new();
        for i in 0..(secs / 0.052) as usize {
            // 19.2 a second against the server's 20.
            let sent = i as f64 * 0.052;
            let server = (sent / 0.05).ceil() * 0.05;
            if let Some(d) = trip(sent) {
                let ms = START.wrapping_add((sent * 1000.0).round() as u32);
                arrivals.push((server + d, ms, 7.0 * sent as f32));
            }
        }
        arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut track, mut drawn, mut next) = (Track::default(), Vec::new(), 0);
        for f in 0..(secs * 60.0) as usize {
            let now = 1000.0 + f as f64 / 60.0;
            while next < arrivals.len() && 1000.0 + arrivals[next].0 <= now {
                let (at, ms, y) = arrivals[next];
                track.push(ms, 1000.0 + at, [0.0, y, 0.0], 0.0);
                next += 1;
            }
            if let Some(p) = track.at(now) {
                drawn.push((now - 1000.0, p.pos[1], p.speed()));
            }
        }
        (drawn, track)
    }

    /// The slowest and fastest the drawn character moved between frames,
    /// after the first 5 s and before the last.
    fn pace(drawn: &[(f64, f32, f32)], secs: f64) -> (f32, f32) {
        drawn
            .windows(2)
            .filter(|w| w[0].0 > 5.0 && w[1].0 < secs - 1.0)
            .map(|w| (w[1].1 - w[0].1) * 60.0)
            .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
    }

    #[test]
    fn a_steady_run_stays_steady_over_a_jittery_network() {
        let mut r = Rng(7);
        // 30 ms there, up to 60 ms more at random.
        let (drawn, track) = sprint(20.0, |_| Some(0.03 + 0.06 * r.next()));
        let (lo, hi) = pace(&drawn, 20.0);
        assert!(lo > 6.0 && hi < 8.0, "{lo}..{hi} m/s for 7");
        for (t, _, v) in drawn.iter().filter(|d| d.0 > 5.0 && d.0 < 19.0) {
            assert!((v - 7.0).abs() < 0.2, "{v} m/s at {t}");
        }
        assert!(track.lag() < 0.25, "{} s behind", track.lag());
    }

    #[test]
    fn bursts_never_throw_a_character_forward() {
        // Every second the network holds everything back for 120 ms, so
        // states come several at once.
        let (drawn, _) = sprint(20.0, |sent| {
            let into = sent.fract();
            Some(if into < 0.12 { 0.15 - into } else { 0.03 })
        });
        let (lo, hi) = pace(&drawn, 20.0);
        assert!(lo > -0.1 && hi < 14.0, "{lo}..{hi} m/s for 7");
        assert!(drawn.iter().all(|d| d.1 <= 7.0 * d.0 as f32 + 0.01));
    }

    #[test]
    fn a_stalled_connection_is_caught_up_without_a_leap() {
        // Nothing comes for half a second, once, then all of it.
        let (drawn, _) = sprint(20.0, |sent| {
            Some(if (10.0..10.5).contains(&sent) {
                10.53 - sent
            } else {
                0.03
            })
        });
        let (lo, hi) = pace(&drawn, 20.0);
        // It stands meanwhile and then runs after, over several frames.
        // (5 mm back as it comes to stand is not seen.)
        assert!(lo > -0.5 && hi < 25.0, "{lo}..{hi} m/s for 7");
        let end = drawn.iter().find(|d| d.0 > 12.0).unwrap();
        assert!((7.0 * end.0 as f32 - end.1) < 1.8, "{end:?}");
    }

    #[test]
    fn lost_states_are_bridged() {
        let mut r = Rng(3);
        let (drawn, _) = sprint(20.0, |_| (r.next() > 0.03).then_some(0.03));
        let (lo, hi) = pace(&drawn, 20.0);
        assert!(lo > 6.0 && hi < 8.0, "{lo}..{hi} m/s for 7");
    }

    #[test]
    fn a_good_network_is_shown_soon() {
        let (_, track) = sprint(20.0, |_| Some(0.01));
        // One state's gap (52 ms), the wait for the server's tick (up to
        // 50 ms) and the margin.
        assert!(track.lag() < 0.13, "{} s behind", track.lag());
    }

    /// 1.4 m/s along +y, a state every 50 ms, here at once.
    fn walk() -> Track {
        let mut t = Track::default();
        for i in 0..10u32 {
            t.push(
                i * 50,
                f64::from(i) * 0.05,
                [0.0, i as f32 * 0.07, 0.0],
                0.0,
            );
        }
        t
    }

    #[test]
    fn plays_back_between_real_states() {
        let t = walk();
        let p = t.pose(0.3).unwrap();
        assert!((p.pos[1] - 0.42).abs() < 1e-4, "{p:?}");
        assert!((p.speed() - 1.4).abs() < 1e-3);
        let p = t.pose(0.325).unwrap();
        assert!((p.pos[1] - 0.455).abs() < 1e-4, "{p:?}");
    }

    #[test]
    fn carries_on_briefly_then_stands_there() {
        let t = walk();
        // Newest state at 0.45 s, y 0.63.
        let p = t.pose(0.55).unwrap();
        assert!((p.pos[1] - 0.77).abs() < 1e-3 && p.speed() > 1.0, "{p:?}");
        // Not back to the newest state: that would be a step backwards.
        let p = t.pose(1.0).unwrap();
        assert!((p.pos[1] - 0.84).abs() < 1e-3, "{p:?}");
        assert_eq!(p.speed(), 0.0);
    }

    #[test]
    fn two_states_at_once_are_not_a_leap() {
        let mut t = walk();
        // The next state 1 ms after the last, 7 cm on.
        t.push(451, 0.451, [0.0, 0.70, 0.0], 0.0);
        let p = t.pose(0.6).unwrap();
        assert!(p.pos[1] < 1.1 && p.speed() < 2.5, "{p:?}");
    }

    #[test]
    fn teleports_are_not_slid_across() {
        let mut t = walk();
        t.push(500, 0.5, [100.0, 0.0, 0.0], 0.0);
        assert_eq!(t.pose(0.45).unwrap().pos, [100.0, 0.0, 0.0]);
        // Overtaken, repeated and bad states are dropped.
        t.push(400, 0.51, [0.0; 3], 0.0);
        t.push(500, 0.55, [0.0; 3], 0.0);
        t.push(600, 0.6, [f32::NAN, 0.0, 0.0], 0.0);
        t.push(600, 0.6, [0.0; 3], f32::NAN);
        assert_eq!(t.pose(5.0).unwrap().pos, [100.0, 0.0, 0.0]);
    }

    #[test]
    fn a_sender_that_starts_over_is_followed() {
        let mut t = walk();
        // Its clock went back (a new game), then on.
        t.push(u32::MAX - 100_000, 10.0, [1.0, 0.0, 0.0], 0.0);
        assert_eq!(t.at(10.0).unwrap().pos, [1.0, 0.0, 0.0]);
        t.push(u32::MAX - 99_950, 10.05, [1.0, 0.07, 0.0], 0.0);
        assert!((t.at(10.4).unwrap().pos[1] - 0.07).abs() < 0.3);
        assert!(Track::default().at(1.0).is_none());
    }

    #[test]
    fn headings_turn_the_short_way() {
        let mut t = Track::default();
        t.push(0, 0.0, [0.0; 3], 3.0);
        t.push(100, 0.1, [0.0; 3], -3.0);
        let h = t.pose(0.05).unwrap().heading;
        // Halfway from 3.0 to -3.0 through ±π, not through 0.
        assert!(h.abs() > 3.1, "{h}");
    }
}
