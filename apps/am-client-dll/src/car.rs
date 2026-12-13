//! A vehicle's state in the running title (build b99f876b), and the
//! bookkeeping for the local player's own car as a networked entity.
//!
//! Found on build b99f876b by reading live vehicles:
//! * A vehicle record has its model info at +0x20 (the model's name hash
//!   at info +0x60) and its world matrix at +0x40: rows right, forward,
//!   up and position, the position local to a 32 m cell whose number is
//!   the position row's w lane (as for characters, see [`crate::player`]).
//! * Its physics instance is at +0x38 (with a pointer back to the record
//!   at +0x48). The instance's body is at +0x28: the same matrix layout at
//!   +0x00, linear velocity (m/s, world) at +0x80 and angular velocity
//!   (rad/s) at +0x90, and a pointer back to the instance at +0xc0.
//!
//! Reads go through [`Memory`], so a stale pointer gives `None`.

use am_memscan::Memory;
use am_protocol::{EntityId, EntityState};

pub const MATRIX: usize = 0x40;
pub const MODEL_INFO: usize = 0x20;
pub const MODEL_NAME: usize = 0x60;
pub const PHYSICS: usize = 0x38;
pub const PHYSICS_OWNER: usize = 0x48;
pub const BODY: usize = 0x28;
pub const BODY_OWNER: usize = 0xc0;
pub const BODY_VELOCITY: usize = 0x80;
pub const BODY_SPIN: usize = 0x90;
pub const CELL: f32 = 32.0;

/// Rotation as three rows (right, forward, up), each a world direction.
pub type Rows = [[f32; 3]; 3];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CarState {
    /// The model's name hash.
    pub model: u32,
    pub pos: [f32; 3],
    pub rows: Rows,
    /// m/s, world.
    pub vel: [f32; 3],
}

fn rd<const N: usize>(mem: &dyn Memory, at: usize) -> Option<[u8; N]> {
    let mut b = [0u8; N];
    mem.read(at, &mut b).then_some(b)
}

fn u32_at(mem: &dyn Memory, at: usize) -> Option<u32> {
    rd(mem, at).map(u32::from_le_bytes)
}

fn ptr_at(mem: &dyn Memory, at: usize) -> Option<usize> {
    rd(mem, at)
        .map(u64::from_le_bytes)
        .filter(|p| *p >= 0x1_0000 && (p >> 47) == 0)
        .map(|p| p as usize)
}

fn floats<const N: usize>(mem: &dyn Memory, at: usize) -> Option<[f32; N]> {
    let mut out = [0f32; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = f32::from_bits(u32_at(mem, at + i * 4)?);
    }
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// The physics instance's state byte. Found on build b99f876b in the
/// game's wake (0x53f8750, through 0x736230): it leaves an instance whose
/// byte is 1 (active) or 3 (fixed) alone, and wakes one only when it is 2
/// (asleep). The body at [`BODY`] is not that: a car the game wakes for a
/// velocity change can be active without one.
pub const STATE: usize = 0x156;

/// A physics instance's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Physics {
    Active,
    Asleep,
    Fixed,
    /// Another value.
    Other(u8),
}

impl Physics {
    pub fn of(byte: u8) -> Self {
        match byte {
            1 => Physics::Active,
            2 => Physics::Asleep,
            3 => Physics::Fixed,
            b => Physics::Other(b),
        }
    }
}

/// The state of a vehicle's physics instance, checked through its back
/// pointer.
pub fn physics(mem: &dyn Memory, veh: usize) -> Option<Physics> {
    let phys = ptr_at(mem, veh + PHYSICS)?;
    if ptr_at(mem, phys + PHYSICS_OWNER)? != veh {
        return None;
    }
    let mut b = [0u8; 1];
    mem.read(phys + STATE, &mut b).then(|| Physics::of(b[0]))
}

/// The vehicle's physics body, checked through both back pointers.
pub fn body(mem: &dyn Memory, veh: usize) -> Option<usize> {
    let phys = ptr_at(mem, veh + PHYSICS)?;
    if ptr_at(mem, phys + PHYSICS_OWNER)? != veh {
        return None;
    }
    let body = ptr_at(mem, phys + BODY)?;
    (ptr_at(mem, body + BODY_OWNER)? == phys).then_some(body)
}

/// The world position and rotation from a 16-float matrix in the title's
/// layout (the position row's w lane is the cell).
pub fn from_matrix(m: &[f32; 16], cell_word: u32) -> ([f32; 3], Rows) {
    let pos = crate::player::world([m[12], m[13], m[14]], cell_word, CELL);
    let rows = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
    (pos, rows)
}

