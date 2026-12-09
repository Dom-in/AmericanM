//! The mouse on the pause map, as on a PC: drag with the left button to
//! move the map, the wheel to zoom, a click to put a waypoint there.
//!
//! The map is the title's own screen and knows only the pad: the left stick
//! moves the map under a fixed reticle in the middle of the screen, the
//! triggers zoom (right in, left out), X puts a waypoint at the reticle (or
//! takes it away when one is there) and the left stick's click centres the
//! map on the player. So the mouse is turned into those inputs:
//!
//! - a drag asks the map to move as far as the mouse did; the left stick
//!   then moves it there at the map's own speed ([`PAN_SPEED`]);
//! - a wheel notch holds a trigger for [`NOTCH`];
//! - a click (left without a drag, or right) moves the clicked point under
//!   the reticle the same way, then presses X;
//! - the middle button centres on the player.
//!
//! Positions are in units of the window's client height (0..1 top to
//! bottom), so speeds do not depend on the resolution. Platform-free; the
//! pad hook ([`crate::input`]) feeds it.

/// How far the map moves in a second with the stick all the way, in client
/// heights (measured in game at the map's default zoom).
pub const PAN_SPEED: f32 = 0.55;
/// The stick's dead zone on the map: below it the map does not move.
pub const STICK_DEAD: f32 = 0.25;
/// How long a wheel notch holds a trigger, in seconds.
pub const NOTCH: f32 = 0.08;
/// Movement (client heights) before a press counts as a drag, not a click.
const DRAG_START: f32 = 0.006;
/// A pan smaller than this is done (client heights).
const PAN_DONE: f32 = 0.002;
/// Time constant of the pan's ending (seconds): what is left to do is done
/// at this many times its size per second, up to the top speed.
const PAN_EASE: f32 = 0.1;
/// The map's own easing after the stick lets go, before X is pressed.
const SETTLE: f32 = 0.25;
/// How long a button is held for a press, in seconds.
const PRESS: f32 = 0.1;
/// Clicks above this (the tab bar) are not on the map.
const TOP_BAR: f32 = 0.09;
/// A drag never asks for more than this at once (a runaway after a lost
/// button-up).
const PAN_MAX: f32 = 3.0;

/// The mouse at one pad reading.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// Cursor in the client area: x and y in client heights from the top
    /// left (x runs to the width / height ratio).
    pub x: f32,
    pub y: f32,
    pub left: bool,
    pub right: bool,
    pub middle: bool,
    /// Wheel notches since the last reading, up (away from the player)
    /// positive.
    pub wheel: i32,
}

/// What the mouse adds to the pad.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Out {
    /// Left stick, up positive.
    pub lx: f32,
    pub ly: f32,
    /// Left and right trigger.
    pub lt: f32,
    pub rt: f32,
    /// X (waypoint).
    pub x: bool,
    /// The left stick's click (centre on the player).
    pub ls: bool,
}

/// Something worth a log line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    DragStart,
    DragEnd,
    /// A click: the point (client heights) goes under the reticle.
    Click(f32, f32),
    /// X pressed for a click's waypoint.
    Waypoint,
    Zoom(i32),
    Centre,
}

#[derive(Debug, Default)]
pub struct MapMouse {
    was_open: bool,
    prev: Option<Sample>,
    /// Where the left button went down, and whether it became a drag.
    press: Option<(f32, f32)>,
    dragging: bool,
    /// A press held when the map opened: ignored until let go.
    stale: bool,
    /// How far the map content is still to move (client heights, screen
    /// directions: x right, y down).
    pan: (f32, f32),
    /// Trigger time still to hold: positive zooms in.
    zoom: f32,
    /// A click's waypoint waits for the pan, then the map's settling.
    waypoint: Option<f32>,
    x_hold: f32,
    ls_hold: f32,
}

