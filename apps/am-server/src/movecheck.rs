//! Movement checks: player states no player could have sent honestly.
//!
//! The server runs no game, so it cannot know where a player really is;
//! it can only see moves that are impossible between two states: numbers
//! that are not finite or outside the world, a speed above `max_speed`,
//! or a jump farther than `max_speed` allows in the time between them.
//!
//! Not flagged: the first minute and a half after joining (`join_grace`,
//! for the first spawn), the seconds after the server moves a player (`SetEntityCoords`
//! on their ped) or changes their routing bucket, a dead player and the
//! seconds after they stop being dead (respawns), falling (moving down is
//! not limited), and stalls: the time between two states is the sender's
//! (`time_ms`), at most a second more than the server saw, so a burst of
//! late states after a lost second is not a teleport.

use std::time::{Duration, Instant};

use am_protocol::{PlayerState, pose};
use serde::{Deserialize, Serialize};

/// After joining, until the first spawn has surely happened (the
/// default of `join_grace`).
pub const JOIN_GRACE: Duration = Duration::from_secs(90);
/// After the server moves a player, or they stop being dead.
pub const MOVE_GRACE: Duration = Duration::from_secs(3);
/// In `kick` mode: this many flags within [`KICK_WINDOW`] kick.
pub const KICK_AFTER: usize = 3;
pub const KICK_WINDOW: Duration = Duration::from_secs(60);
/// Slack on top of `max_speed` for one jump (metres), for rounding and the
/// game snapping a player to the ground.
const SLACK: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// No checks.
    Off,
    /// A warning in the server log.
    Log,
    /// The log and the `playerBadMovement` event for scripts.
    Event,
    /// The log, the event, and a kick after [`KICK_AFTER`] flags within
    /// [`KICK_WINDOW`].
    Kick,
}

/// `[movement]` in server.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MovementConfig {
    pub check: Mode,
    /// Metres a second no player goes faster than: the fastest vehicle,
    /// with room to spare.
    pub max_speed: f32,
    /// Seconds after joining that nothing but invalid states is flagged,
    /// for the first spawn.
    pub join_grace: u32,
}

impl Default for MovementConfig {
    fn default() -> Self {
        Self {
            check: Mode::Log,
            max_speed: am_protocol::limits::MAX_SPEED,
            join_grace: JOIN_GRACE.as_secs() as u32,
        }
    }
}

/// What was wrong with a state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bad {
    /// Not finite, or outside the world: the state is refused.
    Invalid,
    /// Its velocity, in metres a second.
    Speed { speed: f32 },
    /// A jump of `distance` metres in `seconds`.
    Teleport { distance: f32, seconds: f32 },
}

impl Bad {
    /// The reason scripts get: `invalid`, `speed` or `teleport`.
    pub fn reason(&self) -> &'static str {
        match self {
            Bad::Invalid => "invalid",
            Bad::Speed { .. } => "speed",
            Bad::Teleport { .. } => "teleport",
        }
    }
}

impl std::fmt::Display for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Bad::Invalid => write!(f, "invalid state (not finite or outside the world)"),
            Bad::Speed { speed } => write!(f, "speed {speed:.0} m/s"),
            Bad::Teleport { distance, seconds } => {
                write!(f, "moved {distance:.0} m in {seconds:.2} s")
            }
        }
    }
}

/// Checks `s`, arriving `now`, against the last state accepted from the
/// same player (and when it arrived). `excused`: in a grace period (see
/// the module docs); only invalid states are flagged then.
pub fn check(
    prev: Option<(&PlayerState, Instant)>,
    s: &PlayerState,
    now: Instant,
    excused: bool,
    max_speed: f32,
) -> Option<Bad> {
    if !s.plausible() {
        return Some(Bad::Invalid);
    }
    let dead = |s: &PlayerState| s.pose & pose::DEAD != 0;
    if excused || dead(s) || prev.is_some_and(|(p, _)| dead(p)) {
        return None;
    }
    let speed = s.vel.iter().map(|v| v * v).sum::<f32>().sqrt();
    if speed > max_speed {
        return Some(Bad::Speed { speed });
    }
    let (prev, at) = prev?;
    let sent = s.time_ms.wrapping_sub(prev.time_ms) as f32 / 1000.0;
    let seen = now.saturating_duration_since(at).as_secs_f32();
    let seconds = sent.min(seen + 1.0).max(0.05);
    let [dx, dy, dz] = [0, 1, 2].map(|i| s.pos[i] - prev.pos[i]);
    // Falling is not limited.
    let up = dz.max(0.0);
    let distance = (dx * dx + dy * dy + up * up).sqrt();
    (distance > max_speed * seconds + SLACK).then_some(Bad::Teleport { distance, seconds })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time_ms: u32, x: f32, z: f32) -> PlayerState {
        PlayerState {
            time_ms,
            pos: [x, 0.0, z],
            ..Default::default()
        }
    }

    const MAX: f32 = 200.0;

    #[test]
    fn honest_moves_pass() {
        let t = Instant::now();
        let a = at(1000, 0.0, 10.0);
        // Sprinting, driving fast, and falling a long way.
        for (b, secs) in [
            (at(1050, 0.4, 10.0), 0.05),
            (at(2000, 90.0, 10.0), 1.0),
            (at(1100, 0.0, -900.0), 0.1),
        ] {
            let now = t + Duration::from_secs_f32(secs);
            assert_eq!(check(Some((&a, t)), &b, now, false, MAX), None);
        }
    }

    #[test]
    fn teleports_and_speed_are_flagged() {
        let t = Instant::now();
        let a = at(1000, 0.0, 10.0);
        let far = at(1050, 500.0, 10.0);
        let now = t + Duration::from_millis(50);
        assert!(matches!(
            check(Some((&a, t)), &far, now, false, MAX),
            Some(Bad::Teleport { .. })
        ));
        // Straight up is a teleport too.
        let up = at(1050, 0.0, 400.0);
        assert!(check(Some((&a, t)), &up, now, false, MAX).is_some());
        let fast = PlayerState {
            vel: [300.0, 0.0, 0.0],
            ..a
        };
        assert_eq!(
            check(None, &fast, now, false, MAX),
            Some(Bad::Speed { speed: 300.0 })
        );
        let nan = at(1050, f32::NAN, 0.0);
        assert_eq!(check(None, &nan, now, true, MAX), Some(Bad::Invalid));
    }

    #[test]
    fn grace_death_and_stalls_are_not_flagged() {
        let t = Instant::now();
        let a = at(1000, 0.0, 10.0);
        let far = at(1050, 500.0, 10.0);
        let now = t + Duration::from_millis(50);
        assert_eq!(check(Some((&a, t)), &far, now, true, MAX), None);
        let dead = PlayerState {
            pose: pose::DEAD,
            ..a
        };
        assert_eq!(check(Some((&dead, t)), &far, now, false, MAX), None);
        // A second lost, then the late states all at once: the sender's
        // clock says a second passed.
        let late = at(2000, 150.0, 10.0);
        assert_eq!(check(Some((&a, t)), &late, now, false, MAX), None);
        // A sender's clock claiming more time than passed counts only a
        // second more than the server saw.
        let liar = at(60_000, 2000.0, 10.0);
        assert!(check(Some((&a, t)), &liar, now, false, MAX).is_some());
    }

    #[test]
    fn modes_read_from_toml() {
        let c: MovementConfig = toml::from_str("check = \"kick\"\nmax_speed = 120.0").unwrap();
        assert_eq!(c.check, Mode::Kick);
        assert_eq!(c.max_speed, 120.0);
        assert_eq!(MovementConfig::default().check, Mode::Log);
    }
}