/// What the local game shows of the vehicle at `veh`.
pub fn read(mem: &dyn Memory, veh: usize) -> Option<CarState> {
    let info = ptr_at(mem, (veh & !0xf) + MODEL_INFO)?;
    let model = u32_at(mem, info + MODEL_NAME)?;
    let raw: [u32; 16] = {
        let mut out = [0u32; 16];
        for (i, v) in out.iter_mut().enumerate() {
            *v = u32_at(mem, veh + MATRIX + i * 4)?;
        }
        out
    };
    let m: [f32; 16] = std::array::from_fn(|i| f32::from_bits(raw[i]));
    if m[..15].iter().any(|v| !v.is_finite()) {
        return None;
    }
    let (pos, rows) = from_matrix(&m, raw[15]);
    // Only a real rotation: a stale record fails here.
    let unit = |r: [f32; 3]| (r[0] * r[0] + r[1] * r[1] + r[2] * r[2] - 1.0).abs() < 0.05;
    if !rows.iter().all(|r| unit(*r)) {
        return None;
    }
    let vel = body(mem, veh)
        .and_then(|b| floats::<3>(mem, b + BODY_VELOCITY))
        .unwrap_or([0.0; 3]);
    Some(CarState {
        model,
        pos,
        rows,
        vel,
    })
}

/// Pitch, roll and yaw (degrees, as [`EntityState::rot`] has them) of a
/// rotation: yaw turns about up from +y (heading, counter-clockwise),
/// pitch lifts the nose, roll tips the right side down.
pub fn euler(rows: &Rows) -> [f32; 3] {
    let [r, f, u] = rows;
    let pitch = f[2].clamp(-1.0, 1.0).asin();
    let roll = (-r[2]).atan2(u[2]);
    let yaw = (-f[0]).atan2(f[1]);
    [pitch.to_degrees(), roll.to_degrees(), yaw.to_degrees()]
}

/// The rows of [`euler`]'s angles: yaw, then pitch, then roll.
pub fn rows(rot: [f32; 3]) -> Rows {
    let [p, r, y] = rot.map(f32::to_radians);
    let (sp, cp) = p.sin_cos();
    let (sr, cr) = r.sin_cos();
    let (sy, cy) = y.sin_cos();
    let turn = |v: [f32; 3]| [cy * v[0] - sy * v[1], sy * v[0] + cy * v[1], v[2]];
    [
        turn([cr, sp * sr, -cp * sr]),
        turn([0.0, cp, sp]),
        turn([sr, -sp * cr, cp * cr]),
    ]
}

/// The network state of a car.
pub fn to_state(c: &CarState, seq: u32) -> EntityState {
    EntityState {
        seq,
        pos: c.pos,
        vel: c.vel,
        rot: euler(&c.rows),
    }
}

/// Where a remote car should be now: its newest state carried on along
/// its velocity for `age` seconds (at most [`CARRY`]).
pub fn reckon(s: &EntityState, age: f32) -> [f32; 3] {
    let t = age.clamp(0.0, CARRY);
    std::array::from_fn(|i| s.pos[i] + s.vel[i] * t)
}

/// Longest (s) a remote car is carried on past its newest state.
pub const CARRY: f32 = 0.5;

/// The velocity to give a remote car so it follows its owner: the owner's
/// own, plus a pull towards where it should be (`GAIN` per second of the
/// gap), capped so a large gap is a teleport instead.
/// The height is pulled at most [`CLIMB`] m/s: where the owner's ground is
/// not ours (or a bot sends a flat height), gravity wins and the car stays
/// on the ground instead of hopping.
pub fn follow(want: [f32; 3], here: [f32; 3], vel: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| {
        let pull = (want[i] - here[i]) * GAIN;
        vel[i]
            + if i == 2 {
                pull.clamp(-CLIMB, CLIMB)
            } else {
                pull
            }
    })
}

/// The most a remote car is pulled up or down (m/s) on top of its owner's
/// own climb.
pub const CLIMB: f32 = 1.0;

/// How far apart flat, and in height.
pub fn gaps(a: [f32; 3], b: [f32; 3]) -> (f32, f32) {
    ((a[0] - b[0]).hypot(a[1] - b[1]), a[2] - b[2])
}

/// Whether a car that sleeps may go on sleeping: it stands, and is where
/// and how it should be (to within 10 cm and about 3 degrees).
pub fn resting(gap: f32, vel: [f32; 3], here: &Rows, want: &Rows) -> bool {
    let turned = here.iter().zip(want).any(|(a, b)| {
        let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        dot < 0.9985
    });
    gap < 0.1 && dist(vel, [0.0; 3]) < 0.1 && !turned
}

pub const GAIN: f32 = 4.0;
/// A remote car farther than this (m) from where it should be is moved
/// there at once.
pub const SNAP: f32 = 6.0;
/// A remote car turned more than this (radians) from how it should be is
/// turned there at once.
pub const SNAP_TURN: f32 = 0.8;

