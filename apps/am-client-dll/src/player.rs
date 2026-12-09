//! The local player's position, read from the running title per build.
//!
//! Found with the probe and `am-memscan`'s `peek` example on build
//! b99f876b (docs/m1-probe.md): larp's `LOCAL_PLAYER` global (title +
//! 0xab56e38) points at the player's entity record, which holds its world
//! matrix at +0x40 (four rows of x, y, z, w: right, forward, up,
//! position). The position row is local to a square cell; its w lane is
//! the cell as two i16 (x low, y high). Reads only, through
//! `ReadProcessMemory`, so a stale pointer gives `None`, never a crash.

use am_memscan::Memory;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// RVA of the global that holds the local player's record (0: none yet).
    pub local_player_rva: usize,
    /// Offset of the world matrix inside the record.
    pub matrix: usize,
    /// Side of a cell in metres.
    pub cell_size: f32,
}

/// Build b99f876b74d4a77f… (the only one known).
pub const B99F876B: Layout = Layout {
    local_player_rva: 0x0ab5_6e38,
    matrix: 0x40,
    cell_size: 32.0,
};

pub fn layout_for(build: &str) -> Option<Layout> {
    build
        .starts_with("b99f876b74d4a77f03af5f878223b27b")
        .then_some(B99F876B)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub pos: [f32; 3],
    /// Radians from +y, counter-clockwise, from the matrix's forward row.
    pub heading: f32,
}

/// A position row's world coordinates.
pub fn world(local: [f32; 3], cell_word: u32, cell_size: f32) -> [f32; 3] {
    let cx = f32::from(cell_word as u16 as i16);
    let cy = f32::from((cell_word >> 16) as u16 as i16);
    [
        cx * cell_size + local[0],
        cy * cell_size + local[1],
        local[2],
    ]
}

pub fn read(mem: &dyn Memory, image_base: usize, l: &Layout) -> Option<Reading> {
    let mut p = [0u8; 8];
    if !mem.read(image_base + l.local_player_rva, &mut p) {
        return None;
    }
    let record = u64::from_le_bytes(p) as usize;
    if record == 0 {
        return None;
    }
    read_at(mem, record, l)
}

/// Where a character record is (any character, not only the player's).
pub fn read_at(mem: &dyn Memory, record: usize, l: &Layout) -> Option<Reading> {
    let mut b = [0u8; 64];
    if !mem.read(record + l.matrix, &mut b) {
        return None;
    }
    let f = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
    let m: [f32; 16] = std::array::from_fn(f);
    // Only a real transform: refuses a pointer that went stale.
    am_memscan::transform_position(&m)?;
    let pos = world([m[12], m[13], m[14]], m[15].to_bits(), l.cell_size);
    let heading = (-m[4]).atan2(m[5]);
    pos.iter()
        .all(|v| v.is_finite())
        .then_some(Reading { pos, heading })
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_memscan::Region;

    #[test]
    fn cells_add_to_local_positions() {
        // Cell (-86, -91), as read from the game.
        let w = world([-26.52, -1.94, 12.29], 0xffa5_ffaa, 32.0);
        assert_eq!(w, [-86.0 * 32.0 - 26.52, -91.0 * 32.0 - 1.94, 12.29]);
        assert_eq!(world([1.0, 2.0, 3.0], 0, 32.0), [1.0, 2.0, 3.0]);
    }

    /// Fake title memory: the global at its RVA, the record elsewhere.
    struct Fake {
        image: usize,
        record: usize,
        bytes: std::collections::HashMap<usize, u8>,
    }

    impl Fake {
        fn new(matrix: [u32; 16], null: bool) -> Self {
            let image = 0x1_4000_0000;
            let record = 0x2_0000_0000;
            let mut bytes = std::collections::HashMap::new();
            let ptr = if null { 0u64 } else { record as u64 };
            for (i, b) in ptr.to_le_bytes().into_iter().enumerate() {
                bytes.insert(image + B99F876B.local_player_rva + i, b);
            }
            for (j, w) in matrix.iter().enumerate() {
                for (i, b) in w.to_le_bytes().into_iter().enumerate() {
                    bytes.insert(record + B99F876B.matrix + j * 4 + i, b);
                }
            }
            Self {
                image,
                record,
                bytes,
            }
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<Region> {
            Vec::new()
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            for (i, b) in buf.iter_mut().enumerate() {
                match self.bytes.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    const GAME: [u32; 16] = [
        0x3f7683e1, 0x3e8a1386, 0x1f312bf1, 0x00000000, //
        0xbe8a1386, 0x3f7683e1, 0x206ab663, 0xbd6d9170, //
        0x1ea529e3, 0xa06df616, 0x3f7fffff, 0xbd6d9170, //
        0xc1d42856, 0xbff88d28, 0x4144b24c, 0xffa5ffaa,
    ];

    #[test]
    fn reads_the_player_through_the_global() {
        let mem = Fake::new(GAME, false);
        assert_ne!(mem.record, 0);
        let r = read(&mem, mem.image, &B99F876B).unwrap();
        assert!((r.pos[0] - (-86.0 * 32.0 - 26.52)).abs() < 0.01);
        assert!((r.pos[1] - (-91.0 * 32.0 - 1.942)).abs() < 0.01);
        // Forward row (-0.270, 0.963): turned about 0.27 rad left of +y.
        assert!((r.heading - 0.2735).abs() < 0.01, "{}", r.heading);
    }

    #[test]
    fn no_player_or_garbage_reads_as_none() {
        let mem = Fake::new(GAME, true);
        assert!(read(&mem, mem.image, &B99F876B).is_none());
        let mem = Fake::new([0x3f80_0000; 16], false);
        assert!(read(&mem, mem.image, &B99F876B).is_none());
        assert!(layout_for("deadbeef").is_none());
        assert!(layout_for(am_game_build()).is_some());
    }

    fn am_game_build() -> &'static str {
        "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93"
    }
}
