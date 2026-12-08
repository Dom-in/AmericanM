//! Interest management: which players each player hears about. Players are
//! bucketed in square cells; a query looks only at the cells the radius
//! touches, so the cost grows with how crowded an area is, not with the
//! server's total player count.

use std::collections::HashMap;

use am_protocol::PlayerId;

/// Players in one cell, with their positions.
type Cell = Vec<(PlayerId, [f32; 3])>;

pub struct Grid {
    cell: f32,
    cells: HashMap<(i32, i32), Cell>,
}

impl Grid {
    pub fn new(cell: f32) -> Self {
        Self {
            cell,
            cells: HashMap::new(),
        }
    }

    fn key(&self, p: [f32; 3]) -> (i32, i32) {
        (
            (p[0] / self.cell).floor() as i32,
            (p[1] / self.cell).floor() as i32,
        )
    }

    pub fn insert(&mut self, id: PlayerId, pos: [f32; 3]) {
        let k = self.key(pos);
        self.cells.entry(k).or_default().push((id, pos));
    }

    /// Others within `radius` of `pos`, nearest first, at most `max`.
    pub fn near(&self, me: PlayerId, pos: [f32; 3], radius: f32, max: usize) -> Vec<PlayerId> {
        let (cx, cy) = self.key(pos);
        let r = (radius / self.cell).ceil() as i32;
        let mut found: Vec<(f32, PlayerId)> = Vec::new();
        for x in cx - r..=cx + r {
            for y in cy - r..=cy + r {
                for (id, p) in self.cells.get(&(x, y)).into_iter().flatten() {
                    if *id == me {
                        continue;
                    }
                    let d2: f32 = (0..3).map(|i| (p[i] - pos[i]).powi(2)).sum();
                    if d2 <= radius * radius {
                        found.push((d2, *id));
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().take(max).map(|(_, id)| id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nearby_players_nearest_first() {
        let mut g = Grid::new(100.0);
        g.insert(1, [0.0, 0.0, 0.0]);
        g.insert(2, [50.0, 0.0, 0.0]);
        g.insert(3, [-30.0, 10.0, 0.0]);
        g.insert(4, [1000.0, 0.0, 0.0]);
        g.insert(5, [0.0, -399.0, 0.0]);
        assert_eq!(g.near(1, [0.0, 0.0, 0.0], 400.0, 10), [3, 2, 5]);
        assert_eq!(g.near(1, [0.0, 0.0, 0.0], 400.0, 2), [3, 2]);
        assert_eq!(
            g.near(4, [1000.0, 0.0, 0.0], 400.0, 10),
            Vec::<PlayerId>::new()
        );
    }

    #[test]
    fn a_crowd_is_cheap_to_query() {
        let mut g = Grid::new(100.0);
        for i in 0..2000u32 {
            g.insert(i, [(i % 50) as f32 * 200.0, (i / 50) as f32 * 200.0, 0.0]);
        }
        let t = std::time::Instant::now();
        for i in 0..2000u32 {
            let _ = g.near(
                i,
                [(i % 50) as f32 * 200.0, (i / 50) as f32 * 200.0, 0.0],
                400.0,
                64,
            );
        }
        assert!(
            t.elapsed() < std::time::Duration::from_millis(500),
            "{:?}",
            t.elapsed()
        );
    }
}
