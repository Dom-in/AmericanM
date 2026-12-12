//! `americanm bot`: an emulated second player for testing sync on one PC.
//!
//! A real network client (its own throwaway key, the normal join and
//! datagrams), not a game: it reports a position it makes up, walking a
//! circle around the first other player it hears about (or around a fixed
//! point), and prints the other players' state it receives. Nothing about it
//! is hidden from the server; its name is whatever `--name` says.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;

pub struct Options {
    pub name: String,
    pub radius: f32,
    /// Where to start: the server streams others' state only to players that
    /// report a position, within its stream radius.
    pub around: [f32; 3],
    /// Stay round `around` instead of following the first player seen.
    pub fixed: bool,
    /// Drive a car of this model (name hash) instead of walking: it is
    /// registered as the bot's own entity and its state sent like a
    /// player's game sends its car's.
    pub car: Option<u32>,
    /// Metres a second along the circle; [`WALK_SPEED`] on foot and
    /// [`CAR_SPEED`] in a car when not given.
    pub speed: Option<f32>,
    /// Run [`TOUR`] once round `around`, then leave (instead of walking
    /// for ever).
    pub tour: bool,
    /// Hop every this many seconds while walking, sending jump actions.
    pub jump_every: Option<f32>,
    /// Die every this many seconds alive, lying still for [`DEAD_FOR`].
    pub die_every: Option<f32>,
    /// A bad network for what the bot sends.
    pub impair: crate::netem::Impair,
    /// Every other player's state received, as CSV.
    pub log: Option<std::path::PathBuf>,
}

/// The bot's pace without `--speed`: walking, or driving.
pub const WALK_SPEED: f32 = 1.5;
pub const CAR_SPEED: f32 = 8.0;

/// Metres a second along the circle: `--speed`, or the default for
/// walking or driving.
pub fn speed_of(asked: Option<f32>, driving: bool) -> f32 {
    asked.unwrap_or(if driving { CAR_SPEED } else { WALK_SPEED })
}

/// One part of the tour: `secs` long, `speed` m/s along the circle.
pub struct Phase {
    pub name: &'static str,
    pub secs: f32,
    pub speed: f32,
    /// Turns on the spot, once round.
    pub spin: bool,
    /// Hops this high (metres), once a second, without moving.
    pub hop: f32,
}

const fn phase(name: &'static str, secs: f32, speed: f32) -> Phase {
    Phase {
        name,
        secs,
        speed,
        spin: false,
        hop: 0.0,
    }
}

/// About two minutes of what a player does, on one circle so the position
/// never jumps: what the other PC's game shows comes only from position,
/// velocity and heading (no crouch, and a jump is only a rise and fall:
/// actions are not synced yet, #16).
pub const TOUR: [Phase; 9] = [
    phase("stand", 15.0, 0.0),
    Phase {
        spin: true,
        ..phase("turn on the spot", 10.0, 0.0)
    },
    phase("walk", 20.0, 1.5),
    phase("jog", 20.0, 3.5),
    phase("sprint", 20.0, 7.0),
    phase("stop", 5.0, 0.0),
    Phase {
        hop: 0.6,
        ..phase("hop (height only)", 10.0, 0.0)
    },
    phase("walk back", 10.0, 1.5),
    phase("stand", 10.0, 0.0),
];

/// The tour's circle.
pub const TOUR_RADIUS: f32 = 10.0;

