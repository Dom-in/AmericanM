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
    /// Metres a second along the circle.
    pub speed: f32,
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
        tokio::spawn(async move {
            let mut last = Instant::now() - Duration::from_secs(2);
            while let Ok(d) = conn.read_datagram().await {
                let Ok(am_protocol::ServerDatagram::States { players, .. }) =
                    am_protocol::decode(&d)
                else {
                    continue;
                };
                let others: Vec<_> = players.iter().filter(|(id, _)| *id != me).collect();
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
        let (car, speed) = (o.car, if o.car.is_some() { o.speed } else { 1.5 });
        // The car's server id once the server answers.
        let car_id: Arc<Mutex<Option<am_protocol::EntityId>>> = Arc::new(Mutex::new(None));
        let car_seen = car_id.clone();
        tokio::spawn(async move {
            let start = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(50));
            let mut announced = false;
            let mut seq = 0u32;
            while !sender.closed() {
                tick.tick().await;
                let Some(center) = *target.lock().unwrap() else {
                    continue;
                };
                let (pos, vel, heading) =
                    orbit_at(center, radius, speed, start.elapsed().as_secs_f32());
                let state = |seq| am_protocol::EntityState {
                    seq,
                    pos,
                    vel,
                    rot: [0.0, 0.0, heading.to_degrees()],
                };
                if !announced {
                    announced = true;
                    println!(
                        "{} round ({:.1}, {:.1}, {:.1}) at {radius} m, {speed} m/s",
                        if car.is_some() { "driving" } else { "walking" },
                        center[0],
                        center[1],
                        center[2]
                    );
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
                sender.send(pos, vel, heading);
                if let Some(id) = *car_seen.lock().unwrap() {
                    seq += 1;
                    sender.send_entity(id, state(seq));
                }
            }
        });

        while let Some(msg) = s.next().await? {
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
}