/// The world rotation (axis times angle, radians) that turns `from` into
/// `to`: positive z turns counter-clockwise, as the heading does.
pub fn rotvec(from: &Rows, to: &Rows) -> [f32; 3] {
    // The rows are the car's axes in the world, so the turn is
    // to * from^T as matrices with those axes as columns.
    let q = |i: usize, j: usize| (0..3).map(|k| to[k][i] * from[k][j]).sum::<f32>();
    let v = [q(2, 1) - q(1, 2), q(0, 2) - q(2, 0), q(1, 0) - q(0, 1)];
    let s = 0.5 * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let c = 0.5 * (q(0, 0) + q(1, 1) + q(2, 2) - 1.0);
    if s > 1e-4 {
        let angle = s.atan2(c);
        return v.map(|x| x / (2.0 * s) * angle);
    }
    if c > 0.0 {
        return v.map(|x| x * 0.5);
    }
    // Half a turn: the axis from the largest diagonal entry.
    let i = (0..3)
        .max_by(|a, b| q(*a, *a).total_cmp(&q(*b, *b)))
        .unwrap_or(0);
    let ai = ((q(i, i) + 1.0) * 0.5).max(0.0).sqrt().max(1e-6);
    let axis: [f32; 3] = std::array::from_fn(|j| if j == i { ai } else { q(i, j) / (2.0 * ai) });
    axis.map(|x| x * std::f32::consts::PI)
}

/// How far (radians) two rotations are apart.
pub fn angle(a: &Rows, b: &Rows) -> f32 {
    dist(rotvec(a, b), [0.0; 3])
}

/// The fastest a remote car is told to turn (rad/s).
pub const MAX_TURN: f32 = 6.0;

/// How fast (rad/s, world) a remote car turned between two network states
/// `dt` seconds apart; none when they came too close together or too far
/// apart to tell.
pub fn turn_rate(prev: &Rows, now: &Rows, dt: f32) -> [f32; 3] {
    if !(0.02..=1.0).contains(&dt) {
        return [0.0; 3];
    }
    let w = rotvec(prev, now).map(|x| x / dt);
    let n = dist(w, [0.0; 3]);
    if n > MAX_TURN {
        w.map(|x| x * MAX_TURN / n)
    } else {
        w
    }
}

/// Per second of the rotation gap, as [`GAIN`] for the position.
pub const TURN_GAIN: f32 = 4.0;

/// The angular velocity to give a remote car: its owner's turn, plus a
/// pull towards how it should be turned.
pub fn spin(here: &Rows, want: &Rows, turn: [f32; 3]) -> [f32; 3] {
    let gap = rotvec(here, want);
    std::array::from_fn(|i| turn[i] + gap[i] * TURN_GAIN)
}

/// How a remote car is moved this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drive {
    /// Put where it should be first, and why.
    pub snap: Option<Snap>,
    pub vel: [f32; 3],
    pub spin: [f32; 3],
}

/// Why a remote car was put in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Snap {
    /// More than [`SNAP`] m off.
    Far,
    /// Near enough, but turned more than [`SNAP_TURN`] off.
    Turned,
}

/// The move that keeps a car at `here` on its network state. A car put in
/// place has no gap left to close, so it gets its owner's motion alone (the
/// pull over the old gap would throw it).
pub fn drive(
    here: ([f32; 3], &Rows),
    want: ([f32; 3], &Rows),
    vel: [f32; 3],
    turn: [f32; 3],
) -> Drive {
    let snap = if dist(here.0, want.0) > SNAP {
        Some(Snap::Far)
    } else if angle(here.1, want.1) > SNAP_TURN {
        Some(Snap::Turned)
    } else {
        None
    };
    if snap.is_some() {
        return Drive {
            snap,
            vel,
            spin: turn,
        };
    }
    Drive {
        snap: None,
        vel: follow(want.0, here.0, vel),
        spin: spin(here.1, want.1, turn),
    }
}

/// A place and rotation.
pub type Pose = ([f32; 3], Rows);
/// A velocity (m/s) and spin (rad/s) given to a car.
pub type Given = ([f32; 3], [f32; 3]);

/// What a remote car did over a few seconds, for the log: how often it was
/// put in place and why, and how fast the game moved and turned it against
/// what it was given.
#[derive(Debug, Default)]
pub struct Window {
    pub frames: u32,
    /// Frames its velocity was taken (or it rested where it should).
    pub fed: u32,
    pub far: u32,
    pub turned: u32,
    /// The largest gap a snap closed.
    pub worst: f32,
    /// Frames the full body was asked for.
    pub woke: u32,
    moved: f32,
    spun: f32,
    time: f32,
    sent_speed: f32,
    sent_turn: f32,
    /// Where it was left last frame, and what it was given then (none just
    /// after a snap).
    last: Option<(Pose, Given)>,
}