/// Where the tour is `t` seconds in: position, velocity, heading and the
/// phase; `None` once it is over.
pub fn tour_at(center: [f32; 3], t: f32) -> Option<([f32; 3], [f32; 3], f32, &'static Phase)> {
    let r = TOUR_RADIUS;
    // Angle along the circle, and the heading moving along it (facing +y at
    // the start, as in `orbit_at`).
    let mut angle = 0.0f32;
    let mut heading = 0.0f32;
    let mut start = 0.0f32;
    for p in &TOUR {
        let into = t - start;
        if into < p.secs {
            let a = angle + p.speed / r * into;
            let mut pos = [center[0] + r * a.cos(), center[1] + r * a.sin(), center[2]];
            let w = p.speed / r;
            let mut vel = [-r * w * a.sin(), r * w * a.cos(), 0.0];
            if p.speed > 0.0 {
                heading = (-vel[0]).atan2(vel[1]);
            }
            if p.spin {
                heading += std::f32::consts::TAU * into / p.secs;
            }
            if p.hop > 0.0 {
                // A hop each second.
                if let Some((dz, vz)) = hop(into.fract(), p.hop) {
                    pos[2] += dz;
                    vel[2] = vz;
                }
            }
            let heading = (heading + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            return Some((pos, vel, heading, p));
        }
        angle += p.speed / r * p.secs;
        if p.speed > 0.0 {
            let w = p.speed / r;
            heading = (r * w * angle.sin()).atan2(r * w * angle.cos());
        }
        start += p.secs;
    }
    None
}

/// How long a hop is in the air, in seconds.
pub const HOP_TIME: f32 = 0.7;

/// How long the bot lies dead with `--die-every`.
pub const DEAD_FOR: f32 = 5.0;

/// Whether the bot is dead `t` seconds in, alive `every` seconds then
/// dead for [`DEAD_FOR`], over and over.
pub fn dead_at(t: f32, every: f32) -> bool {
    t % (every + DEAD_FOR) >= every
}

/// A ballistic hop `height` metres high, `s` seconds after it started:
/// height above the ground and vertical speed; `None` once it landed.
pub fn hop(s: f32, height: f32) -> Option<(f32, f32)> {
    (0.0..HOP_TIME).contains(&s).then(|| {
        let g = 8.0 * height / (HOP_TIME * HOP_TIME);
        let v0 = g * HOP_TIME / 2.0;
        (v0 * s - g * s * s / 2.0, v0 - g * s)
    })
}

/// Milliseconds since 1970, to line up both PCs' logs.
fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// The bot's position `t` seconds into its walk round `center`, and its
/// heading (radians from +y, counter-clockwise, as the game client sends).
pub fn orbit_at(center: [f32; 3], radius: f32, speed: f32, t: f32) -> ([f32; 3], [f32; 3], f32) {
    let w = speed / radius.max(0.5);
    let a = w * t;
    let pos = [
        center[0] + radius * a.cos(),
        center[1] + radius * a.sin(),
        center[2],
    ];
    let vel = [-radius * w * a.sin(), radius * w * a.cos(), 0.0];
    let heading = (-vel[0]).atan2(vel[1]);
    (pos, vel, heading)
}

pub fn run(
    rt: &tokio::runtime::Runtime,
    sa: std::net::SocketAddr,
    pinned: Option<[u8; 32]>,
    o: Options,
) -> Result<()> {
    let identity = am_net::identity::Identity::generate();
    rt.block_on(async {
        let mut s = am_client_core::join(
            &am_client_core::JoinOptions {
                addr: sa,
                name: o.name.clone(),
                password: std::env::var("AMERICANM_PASSWORD").ok(),
                game_build: None,
                pinned,
            },
            &identity,
        )
        .await?;
        println!(
            "bot {} joined {} as player {} (key {})",
            o.name,
            s.info.name,
            s.player_id,
            am_net::identity::principal(&identity.public_key())
        );
        let me = s.player_id;
        let target: Arc<Mutex<Option<[f32; 3]>>> = Arc::new(Mutex::new(Some(o.around)));

        // Others' state: followed (unless --around) and printed every 2 s.
        let conn = s.conn.clone();
        let follow = !o.fixed;
        let seen = target.clone();
        let moved = target.clone();
        let mut csv = match &o.log {
            Some(path) => {
                use std::io::Write;
                let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
                writeln!(
                    f,
                    "unix_ms,player,seq,x,y,z,vx,vy,vz,heading,pose,action,action_seq,action_ms"
                )?;
                println!("logging what arrives to {}", path.display());
                Some(f)
            }
            None => None,
        };
        let tour = o.tour;
        tokio::spawn(async move {
            let mut last = Instant::now() - Duration::from_secs(2);
            while let Ok(d) = conn.read_datagram().await {
                let Ok(am_protocol::ServerDatagram::States { players, .. }) =
                    am_protocol::decode(&d)
                else {
                    continue;
                };
                let others: Vec<_> = players.iter().filter(|(id, _)| *id != me).collect();
                if let Some(f) = &mut csv {
                    use std::io::Write;
                    let at = unix_ms();
                    for (id, st) in &others {
                        let _ = writeln!(
                            f,
                            "{at},{id},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.4},{},{},{},{}",
                            st.seq,
                            st.pos[0],
                            st.pos[1],
                            st.pos[2],
                            st.vel[0],
                            st.vel[1],
                            st.vel[2],
                            st.heading,
                            st.pose,
                            st.action,
                            st.action_seq,
                            st.action_ms
                        );
                    }
                    let _ = f.flush();
                }
                // On the tour the bot stays where it started.
                let follow = follow && !tour;
                if follow && let Some((_, st)) = others.first() {
                    *seen.lock().unwrap() = Some(st.pos);
                }
                if last.elapsed() >= Duration::from_secs(2) && !others.is_empty() {
                    last = Instant::now();
                    for (id, st) in others {
                        println!(
                            "sees player {id} at ({:.1}, {:.1}, {:.1}) heading {:.2}",
                            st.pos[0], st.pos[1], st.pos[2], st.heading
                        );
                    }
                }
            }
        });

        // Own state at 20 Hz once there is something to walk round.
        let sender = s.state_sender();
        let control = s.control_sender();
        let radius = o.radius;
        let (car, speed) = (o.car, speed_of(o.speed, o.car.is_some()));
        // The car's server id once the server answers.
        let car_id: Arc<Mutex<Option<am_protocol::EntityId>>> = Arc::new(Mutex::new(None));
        let car_seen = car_id.clone();
        let tour = o.tour && car.is_none();
        let jump_every = o.jump_every.filter(|_| car.is_none() && !tour);
        let die_every = o.die_every.filter(|_| car.is_none() && !tour);
        let impair = o.impair;
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            // Through a bad network if asked: every datagram is built now and
            // sent when the network would deliver it.
            let impaired = (!impair.is_off()).then(|| {
                println!("network: {impair}");
                crate::netem::spawn(sender.clone(), crate::netem::Netem::new(impair))
            });
            let send = |d: am_protocol::ClientDatagram| match &impaired {
                Some((tx, _)) => {
                    let _ = tx.send(d);
                }
                None => sender.send_datagram(&d),
            };
            let start = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(50));
            let mut announced = false;
            let mut seq = 0u32;
            let mut phase = "";
            let mut in_air = false;
            // Dead since, and where it fell.
            let mut fell: Option<([f32; 3], f32)> = None;
            // The tour runs round where the bot started.
            let tour_center = *target.lock().unwrap();
            while !sender.closed() {
                tick.tick().await;
                let Some(center) = *target.lock().unwrap() else {
                    continue;
                };
                let t = start.elapsed().as_secs_f32();
                let (pos, vel, heading) = if tour {
                    let Some((pos, vel, heading, p)) = tour_at(tour_center.unwrap_or(center), t)
                    else {
                        println!("{} tour over", unix_ms());
                        break;
                    };
                    if p.name != phase {
                        phase = p.name;
                        println!("{} {t:>6.1} s  {phase} ({} m/s)", unix_ms(), p.speed);
                    }
                    (pos, vel, heading)
                } else {
                    let (mut pos, mut vel, heading) = orbit_at(center, radius, speed, t);
                    if let Some((dz, vz)) = jump_every.and_then(|every| hop(t % every, 0.6)) {
                        pos[2] += dz;
                        vel[2] = vz;
                    }
                    (pos, vel, heading)
                };
                // Dying: health 0 and the dead pose, still where it fell, then
                // back where the walk has got to.
                let dead = die_every.is_some_and(|every| dead_at(t, every));
                if dead != fell.is_some() {
                    fell = dead.then_some((pos, heading));
                    sender.set_pose(if dead { am_protocol::pose::DEAD } else { 0 });
                    println!("{} {}", unix_ms(), if dead { "died" } else { "revived" });
                    let vitals = am_protocol::Vitals {
                        health: if dead { 0 } else { 200 },
                        armour: 0,
                        dead,
                        killer: None,
                    };
                    if control
                        .send(&am_protocol::ClientMsg::Vitals(vitals))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                let (pos, vel, heading) = match fell {
                    Some((p, h)) => (p, [0.0; 3], h),
                    None => (pos, vel, heading),
                };
                let ground = if tour {
                    tour_center.unwrap_or(center)
                } else {
                    center
                }[2];
                // Leaving the ground is a jump, coming back a landing.
                let airborne = car.is_none() && (vel[2] > 0.0 || pos[2] > ground + 0.01);
                if airborne != in_air {
                    in_air = airborne;
                    sender.set_pose(if airborne {
                        am_protocol::pose::IN_AIR
                    } else {
                        0
                    });
                    sender.act(if airborne {
                        am_protocol::action::JUMP
                    } else {
                        am_protocol::action::LAND
                    });
                }
                let state = |seq| am_protocol::EntityState {
                    seq,
                    pos,
                    vel,
                    rot: [0.0, 0.0, heading.to_degrees()],
                };
                if !announced {
                    announced = true;
                    if tour {
                        println!(
                            "touring round ({:.1}, {:.1}, {:.1}) at {TOUR_RADIUS} m, about {:.0} s",
                            center[0],
                            center[1],
                            center[2],
                            TOUR.iter().map(|p| p.secs).sum::<f32>()
                        );
                    } else {
                        println!(
                            "{} round ({:.1}, {:.1}, {:.1}) at {radius} m, {speed} m/s",
                            if car.is_some() { "driving" } else { "walking" },
                            center[0],
                            center[1],
                            center[2]
                        );
                    }
                    if let Some(model) = car {
                        let msg = am_protocol::ClientMsg::CreateEntity {
                            token: 1,
                            kind: am_protocol::EntityKind::Vehicle,
                            model,
                            state: state(0),
                        };
                        if control.send(&msg).await.is_err() {
                            break;
                        }
                    }
                }
                send(am_protocol::ClientDatagram::State(
                    sender.state(pos, vel, heading),
                ));
                if let Some(id) = *car_seen.lock().unwrap() {
                    seq += 1;
                    send(am_protocol::ClientDatagram::Entity(id, state(seq)));
                }
            }
            if let Some((tx, task)) = impaired {
                drop(tx);
                if let Ok(c) = task.await {
                    println!("network: {} datagrams sent, {} lost", c.sent, c.lost);
                }
            }
            let _ = done_tx.send(());
        });

        loop {
            let msg = tokio::select! {
                m = s.next() => match m? {
                    Some(m) => m,
                    None => break,
                },
                // The tour is over: leave.
                _ = &mut done_rx, if tour => break,
            };
            use am_protocol::ServerMsg as M;
            match msg {
                M::Kicked { reason } => {
                    println!("kicked: {reason}");
                    break;
                }
                M::PlayerJoined(p) => println!("* {} joined (player {})", p.name, p.id),
                M::PlayerLeft { id, reason } => println!("* player {id} left ({reason})"),
                M::Chat { from, text } => println!(
                    "<{}> {text}",
                    from.map_or("server".into(), |i| i.to_string())
                ),
                M::EntityMade { id, .. } => {
                    match id {
                        Some(id) => println!("car registered as entity {id}"),
                        None => println!("the server refused the car"),
                    }
                    *car_id.lock().unwrap() = id;
                }
                M::Teleport { pos } => {
                    println!(
                        "moved by the server to ({:.1}, {:.1}, {:.1})",
                        pos[0], pos[1], pos[2]
                    );
                    *moved.lock().unwrap() = Some(pos);
                }
                _ => {}
            }
        }
        println!("disconnected");
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dies_for_a_while_then_lives_again() {
        assert!(!dead_at(0.0, 20.0));
        assert!(!dead_at(19.9, 20.0));
        assert!(dead_at(20.0, 20.0));
        assert!(dead_at(24.9, 20.0));
        assert!(!dead_at(25.0, 20.0), "back after {DEAD_FOR} s");
        assert!(dead_at(45.5, 20.0), "and again");
    }

    #[test]
    fn walks_a_circle_at_walking_pace() {
        let c = [-2754.0, -2917.0, 12.0];
        for t in [0.0, 1.0, 7.5, 100.0] {
            let (p, v, _) = orbit_at(c, 6.0, 1.5, t);
            let r = ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2)).sqrt();
            assert!((r - 6.0).abs() < 1e-2, "radius {r}");
            assert_eq!(p[2], 12.0);
            let speed = (v[0] * v[0] + v[1] * v[1]).sqrt();
            assert!((speed - 1.5).abs() < 1e-3, "speed {speed}");
        }
        // Moving +y at t = 0: heading 0 (facing +y).
        assert!(orbit_at(c, 6.0, 1.5, 0.0).2.abs() < 1e-6);
    }

    #[test]
    fn speed_applies_on_foot_and_in_a_car() {
        assert_eq!(speed_of(None, false), WALK_SPEED);
        assert_eq!(speed_of(None, true), CAR_SPEED);
        assert_eq!(speed_of(Some(5.0), false), 5.0);
        assert_eq!(speed_of(Some(20.0), true), 20.0);
    }

    #[test]
    fn the_tour_never_jumps_and_moves_as_each_phase_says() {
        let c = [100.0, -50.0, 30.0];
        let total: f32 = TOUR.iter().map(|p| p.secs).sum();
        assert!((110.0..=130.0).contains(&total), "about two minutes");
        let dt = 0.05;
        let mut last = tour_at(c, 0.0).unwrap();
        let mut t = dt;
        while t < total - 1e-3 {
            let now = tour_at(c, t).unwrap();
            let step = ((now.0[0] - last.0[0]).powi(2) + (now.0[1] - last.0[1]).powi(2)).sqrt();
            // Never faster than the sprint, so no jump between phases.
            assert!(step <= 7.0 * dt + 1e-3, "jump of {step} m at {t:.2} s");
            assert!(
                (now.0[2] - c[2]).abs() <= 0.61 && now.0[2] >= c[2] - 1e-3,
                "height at {t}"
            );
            let flat = (now.1[0].powi(2) + now.1[1].powi(2)).sqrt();
            assert!((flat - now.3.speed).abs() < 1e-3, "{} at {t}", now.3.name);
            let r = ((now.0[0] - c[0]).powi(2) + (now.0[1] - c[1]).powi(2)).sqrt();
            assert!((r - TOUR_RADIUS).abs() < 1e-2);
            assert!(now.2.abs() <= std::f32::consts::PI + 1e-4);
            last = now;
            t += dt;
        }
        assert!(tour_at(c, total + 0.1).is_none());
        // While moving, the heading is the way it moves.
        let (_, v, h, p) = tour_at(c, 50.0).unwrap();
        assert_eq!(p.name, "jog");
        let face = [-h.sin(), h.cos()];
        let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
        assert!((face[0] - v[0] / len).abs() < 1e-3 && (face[1] - v[1] / len).abs() < 1e-3);
        // A hop goes up and comes down.
        let top = tour_at(c, 90.35).unwrap();
        assert_eq!(top.3.name, "hop (height only)");
        assert!(top.0[2] > c[2] + 0.55);
        assert!(tour_at(c, 90.9).unwrap().0[2] == c[2]);
    }
}
