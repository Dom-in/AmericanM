//! The mouse in the game's pause menu: while it is open, a see-through
//! page over the game (`ui/pausemouse`) brings the pointer and reports
//! clicks; a left click on an entry picks it (the pad presses that move
//! the menu's selection there, then A), a right click goes back (B), and
//! the pointer over an entry selects it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub const RESOURCE: &str = "americanm-pausemouse";
pub const PAGE: &str = "pausemouse/index.html";

/// The menu is laid out for a 3840 x 2160 screen, scaled to the window
/// (letter-boxed to 16:9).
const LAYOUT_W: f32 = 3840.0;
const LAYOUT_H: f32 = 2160.0;
/// Entry rows: left edge, width, first row's top, row pitch, row height.
const ROW_X: f32 = 64.0;
const ROW_W: f32 = 960.0;
const ROW_Y: f32 = 448.0;
const ROW_PITCH: f32 = 144.0;
const ROW_H: f32 = 96.0;

/// A point of the window (`w` x `h` pixels) in layout coordinates.
pub fn to_layout(x: f32, y: f32, w: f32, h: f32) -> Option<(f32, f32)> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = (w / LAYOUT_W).min(h / LAYOUT_H);
    let (ox, oy) = ((w - LAYOUT_W * scale) / 2.0, (h - LAYOUT_H * scale) / 2.0);
    Some(((x - ox) / scale, (y - oy) / scale))
}

/// The entry row under a layout point, out of `rows`. The gap between two
/// rows counts for the nearer one.
pub fn row_at(lx: f32, ly: f32, rows: usize) -> Option<usize> {
    if !(ROW_X..ROW_X + ROW_W).contains(&lx) {
        return None;
    }
    let gap = (ROW_PITCH - ROW_H) / 2.0;
    let rel = ly - (ROW_Y - gap);
    if rel < 0.0 {
        return None;
    }
    let i = (rel / ROW_PITCH) as usize;
    (i < rows).then_some(i)
}

/// The pad presses that move the selection from row `from` to `target` of
/// `rows` (the list wraps around: down from the last row is the first),
/// then A when `pick`.
pub fn moves(from: usize, target: usize, rows: usize, pick: bool) -> Vec<u32> {
    use crate::input::{A, DOWN};
    let mut p = vec![DOWN; (target + rows - from % rows) % rows];
    if pick {
        p.push(A);
    }
    p
}

/// The pad presses that pick row `target` of `rows`, from anywhere in the
/// list: up to the first row (the selection stops there), down to the
/// target, then A.
pub fn presses(target: usize, rows: usize) -> Vec<u32> {
    use crate::input::{A, DOWN, UP};
    let mut p = vec![UP; rows.saturating_sub(1)];
    p.extend(std::iter::repeat_n(DOWN, target));
    p.push(A);
    p
}

/// What the page posted.
#[derive(Debug, PartialEq)]
pub enum Click {
    At {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        /// The pointer moved there; no button.
        hover: bool,
    },
    Back,
}

pub fn parse(text: &str) -> Option<Click> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("back").and_then(|b| b.as_bool()) == Some(true) {
        return Some(Click::Back);
    }
    let f = |k: &str| v.get(k).and_then(|n| n.as_f64()).map(|n| n as f32);
    Some(Click::At {
        x: f("x")?,
        y: f("y")?,
        w: f("w")?,
        h: f("h")?,
        hover: v.get("hover").and_then(|b| b.as_bool()) == Some(true),
    })
}

/// The game's pause menu (its first screen) is up.
static OPEN: AtomicBool = AtomicBool::new(false);

/// The entry last selected by the pointer. The menu opens on the entry it
/// was on when it closed (seen on build b99f876b), so this is kept.
static HOVER: AtomicUsize = AtomicUsize::new(0);

pub fn set_open(on: bool) {
    OPEN.store(on, Ordering::Relaxed);
    // Fewer rows than before (an entry went): the last one at most.
    let rows = rows();
    if HOVER.load(Ordering::Relaxed) >= rows {
        HOVER.store(rows - 1, Ordering::Relaxed);
    }
}