impl Window {
    /// One frame. `here`: where the game had the car before we moved it;
    /// `after`: where we left it (`here`, or the state after a snap); `dt`:
    /// seconds since the last frame; `sent`: the velocity and turn given.
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &mut self,
        here: ([f32; 3], Rows),
        after: ([f32; 3], Rows),
        dt: f32,
        gap: f32,
        snap: Option<Snap>,
        fed: bool,
        sent: ([f32; 3], [f32; 3]),
    ) {
        self.frames += 1;
        self.fed += u32::from(fed);
        match snap {
            Some(Snap::Far) => self.far += 1,
            Some(Snap::Turned) => self.turned += 1,
            None => {}
        }
        if snap.is_some() {
            self.worst = self.worst.max(gap);
        }
        // The motion since the last frame came from what was given then.
        if let Some(((p, r), given)) = self.last
            && dt > 0.0
            && dt < 1.0
        {
            self.moved += (here.0[0] - p[0]).hypot(here.0[1] - p[1]);
            self.spun += rotvec(&r, &here.1)[2];
            self.time += dt;
            self.sent_speed += given.0[0].hypot(given.0[1]) * dt;
            self.sent_turn += given.1[2] * dt;
        }
        // The game may apply a snap late, so the frame after one is left out.
        self.last = snap.is_none().then_some((after, sent));
    }

    /// The flat speed (m/s) and turn (rad/s, counter-clockwise) the game
    /// moved the car at, and what it was given, on average.
    pub fn rates(&self) -> Option<([f32; 2], [f32; 2])> {
        (self.time > 0.0).then(|| {
            let t = self.time;
            (
                [self.moved / t, self.spun / t],
                [self.sent_speed / t, self.sent_turn / t],
            )
        })
    }

    /// Starts a new window (where the car was left is kept).
    pub fn reset(&mut self) {
        *self = Window {
            last: self.last,
            ..Window::default()
        };
    }
}

/// Front axle to back axle (m) of a common road car: the wheel angle is
/// worked out from it, since remote cars send none.
pub const WHEELBASE: f32 = 2.7;
/// Full lock of road cars (radians).
pub const MAX_STEER: f32 = 0.6;

/// The front-wheel angle (radians, positive turns left) that makes a car
/// moving at `vel` along `rows` turn at `turn`, as a bicycle model; none
/// below walking speed, where the wheels are left as they are.
pub fn steer(vel: [f32; 3], rows: &Rows, turn: [f32; 3]) -> Option<f32> {
    let dot = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
    let ahead = dot(vel, rows[1]);
    if ahead.abs() < 1.0 {
        return None;
    }
    let yaw = dot(turn, rows[2]);
    Some(
        (WHEELBASE * yaw / ahead)
            .atan()
            .clamp(-MAX_STEER, MAX_STEER),
    )
}

pub fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// What to tell the server about the local player's cars.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Register this car (the server answers with its id for `token`).
    Create {
        token: u32,
        model: u32,
        state: EntityState,
    },
    /// The state of a registered car.
    State(EntityId, EntityState),
    /// The car is gone from the local game.
    Delete(EntityId),
}

#[derive(Debug, Clone, PartialEq)]
enum Reg {
    /// Asked for, no id yet.
    Asked(u32),
    Known(EntityId),
}

/// The cars the local player drove, by their record in the local game
/// (`key`: address and handle, so a reused slot is a new car).
#[derive(Debug, Default)]
pub struct Own {
    cars: Vec<((usize, u32), Reg, u32)>,
    next_token: u32,
}

/// Cars one player keeps registered at once; driving another drops the
/// oldest.
pub const MAX_OWN: usize = 4;

impl Own {
    /// One sync step. `driven`: the car the player drives now (key and
    /// state). `alive`: whether a car the player drove still exists, and
    /// its state then. `others`: whether a key is a car shown for another
    /// player (never registered as ours).
    pub fn step(
        &mut self,
        driven: Option<((usize, u32), CarState)>,
        alive: impl Fn((usize, u32)) -> Option<CarState>,
        others: impl Fn(usize) -> bool,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some((key, car)) = driven
            && !others(key.0)
            && !self.cars.iter().any(|(k, _, _)| *k == key)
        {
            if self.cars.len() >= MAX_OWN {
                let (_, reg, _) = self.cars.remove(0);
                if let Reg::Known(id) = reg {
                    out.push(Action::Delete(id));
                }
            }
            self.next_token = self.next_token.wrapping_add(1);
            let token = self.next_token;
            self.cars.push((key, Reg::Asked(token), 0));
            out.push(Action::Create {
                token,
                model: car.model,
                state: to_state(&car, 0),
            });
        }
        self.cars.retain_mut(|(key, reg, seq)| {
            let now = alive(*key);
            match (now, &*reg) {
                (Some(car), Reg::Known(id)) => {
                    *seq += 1;
                    out.push(Action::State(*id, to_state(&car, *seq)));
                    true
                }
                (Some(_), Reg::Asked(_)) => true,
                (None, Reg::Known(id)) => {
                    out.push(Action::Delete(*id));
                    false
                }
                // Gone before the answer: deleted when it comes.
                (None, Reg::Asked(_)) => true,
            }
        });
        out
    }