impl MapMouse {
    /// One pad reading: `open` whether the map is up, `s` the mouse,
    /// `dt` seconds since the last reading, `centre` the reticle (client
    /// heights). Events go to `ev`.
    pub fn step(
        &mut self,
        open: bool,
        s: Sample,
        dt: f32,
        centre: (f32, f32),
        ev: &mut Vec<Event>,
    ) -> Out {
        let dt = dt.clamp(0.0, 0.1);
        if !open {
            *self = Self::default();
            return Out::default();
        }
        if !self.was_open {
            self.was_open = true;
            self.stale = s.left;
        }
        let prev = self.prev.replace(s).unwrap_or(s);
        let mut out = Out::default();

        // Left button: drag or click.
        if self.stale {
            self.stale = s.left;
        } else if s.left && !prev.left {
            self.press = Some((s.x, s.y));
            self.dragging = false;
        } else if let Some((px, py)) = self.press {
            if s.left {
                if !self.dragging && ((s.x - px).powi(2) + (s.y - py).powi(2)).sqrt() > DRAG_START {
                    self.dragging = true;
                    self.waypoint = None;
                    ev.push(Event::DragStart);
                    // The way to here counts too.
                    self.add_pan(s.x - px, s.y - py);
                } else if self.dragging {
                    self.add_pan(s.x - prev.x, s.y - prev.y);
                }
            } else {
                if self.dragging {
                    ev.push(Event::DragEnd);
                } else if py > TOP_BAR {
                    self.click(px, py, centre, ev);
                }
                self.press = None;
                self.dragging = false;
            }
        }
        if s.right && !prev.right && !self.dragging && s.y > TOP_BAR {
            self.click(s.x, s.y, centre, ev);
        }
        if s.middle && !prev.middle {
            self.ls_hold = PRESS;
            self.pan = (0.0, 0.0);
            self.waypoint = None;
            ev.push(Event::Centre);
        }
        if s.wheel != 0 {
            ev.push(Event::Zoom(s.wheel));
            // A turn the other way stops the zoom first.
            if (s.wheel > 0) != (self.zoom > 0.0) {
                self.zoom = 0.0;
            }
            self.zoom = (self.zoom + s.wheel as f32 * NOTCH).clamp(-1.0, 1.0);
        }

        // The pan: the stick pushes the map the way the content is to
        // move, against it (stick right moves the view right, the content
        // left); up on the stick is the content moving down.
        let len = (self.pan.0.powi(2) + self.pan.1.powi(2)).sqrt();
        if len > PAN_DONE && dt > 0.0 {
            // The speed follows what is left to do (so the stick moves
            // smoothly, never in one-frame pulses the map ignores), up to
            // the map's top speed.
            let f = (len / PAN_EASE / PAN_SPEED).min(1.0);
            let stick = STICK_DEAD + f * (1.0 - STICK_DEAD);
            let (dx, dy) = (self.pan.0 / len, self.pan.1 / len);
            out.lx = -dx * stick;
            out.ly = dy * stick;
            let done = (f * PAN_SPEED * dt).min(len);
            self.pan.0 -= dx * done;
            self.pan.1 -= dy * done;
        } else {
            self.pan = (0.0, 0.0);
            if let Some(w) = self.waypoint.as_mut() {
                *w -= dt;
                if *w <= 0.0 {
                    self.waypoint = None;
                    self.x_hold = PRESS;
                    ev.push(Event::Waypoint);
                }
            }
        }

        // Zoom.
        if self.zoom > 0.0 {
            out.rt = 1.0;
            self.zoom = (self.zoom - dt).max(0.0);
        } else if self.zoom < 0.0 {
            out.lt = 1.0;
            self.zoom = (self.zoom + dt).min(0.0);
        }

        if self.x_hold > 0.0 {
            out.x = true;
            self.x_hold -= dt;
        }
        if self.ls_hold > 0.0 {
            out.ls = true;
            self.ls_hold -= dt;
        }
        out
    }

    fn add_pan(&mut self, dx: f32, dy: f32) {
        self.pan.0 = (self.pan.0 + dx).clamp(-PAN_MAX, PAN_MAX);
        self.pan.1 = (self.pan.1 + dy).clamp(-PAN_MAX, PAN_MAX);
    }

    fn click(&mut self, x: f32, y: f32, centre: (f32, f32), ev: &mut Vec<Event>) {
        ev.push(Event::Click(x, y));
        self.add_pan(centre.0 - x, centre.1 - y);
        self.waypoint = Some(SETTLE);
    }
}

/// A scripted mouse for testing in game without one
/// (`AMERICANM_MAP_MOUSE_TEST`): a step a line, `<ms> <what>`, the time
/// counted from the map opening; `#` starts a comment. `<what>`:
/// `move <x> <y>` (client heights), `ldown`, `lup`, `rdown`, `rup`,
/// `mdown`, `mup`, `wheel <notches>`.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    steps: Vec<(u64, Step)>,
    next: usize,
    state: Sample,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Move(f32, f32),
    Button(u8, bool),
    Wheel(i32),
}