pub fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// The entry last selected by the pointer.
pub fn hovered() -> usize {
    HOVER.load(Ordering::Relaxed)
}

/// How many entries the menu shows now: Map, the resources' entries and
/// Settings when trimmed.
pub fn rows() -> usize {
    if crate::pmhook::trimmed() {
        2 + crate::pause_entries::count()
    } else {
        6
    }
}

/// What the page is told: how many entry rows it has.
pub fn page_message(rows: usize) -> String {
    format!(r#"{{"type":"americanm:pausemouse","rows":{rows}}}"#)
}

/// A message from the page.
pub fn from_page(text: &str) {
    if !open() || !crate::input::taps_done() {
        return;
    }
    match parse(text) {
        Some(Click::Back) => crate::input::tap(crate::input::B),
        Some(Click::At { x, y, w, h, hover }) => {
            let n = rows();
            let Some(i) = to_layout(x, y, w, h).and_then(|(lx, ly)| row_at(lx, ly, n)) else {
                return;
            };
            let was = HOVER.swap(i, Ordering::Relaxed);
            // Where the selection really is, when the menu's icons tell.
            let taps = match crate::pmhook::menu_selected() {
                Some(at) => moves(at, i, n, !hover),
                None => match hover {
                    // The selection may have been moved with the keys since;
                    // with two entries one press settles it either way.
                    true if i == was => return,
                    true if n == 2 => vec![[crate::input::UP, crate::input::DOWN][i]],
                    false if n == 2 => presses(i, n),
                    // More entries: from where the pointer last put it.
                    _ => moves(was, i, n, !hover),
                },
            };
            for b in taps {
                crate::input::tap(b);
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{A, DOWN, UP};

    #[test]
    fn window_points_map_to_rows() {
        // 1920 x 1080: half the layout.
        let (lx, ly) = to_layout(100.0, 250.0, 1920.0, 1080.0).unwrap();
        assert_eq!((lx, ly), (200.0, 500.0));
        assert_eq!(row_at(lx, ly, 2), Some(0));
        let (lx, ly) = to_layout(100.0, 300.0, 1920.0, 1080.0).unwrap();
        assert_eq!(row_at(lx, ly, 2), Some(1));
        assert_eq!(row_at(lx, ly, 1), None);
        // Right of the list, above it.
        assert_eq!(row_at(1500.0, 500.0, 6), None);
        assert_eq!(row_at(200.0, 300.0, 6), None);
        // A wider window: bars left and right.
        let (lx, _) = to_layout(240.0, 0.0, 2400.0, 1080.0).unwrap();
        assert_eq!(lx, 0.0);
    }

    #[test]
    fn picking_goes_to_the_top_then_down() {
        assert_eq!(presses(0, 2), vec![UP, A]);
        assert_eq!(presses(1, 2), vec![UP, DOWN, A]);
        assert_eq!(presses(2, 6), vec![UP, UP, UP, UP, UP, DOWN, DOWN, A]);
    }

    #[test]
    fn moving_wraps_down_to_the_target() {
        assert_eq!(moves(0, 0, 2, true), vec![A]);
        assert_eq!(moves(0, 1, 2, true), vec![DOWN, A]);
        assert_eq!(moves(1, 0, 2, true), vec![DOWN, A]);
        assert_eq!(moves(1, 0, 2, false), vec![DOWN]);
        assert_eq!(moves(4, 2, 6, true), vec![DOWN, DOWN, DOWN, DOWN, A]);
    }

    #[test]
    fn page_messages_parse() {
        assert_eq!(parse(r#"{"back":true}"#), Some(Click::Back));
        assert_eq!(
            parse(r#"{"x":1,"y":2,"w":30,"h":40}"#),
            Some(Click::At {
                x: 1.0,
                y: 2.0,
                w: 30.0,
                h: 40.0,
                hover: false
            })
        );
        assert_eq!(parse("{}"), None);
    }
}
