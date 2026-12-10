//! The interest grid as the server uses it each tick: put every player in,
//! then ask who is near each one. `cargo bench -p am-server`.

use am_server::grid::Grid;
use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};

/// The default stream radius and the most players a client hears about.
const RADIUS: f32 = 400.0;
const MAX_VISIBLE: usize = 128;

/// `n` players spread over a square `side` metres wide (a fixed pattern).
fn players(n: u32, side: f32) -> Vec<(u32, [f32; 3])> {
    let mut seed = 0x9e37_79b9_u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * side
    };
    (0..n).map(|i| (i, [next(), next(), 5.0])).collect()
}

fn tick(players: &[(u32, [f32; 3])]) -> usize {
    let mut g = Grid::new(RADIUS / 2.0);
    for (id, p) in players {
        g.insert(*id, *p);
    }
    players
        .iter()
        .map(|(id, p)| g.near(*id, *p, RADIUS, MAX_VISIBLE).len())
        .sum()
}

fn grid(c: &mut Criterion) {
    let mut group = c.benchmark_group("grid_tick");
    // Spread over a city; and everyone in one square (an event).
    for (name, n, side) in [
        ("spread", 256, 6000.0),
        ("spread", 1024, 6000.0),
        ("crowd", 256, 200.0),
    ] {
        let ps = players(n, side);
        group.bench_with_input(BenchmarkId::new(name, n), &ps, |b, ps| {
            b.iter(|| tick(black_box(ps)))
        });
    }
    group.finish();
}

criterion_group!(benches, grid);
criterion_main!(benches);
