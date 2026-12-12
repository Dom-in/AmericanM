//! A bad network for the bot's own datagrams: delay, jitter, loss and
//! reordering, the same for every run with the same seed. For testing
//! playback of other players against poor connections.

use std::collections::BTreeMap;
use std::time::Duration;

use am_client_core::StateSender;
use am_protocol::ClientDatagram;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// How long a reordered datagram is held back, on top of its delay, so the
/// next ones overtake it.
pub const REORDER_HOLD: Duration = Duration::from_millis(60);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Impair {
    pub delay_ms: u32,
    /// Each datagram's delay is `delay_ms` plus or minus up to this much
    /// (never below 0).
    pub jitter_ms: u32,
    /// Percent of datagrams dropped.
    pub loss: f32,
    /// Percent of datagrams held back [`REORDER_HOLD`] more.
    pub reorder: f32,
    pub seed: u64,
}

impl Impair {
    pub fn is_off(&self) -> bool {
        self.delay_ms == 0 && self.jitter_ms == 0 && self.loss == 0.0 && self.reorder == 0.0
    }
}

impl std::fmt::Display for Impair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "delay {} ms ± {} ms, loss {}%, reorder {}%, seed {}",
            self.delay_ms, self.jitter_ms, self.loss, self.reorder, self.seed
        )
    }
}

/// Decides each datagram's fate.
pub struct Netem {
    cfg: Impair,
    rng: u64,
}

impl Netem {
    pub fn new(cfg: Impair) -> Self {
        Self { cfg, rng: cfg.seed }
    }

    /// splitmix64, as a number in [0, 1).
    fn next(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 53) as f64
    }

    /// How long to hold the next datagram; `None` if it is lost.
    pub fn plan(&mut self) -> Option<Duration> {
        // Draw every number each time, so one setting does not change what
        // the others do with the same seed.
        let (lost, jitter, reorder) = (self.next(), self.next(), self.next());
        if lost * 100.0 < f64::from(self.cfg.loss) {
            return None;
        }
        let j = f64::from(self.cfg.jitter_ms) * (jitter * 2.0 - 1.0);
        let ms = (f64::from(self.cfg.delay_ms) + j).max(0.0);
        let mut d = Duration::from_secs_f64(ms / 1000.0);
        if reorder * 100.0 < f64::from(self.cfg.reorder) {
            d += REORDER_HOLD;
        }
        Some(d)
    }
}

/// Counts for the bot to print when it leaves.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub sent: u64,
    pub lost: u64,
}

/// A task sending what it is given through `netem`; it ends when the
/// returned sender is dropped (what is still held back is dropped too)
/// and gives the counts.
pub fn spawn(
    sender: StateSender,
    mut netem: Netem,
) -> (
    mpsc::UnboundedSender<ClientDatagram>,
    tokio::task::JoinHandle<Counts>,
) {
    let (tx, mut rx) = mpsc::unbounded_channel::<ClientDatagram>();
    let task = tokio::spawn(async move {
        let mut held: BTreeMap<(Instant, u64), ClientDatagram> = BTreeMap::new();
        let mut n = 0u64;
        let mut counts = Counts::default();
        loop {
            let next = held.keys().next().map(|(at, _)| *at);
            tokio::select! {
                d = rx.recv() => {
                    let Some(d) = d else { break };
                    match netem.plan() {
                        Some(delay) => {
                            n += 1;
                            held.insert((Instant::now() + delay, n), d);
                        }
                        None => counts.lost += 1,
                    }
                }
                () = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                    let now = Instant::now();
                    while let Some(entry) = held.first_entry() {
                        if entry.key().0 > now {
                            break;
                        }
                        sender.send_datagram(&entry.remove());
                        counts.sent += 1;
                    }
                }
            }
        }
        counts
    });
    (tx, task)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cfg: Impair, n: usize) -> Vec<Option<Duration>> {
        let mut net = Netem::new(cfg);
        (0..n).map(|_| net.plan()).collect()
    }

    #[test]
    fn the_same_seed_gives_the_same_network() {
        let cfg = Impair {
            delay_ms: 80,
            jitter_ms: 30,
            loss: 5.0,
            reorder: 2.0,
            seed: 7,
        };
        assert_eq!(run(cfg, 500), run(cfg, 500));
        assert_ne!(run(cfg, 500), run(Impair { seed: 8, ..cfg }, 500));
    }

    #[test]
    fn loss_delay_jitter_and_reorder_come_out_as_asked() {
        let cfg = Impair {
            delay_ms: 100,
            jitter_ms: 20,
            loss: 10.0,
            reorder: 0.0,
            seed: 1,
        };
        let out = run(cfg, 20_000);
        let lost = out.iter().filter(|d| d.is_none()).count() as f64 / out.len() as f64;
        assert!((lost - 0.10).abs() < 0.01, "lost {lost}");
        for d in out.iter().flatten() {
            assert!((80..=120).contains(&d.as_millis()), "{d:?}");
        }
        let held = run(
            Impair {
                reorder: 25.0,
                loss: 0.0,
                jitter_ms: 0,
                ..cfg
            },
            20_000,
        );
        let late = held
            .iter()
            .filter(|d| **d == Some(Duration::from_millis(100) + REORDER_HOLD))
            .count() as f64
            / held.len() as f64;
        assert!((late - 0.25).abs() < 0.01, "reordered {late}");
    }

    #[test]
    fn no_delay_never_goes_below_zero() {
        let out = run(
            Impair {
                jitter_ms: 50,
                seed: 3,
                ..Default::default()
            },
            1000,
        );
        assert!(
            out.iter()
                .all(|d| d.is_some_and(|d| d <= Duration::from_millis(50)))
        );
        assert!(Impair::default().is_off());
    }
}