    /// The server's answer to a create. `Some(id)` when the car is gone
    /// already (delete it again).
    pub fn accepted(&mut self, token: u32, id: EntityId) -> bool {
        match self
            .cars
            .iter_mut()
            .find(|(_, r, _)| *r == Reg::Asked(token))
        {
            Some((_, reg, _)) => {
                *reg = Reg::Known(id);
                true
            }
            None => false,
        }
    }

    /// A car shown for another player is ours to simulate now.
    pub fn adopt(&mut self, key: (usize, u32), id: EntityId) {
        self.cars.retain(|(k, _, _)| *k != key);
        self.cars.push((key, Reg::Known(id), 0));
    }

    /// The server took a car away (deleted, or another player owns it now).
    pub fn lost(&mut self, id: EntityId) {
        self.cars.retain(|(_, r, _)| *r != Reg::Known(id));
    }

    /// The local record and handle of a registered car.
    pub fn key_of(&self, id: EntityId) -> Option<(usize, u32)> {
        self.cars
            .iter()
            .find(|(_, r, _)| *r == Reg::Known(id))
            .map(|(k, _, _)| *k)
    }

    /// The local record of a registered car.
    pub fn record_of(&self, id: EntityId) -> Option<usize> {
        self.cars
            .iter()
            .find(|(_, r, _)| *r == Reg::Known(id))
            .map(|(k, _, _)| k.0)
    }

    pub fn ids(&self) -> Vec<EntityId> {
        self.cars
            .iter()
            .filter_map(|(_, r, _)| match r {
                Reg::Known(id) => Some(*id),
                Reg::Asked(_) => None,
            })
            .collect()
    }