impl Script {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut steps = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let bad = || format!("line {}: {line:?}", n + 1);
            let w: Vec<&str> = line.split_whitespace().collect();
            let at: u64 = w[0].parse().map_err(|_| bad())?;
            let num = |i: usize| w.get(i).and_then(|v| v.parse::<f32>().ok()).ok_or_else(bad);
            let step = match w.get(1).copied() {
                Some("move") => Step::Move(num(2)?, num(3)?),
                Some("ldown") => Step::Button(0, true),
                Some("lup") => Step::Button(0, false),
                Some("rdown") => Step::Button(1, true),
                Some("rup") => Step::Button(1, false),
                Some("mdown") => Step::Button(2, true),
                Some("mup") => Step::Button(2, false),
                Some("wheel") => Step::Wheel(num(2)? as i32),
                _ => return Err(bad()),
            };
            steps.push((at, step));
        }
        steps.sort_by_key(|s| s.0);
        Ok(Self {
            steps,
            next: 0,
            state: Sample {
                x: 0.5,
                y: 0.5,
                ..Sample::default()
            },
        })
    }

    /// The mouse `ms` after the map opened.
    pub fn sample(&mut self, ms: u64) -> Sample {
        self.state.wheel = 0;
        while let Some(&(at, step)) = self.steps.get(self.next) {
            if at > ms {
                break;
            }
            self.next += 1;
            match step {
                Step::Move(x, y) => (self.state.x, self.state.y) = (x, y),
                Step::Button(0, d) => self.state.left = d,
                Step::Button(1, d) => self.state.right = d,
                Step::Button(_, d) => self.state.middle = d,
                Step::Wheel(n) => self.state.wheel += n,
            }
        }
        self.state
    }

    /// Back to the start (the map closed).
    pub fn rewind(&mut self) {
        self.next = 0;
        self.state = Sample {
            x: 0.5,
            y: 0.5,
            ..Sample::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: (f32, f32) = (0.889, 0.5);
    const DT: f32 = 1.0 / 60.0;

    fn at(x: f32, y: f32, left: bool) -> Sample {
        Sample {
            x,
            y,
            left,
            ..Sample::default()
        }
    }

    /// Runs readings until nothing more comes out; returns the stick's
    /// travel (sum of stick times dt above the dead zone, as the map sees
    /// it) and the events.
    fn settle(m: &mut MapMouse, s: Sample, outs: &mut Vec<Out>, ev: &mut Vec<Event>) {
        for _ in 0..600 {
            let o = m.step(true, s, DT, C, ev);
            outs.push(o);
        }
    }

    /// How far the map moved (content, screen directions) for these outputs.
    fn travel(outs: &[Out]) -> (f32, f32) {
        outs.iter().fold((0.0, 0.0), |(x, y), o| {
            let len = (o.lx * o.lx + o.ly * o.ly).sqrt();
            if len <= STICK_DEAD {
                return (x, y);
            }
            let f = (len - STICK_DEAD) / (1.0 - STICK_DEAD);
            let v = f * PAN_SPEED * DT / len;
            (x - o.lx * v, y + o.ly * v)
        })
    }

    #[test]
    fn a_drag_moves_the_map_as_far_as_the_mouse() {
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        let mut outs = Vec::new();
        outs.push(m.step(true, at(0.5, 0.5, false), DT, C, &mut ev));
        outs.push(m.step(true, at(0.5, 0.5, true), DT, C, &mut ev));
        for i in 1..=20 {
            let x = 0.5 + 0.01 * i as f32;
            let y = 0.5 - 0.005 * i as f32;
            outs.push(m.step(true, at(x, y, true), DT, C, &mut ev));
        }
        outs.push(m.step(true, at(0.7, 0.4, false), DT, C, &mut ev));
        settle(&mut m, at(0.7, 0.4, false), &mut outs, &mut ev);
        let (x, y) = travel(&outs);
        assert!((x - 0.2).abs() < 0.002, "{x}");
        assert!((y + 0.1).abs() < 0.002, "{y}");
        // Dragging right pushes the stick left (the view goes the other way).
        assert!(outs.iter().any(|o| o.lx < -0.5));
        assert_eq!(ev, vec![Event::DragStart, Event::DragEnd]);
        assert!(!outs.iter().any(|o| o.x), "no waypoint after a drag");
    }

    #[test]
    fn a_click_brings_the_point_to_the_reticle_then_presses_x_once() {
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        let mut outs = Vec::new();
        outs.push(m.step(true, at(1.2, 0.3, false), DT, C, &mut ev));
        outs.push(m.step(true, at(1.2, 0.3, true), DT, C, &mut ev));
        outs.push(m.step(true, at(1.2, 0.3, false), DT, C, &mut ev));
        settle(&mut m, at(1.2, 0.3, false), &mut outs, &mut ev);
        let (x, y) = travel(&outs);
        assert!((x - (C.0 - 1.2)).abs() < 0.002, "{x}");
        assert!((y - (C.1 - 0.3)).abs() < 0.002, "{y}");
        let first_x = outs.iter().position(|o| o.x).expect("X pressed");
        let last_pan = outs
            .iter()
            .rposition(|o| o.lx != 0.0 || o.ly != 0.0)
            .unwrap();
        assert!(first_x > last_pan, "X only once the map is there");
        let presses = outs.windows(2).filter(|w| w[1].x && !w[0].x).count();
        assert_eq!(presses, 1);
        assert_eq!(ev, vec![Event::Click(1.2, 0.3), Event::Waypoint]);
    }

    #[test]
    fn a_slow_drag_holds_the_stick_steadily() {
        // The mouse moves every third reading (a slow poll): the stick must
        // not drop back to the middle in between, or the map ignores it.
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        m.step(true, at(0.5, 0.5, false), DT, C, &mut ev);
        m.step(true, at(0.5, 0.5, true), DT, C, &mut ev);
        let mut x = 0.5;
        let mut sticks = Vec::new();
        for i in 0..60 {
            if i % 3 == 0 {
                x += 0.01;
            }
            sticks.push(m.step(true, at(x, 0.5, true), DT, C, &mut ev).lx);
        }
        assert!(sticks[6..].iter().all(|&s| s < -STICK_DEAD), "{sticks:?}");
    }

    #[test]
    fn right_click_also_places_and_clicks_on_the_tab_bar_do_not() {
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        let s = |right| Sample {
            x: 0.5,
            y: 0.6,
            right,
            ..Sample::default()
        };
        m.step(true, s(false), DT, C, &mut ev);
        m.step(true, s(true), DT, C, &mut ev);
        assert_eq!(ev, vec![Event::Click(0.5, 0.6)]);
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        m.step(true, at(0.8, 0.03, false), DT, C, &mut ev);
        m.step(true, at(0.8, 0.03, true), DT, C, &mut ev);
        m.step(true, at(0.8, 0.03, false), DT, C, &mut ev);
        assert!(ev.is_empty());
    }

    #[test]
    fn the_wheel_holds_a_trigger_per_notch() {
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        let mut s = at(0.5, 0.5, false);
        m.step(true, s, DT, C, &mut ev);
        s.wheel = 2;
        let o = m.step(true, s, DT, C, &mut ev);
        assert_eq!((o.rt, o.lt), (1.0, 0.0));
        s.wheel = 0;
        let mut held = DT;
        while m.step(true, s, DT, C, &mut ev).rt > 0.0 {
            held += DT;
        }
        assert!((held - 2.0 * NOTCH).abs() <= DT + 1e-4, "{held}");
        s.wheel = -1;
        let o = m.step(true, s, DT, C, &mut ev);
        assert_eq!((o.rt, o.lt), (0.0, 1.0));
    }

    #[test]
    fn closed_does_nothing_and_a_press_from_before_is_ignored() {
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        assert_eq!(
            m.step(false, at(0.1, 0.5, true), DT, C, &mut ev),
            Out::default()
        );
        // Opens with the button held (the click that opened it): moving
        // and letting go is neither a drag nor a click.
        for x in [0.1, 0.3, 0.5] {
            m.step(true, at(x, 0.5, true), DT, C, &mut ev);
        }
        let o = m.step(true, at(0.5, 0.5, false), DT, C, &mut ev);
        assert_eq!(o, Out::default());
        assert!(ev.is_empty());
    }

    #[test]
    fn middle_button_centres() {
        let mut m = MapMouse::default();
        let mut ev = Vec::new();
        let s = |middle| Sample {
            middle,
            ..Sample::default()
        };
        m.step(true, s(false), DT, C, &mut ev);
        assert!(m.step(true, s(true), DT, C, &mut ev).ls);
        assert_eq!(ev, vec![Event::Centre]);
    }

    #[test]
    fn script_plays_from_the_map_opening() {
        let mut s = Script::parse(
            "# test\n0 move 0.5 0.5\n100 ldown\n200 move 0.7 0.5\n300 lup\n400 wheel 3\n",
        )
        .unwrap();
        assert!(!s.sample(50).left);
        assert!(s.sample(150).left);
        let t = s.sample(250);
        assert_eq!((t.x, t.left), (0.7, true));
        assert!(!s.sample(350).left);
        assert_eq!(s.sample(450).wheel, 3);
        assert_eq!(s.sample(500).wheel, 0);
        s.rewind();
        assert!(s.sample(150).left, "plays again");
        assert!(Script::parse("10 fly").is_err());
        assert!(Script::parse("x move 1 1").is_err());
    }
}