    pub fn clear(&mut self) {
        self.cars.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3)
    }

    #[test]
    fn a_parked_car_rests_and_a_moved_or_turned_one_does_not() {
        let r = rows([0.0, 0.0, 30.0]);
        let still = [0.0; 3];
        assert!(resting(0.05, still, &r, &r));
        assert!(resting(0.05, still, &r, &rows([0.0, 0.0, 32.0])));
        assert!(!resting(0.05, still, &r, &rows([0.0, 0.0, 35.0])));
        assert!(!resting(0.3, still, &r, &r));
        assert!(!resting(0.05, [1.0, 0.0, 0.0], &r, &r));
    }

    #[test]
    fn euler_round_trips() {
        for rot in [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 90.0],
            [10.0, -5.0, 135.0],
            [-30.0, 20.0, -60.0],
            [5.0, 170.0, 10.0],
        ] {
            let r = rows(rot);
            assert!(close(euler(&r), rot), "{rot:?} -> {:?}", euler(&r));
            for row in r {
                let n: f32 = row.iter().map(|v| v * v).sum();
                assert!((n - 1.0).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn yaw_matches_the_heading_convention() {
        // remote.rs: right (c, s, 0), forward (-s, c, 0) for heading h.
        let h = 0.7f32;
        let r = rows([0.0, 0.0, h.to_degrees()]);
        assert!(close(r[0], [h.cos(), h.sin(), 0.0]));
        assert!(close(r[1], [-h.sin(), h.cos(), 0.0]));
        assert!(close(r[2], [0.0, 0.0, 1.0]));
        // Nose up: forward climbs.
        assert!(rows([20.0, 0.0, 0.0])[1][2] > 0.3);
    }

    #[test]
    fn reckoning_carries_on_briefly() {
        let s = EntityState {
            seq: 1,
            pos: [0.0, 0.0, 0.0],
            vel: [10.0, 0.0, 0.0],
            rot: [0.0; 3],
        };
        assert_eq!(reckon(&s, 0.1), [1.0, 0.0, 0.0]);
        assert_eq!(reckon(&s, 5.0), [CARRY * 10.0, 0.0, 0.0]);
        assert_eq!(reckon(&s, -1.0), [0.0; 3]);
        let v = follow([1.0, 0.0, 0.0], [0.0; 3], [10.0, 0.0, 0.0]);
        assert_eq!(v, [10.0 + GAIN, 0.0, 0.0]);
    }

    #[test]
    fn rotation_gaps_have_the_heading_sign_and_size() {
        let a = rows([0.0, 0.0, 30.0]);
        let w = rotvec(&a, &rows([0.0, 0.0, 40.0]));
        assert!(close(w, [0.0, 0.0, 10f32.to_radians()]), "{w:?}");
        let w = rotvec(&a, &rows([0.0, 0.0, 20.0]));
        assert!(close(w, [0.0, 0.0, -10f32.to_radians()]), "{w:?}");
        assert!(close(rotvec(&a, &a), [0.0; 3]));
        // Nose up at heading 0: about the car's right axis (+x).
        let w = rotvec(&rows([0.0; 3]), &rows([15.0, 0.0, 0.0]));
        assert!(close(w, [15f32.to_radians(), 0.0, 0.0]), "{w:?}");
        // Half a turn and past it.
        assert!(
            (angle(&rows([0.0; 3]), &rows([0.0, 0.0, 180.0])) - std::f32::consts::PI).abs() < 1e-3
        );
        assert!((angle(&a, &rows([0.0, 0.0, -150.0])) - std::f32::consts::PI).abs() < 1e-3);
        assert!((angle(&a, &rows([0.0, 0.0, 100.0])) - 70f32.to_radians()).abs() < 1e-3);
    }

    #[test]
    fn turn_rate_and_spin_pull_towards_the_state() {
        let a = rows([0.0, 0.0, 0.0]);
        let b = rows([0.0, 0.0, 5.0]);
        let w = turn_rate(&a, &b, 0.05);
        assert!(close(w, [0.0, 0.0, 5f32.to_radians() / 0.05]), "{w:?}");
        // Too close together or apart to tell.
        assert_eq!(turn_rate(&a, &b, 0.001), [0.0; 3]);
        assert_eq!(turn_rate(&a, &b, 3.0), [0.0; 3]);
        // Capped.
        let w = turn_rate(&a, &rows([0.0, 0.0, 90.0]), 0.05);
        assert!((dist(w, [0.0; 3]) - MAX_TURN).abs() < 1e-3);
        // Behind the state: turned on towards it, on top of the owner's turn.
        let s = spin(&a, &b, [0.0, 0.0, 1.0]);
        assert!(close(s, [0.0, 0.0, 1.0 + 5f32.to_radians() * TURN_GAIN]));
    }

    #[test]
    fn the_height_is_pulled_gently() {
        // 3 m below its state: lifted at most CLIMB, on top of its climb.
        let v = follow([0.0, 0.0, 3.0], [0.0; 3], [0.0, 0.0, 0.5]);
        assert_eq!(v, [0.0, 0.0, 0.5 + CLIMB]);
        let v = follow([0.0, 0.0, -3.0], [0.0; 3], [0.0; 3]);
        assert_eq!(v, [0.0, 0.0, -CLIMB]);
        // Flat gaps are not capped.
        assert_eq!(follow([2.0, 0.0, 0.0], [0.0; 3], [0.0; 3])[0], 2.0 * GAIN);
        assert_eq!(gaps([3.0, 4.0, 1.0], [0.0, 0.0, 3.0]), (5.0, -2.0));
    }

    #[test]
    fn reads_the_physics_state_through_its_back_pointer() {
        let (veh, phys) = (0x2_0000_0000usize, 0x4_0000_0000usize);
        let mut m = Fake(Default::default());
        assert_eq!(physics(&m, veh), None);
        m.put(veh + PHYSICS, &(phys as u64).to_le_bytes());
        m.put(phys + PHYSICS_OWNER, &(veh as u64).to_le_bytes());
        for (b, want) in [
            (1, Physics::Active),
            (2, Physics::Asleep),
            (3, Physics::Fixed),
            (0, Physics::Other(0)),
        ] {
            m.put(phys + STATE, &[b]);
            assert_eq!(physics(&m, veh), Some(want));
        }
        // Another car's instance: not trusted.
        m.put(phys + PHYSICS_OWNER, &0x7_0000_0000u64.to_le_bytes());
        assert_eq!(physics(&m, veh), None);
    }

    #[test]
    fn the_window_tells_snaps_and_how_fast_the_game_moved_it() {
        let r0 = rows([0.0; 3]);
        let r1 = rows([0.0, 0.0, 4.0]);
        let sent = ([0.0, 8.0, 0.0], [0.0, 0.0, 0.8]);
        let mut w = Window::default();
        assert!(w.rates().is_none());
        w.frame(([0.0; 3], r0), ([0.0; 3], r0), 0.1, 0.0, None, true, sent);
        // 0.1 s later: moved 0.4 m and turned 4 degrees, half of what was sent.
        w.frame(
            ([0.0, 0.4, 0.0], r1),
            ([0.0, 0.4, 0.0], r1),
            0.1,
            0.3,
            None,
            true,
            sent,
        );
        let ([speed, turn], [sent_speed, sent_turn]) = w.rates().unwrap();
        assert!((speed - 4.0).abs() < 1e-3 && (sent_speed - 8.0).abs() < 1e-3);
        assert!((turn - 4f32.to_radians() / 0.1).abs() < 1e-3);
        assert!((sent_turn - 0.8).abs() < 1e-3);
        // Fallen 10 m behind: snapped to the state; the jump is not motion.
        let want = ([0.0, 10.4, 0.0], r1);
        w.frame(
            ([0.0, 0.4, 0.0], r1),
            want,
            0.1,
            10.0,
            Some(Snap::Far),
            false,
            sent,
        );
        // The game applied the snap late: still where it was. The frame
        // after a snap is left out either way.
        w.frame(
            ([0.0, 0.4, 0.0], r1),
            ([0.0, 0.4, 0.0], r1),
            0.1,
            10.0,
            None,
            true,
            sent,
        );
        assert_eq!((w.frames, w.fed, w.far, w.turned), (4, 3, 1, 0));
        assert_eq!(w.worst, 10.0);
        // 0.4 m in the two measured frames (0.2 s).
        assert!((w.rates().unwrap().0[0] - 2.0).abs() < 1e-3);
        w.reset();
        assert_eq!((w.frames, w.far), (0, 0));
        assert!(w.rates().is_none());
        // The place it was left, and what it was given, are kept across
        // windows; the motion is set against what was given before it.
        let faster = ([0.0, 20.0, 0.0], [0.0; 3]);
        w.frame(
            ([0.0, 1.2, 0.0], r1),
            ([0.0, 1.2, 0.0], r1),
            0.1,
            0.0,
            None,
            true,
            faster,
        );
        let ([speed, _], [given, _]) = w.rates().unwrap();
        assert!((speed - 8.0).abs() < 1e-3 && (given - 8.0).abs() < 1e-3);
    }

    #[test]
    fn a_car_put_in_place_is_not_thrown() {
        let (a, b) = (rows([0.0; 3]), rows([0.0, 0.0, 90.0]));
        let (vel, turn) = ([8.0, 0.0, 0.0], [0.0, 0.0, 0.5]);
        // Far off, or turned far off: placed, with its owner's motion only.
        for (pos, r, why) in [
            ([100.0, 0.0, 0.0], &a, Snap::Far),
            ([0.0; 3], &b, Snap::Turned),
            // Both: told as far.
            ([100.0, 0.0, 0.0], &b, Snap::Far),
        ] {
            let d = drive(([0.0; 3], &a), (pos, r), vel, turn);
            assert_eq!(d.snap, Some(why));
            assert_eq!((d.vel, d.spin), (vel, turn));
        }
        // Near: the gap is closed by its motion.
        let d = drive(([0.0; 3], &a), ([1.0, 0.0, 0.0], &a), vel, turn);
        assert_eq!(d.snap, None);
        assert_eq!(d.vel, [8.0 + GAIN, 0.0, 0.0]);
    }

    #[test]
    fn wheels_turn_with_the_bend_and_the_way_it_goes() {
        let r = rows([0.0, 0.0, 0.0]);
        // Forward along +y, turning left: wheels left.
        let left = steer([0.0, 10.0, 0.0], &r, [0.0, 0.0, 0.5]).unwrap();
        assert!((left - (WHEELBASE * 0.5 / 10.0).atan()).abs() < 1e-4);
        // The same turn backing up: wheels the other way.
        assert!(steer([0.0, -10.0, 0.0], &r, [0.0, 0.0, 0.5]).unwrap() < 0.0);
        // Straight on: straight wheels; a tight turn: full lock.
        assert_eq!(steer([0.0, 10.0, 0.0], &r, [0.0; 3]), Some(0.0));
        assert_eq!(steer([0.0, 2.0, 0.0], &r, [0.0, 0.0, 3.0]), Some(MAX_STEER));
        // Standing or sliding sideways: left alone.
        assert_eq!(steer([0.2, 0.3, 0.0], &r, [0.0, 0.0, 1.0]), None);
        assert_eq!(steer([8.0, 0.0, 0.0], &r, [0.0, 0.0, 1.0]), None);
    }

    struct Fake(std::collections::HashMap<usize, u8>);

    impl Fake {
        fn put(&mut self, at: usize, b: &[u8]) {
            for (i, v) in b.iter().enumerate() {
                self.0.insert(at + i, *v);
            }
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<am_memscan::Region> {
            Vec::new()
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            for (i, b) in buf.iter_mut().enumerate() {
                match self.0.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    #[test]
    fn reads_a_car_with_cell_and_body_velocity() {
        let (veh, info, phys, body) = (
            0x2_0000_0000usize,
            0x3_0000_0000,
            0x4_0000_0000,
            0x5_0000_0000,
        );
        let mut m = Fake(Default::default());
        m.put(veh + MODEL_INFO, &(info as u64).to_le_bytes());
        m.put(info + MODEL_NAME, &0xdead_beefu32.to_le_bytes());
        let r = rows([0.0, 0.0, 90.0]);
        let mut mat = [0f32; 16];
        for (i, row) in r.iter().enumerate() {
            mat[i * 4..i * 4 + 3].copy_from_slice(row);
        }
        mat[12..15].copy_from_slice(&[1.0, 2.0, 3.0]);
        for (i, v) in mat.iter().enumerate() {
            m.put(veh + MATRIX + i * 4, &v.to_le_bytes());
        }
        // Cell (-2, 3).
        let cell = (3u32 << 16) | u32::from((-2i16) as u16);
        m.put(veh + MATRIX + 60, &cell.to_le_bytes());
        // No body yet: no velocity, still a state.
        let c = read(&m, veh).unwrap();
        assert_eq!(c.model, 0xdead_beef);
        assert_eq!(c.pos, [-64.0 + 1.0, 96.0 + 2.0, 3.0]);
        assert_eq!(c.vel, [0.0; 3]);
        m.put(veh + PHYSICS, &(phys as u64).to_le_bytes());
        m.put(phys + PHYSICS_OWNER, &(veh as u64).to_le_bytes());
        m.put(phys + BODY, &(body as u64).to_le_bytes());
        m.put(body + BODY_OWNER, &(phys as u64).to_le_bytes());
        for (i, v) in [5.0f32, -1.0, 0.5].iter().enumerate() {
            m.put(body + BODY_VELOCITY + i * 4, &v.to_le_bytes());
        }
        assert_eq!(read(&m, veh).unwrap().vel, [5.0, -1.0, 0.5]);
        // A body that points elsewhere is not trusted.
        m.put(body + BODY_OWNER, &0x7_0000_0000u64.to_le_bytes());
        assert_eq!(read(&m, veh).unwrap().vel, [0.0; 3]);
        // A matrix that is not a rotation: not a car.
        m.put(veh + MATRIX, &3.0f32.to_le_bytes());
        assert!(read(&m, veh).is_none());
    }

    fn car(x: f32) -> CarState {
        CarState {
            model: 7,
            pos: [x, 0.0, 0.0],
            rows: rows([0.0; 3]),
            vel: [0.0; 3],
        }
    }

    #[test]
    fn own_cars_are_registered_sent_and_deleted() {
        let mut o = Own::default();
        let key = (0x1000, 0x44);
        let alive = std::cell::Cell::new(true);
        let is_alive = |_k| alive.get().then(|| car(1.0));
        let a = o.step(Some((key, car(1.0))), is_alive, |_| false);
        assert!(matches!(
            a[0],
            Action::Create {
                token: 1,
                model: 7,
                ..
            }
        ));
        assert_eq!(a.len(), 1, "no state before the id");
        // Still driving: no second create.
        assert!(
            o.step(Some((key, car(1.0))), is_alive, |_| false)
                .is_empty()
        );
        assert!(o.accepted(1, 42));
        assert!(!o.accepted(1, 43), "answered once");
        let a = o.step(None, is_alive, |_| false);
        assert!(matches!(
            a[..],
            [Action::State(42, EntityState { seq: 1, .. })]
        ));
        let a = o.step(None, is_alive, |_| false);
        assert!(matches!(
            a[..],
            [Action::State(42, EntityState { seq: 2, .. })]
        ));
        assert_eq!(o.record_of(42), Some(0x1000));
        alive.set(false);
        assert_eq!(o.step(None, is_alive, |_| false), vec![Action::Delete(42)]);
        assert!(o.ids().is_empty());
    }

    #[test]
    fn cars_shown_for_others_are_not_registered_and_the_oldest_goes() {
        let mut o = Own::default();
        let live = |_k| Some(car(0.0));
        assert!(
            o.step(Some(((9, 1), car(0.0))), live, |r| r == 9)
                .is_empty()
        );
        for i in 0..MAX_OWN {
            o.step(Some(((i, 1), car(0.0))), live, |_| false);
            assert!(o.accepted(i as u32 + 1, 100 + i as u16));
        }
        let a = o.step(Some(((50, 1), car(0.0))), live, |_| false);
        assert_eq!(a[0], Action::Delete(100));
        assert!(matches!(a[1], Action::Create { .. }));
        // A slot reused by another car (new handle) is a new car.
        let mut o = Own::default();
        o.step(Some(((5, 1), car(0.0))), live, |_| false);
        let a = o.step(Some(((5, 2), car(0.0))), live, |_| false);
        assert!(matches!(a[0], Action::Create { token: 2, .. }));
        o.lost(1);
    }
}
