//! The debug menu: F5 in the game window opens it (Up/Down pick a row,
//! Left/Right change a value, Enter does a row's action, F5 or Backspace
//! closes). It tests what the client can do in one game: moving the
//! player, stand-in characters (other players' characters without a
//! second game) with their walk and model, and this game's time and
//! weather. The overlay page `americanm-debug/debug/index.html` draws it.
//!
//! The menu itself ([`Menu`]) is plain data, tested below; [`tick`] reads
//! the keys and carries out what was picked, on the game's main thread.

use std::sync::Mutex;

/// The overlay resource name of the menu's page.
pub const RESOURCE: &str = "americanm-debug";
pub const PAGE: &str = "debug/index.html";

/// Stand-in characters (as other players' would be shown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandIns {
    Off,
    /// Four, standing 3 m north, east, south and west of the player.
    Around,
    /// One walking a 4 m circle in front of where the player was.
    Circle,
    /// One 3 m ahead of the player, moving as it does.
    Lead,
    /// A character the game's own AI walks and runs about, sent through the
    /// sync as another player would be: its copy shows what others see.
    Npc,
}

impl StandIns {
    const ALL: [StandIns; 5] = [
        StandIns::Off,
        StandIns::Around,
        StandIns::Circle,
        StandIns::Lead,
        StandIns::Npc,
    ];

    fn label(self) -> &'static str {
        match self {
            StandIns::Off => "off",
            StandIns::Around => "four around me",
            StandIns::Circle => "one walking a circle",
            StandIns::Lead => "one leading me",
            StandIns::Npc => "an AI player and its copy",
        }
    }

    /// From AMERICANM_TEST_PED (1, walk, lead, npc), the starting choice.
    pub fn from_env(v: Option<&str>) -> StandIns {
        match v {
            Some("1") => StandIns::Around,
            Some("walk") => StandIns::Circle,
            Some("lead") => StandIns::Lead,
            Some("npc") => StandIns::Npc,
            _ => StandIns::Off,
        }
    }
}

/// The walk stand-ins play: as they move, or a fixed speed (m/s) whether
/// they move or not (to see a gait in place).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gait {
    AsTheyMove,
    Fixed(f32),
}

const GAITS: [(Gait, &str); 5] = [
    (Gait::AsTheyMove, "as they move"),
    (Gait::Fixed(0.0), "stand"),
    (Gait::Fixed(1.4), "walk (1.4 m/s)"),
    (Gait::Fixed(3.0), "jog (3 m/s)"),
    (Gait::Fixed(6.0), "run (6 m/s)"),
];

/// Weather names the game's table has (checked on build b99f876b).
pub const WEATHERS: [&str; 7] = [
    "SUNNY",
    "CLOUDS",
    "OVERCAST",
    "DRIZZLE",
    "RAIN",
    "THUNDER",
    "HURRICANE",
];

/// What the menu set; the remote module reads it every frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub stand_ins: StandIns,
    pub gait: Gait,
    /// The stand-ins' model: index into [`Settings::models`] or None for
    /// the one other players get.
    pub model: Option<usize>,
    /// Character models in memory the stand-ins can use (model indices).
    pub models: Vec<u32>,
    /// Bumped to have the stand-ins made again.
    pub remake: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            stand_ins: StandIns::Off,
            gait: Gait::AsTheyMove,
            model: None,
            models: Vec::new(),
            remake: 0,
        }
    }
}

/// Something for the game thread to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    /// Move the local player by (x, y, z) m in its own frame (x right,
    /// y ahead, z up).
    Nudge([f32; 3]),
    ToSpawn,
    SaveSpot,
    ToSavedSpot,
    /// Shift this game's clock by hours.
    Hours(i32),
    /// This game's weather, by [`WEATHERS`] index.
    Weather(usize),
    /// Look the character models in memory up again.
    FindModels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    ToSpawn,
    Ahead,
    Up,
    SaveSpot,
    ToSavedSpot,
    StandIns,
    Gait,
    Model,
    Remake,
    Time,
    Weather,
}

const ROWS: [(Row, &str); 11] = [
    (Row::ToSpawn, "Teleport to the spawn"),
    (Row::Ahead, "Teleport 10 m ahead"),
    (Row::Up, "Teleport 5 m up"),
    (Row::SaveSpot, "Save this spot"),
    (Row::ToSavedSpot, "Teleport to the saved spot"),
    (Row::StandIns, "Stand-in characters"),
    (Row::Gait, "Stand-ins' walk"),
    (Row::Model, "Stand-ins' model"),
    (Row::Remake, "Make the stand-ins again"),
    (Row::Time, "Time (this game)"),
    (Row::Weather, "Weather (this game)"),
];

/// Section headings, before the row with that index.
const SECTIONS: [(usize, &str); 3] = [(0, "Player"), (5, "Stand-ins"), (9, "World")];

/// A key the menu acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Toggle,
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
}

#[derive(Debug, Clone, Default)]
pub struct Menu {
    pub open: bool,
    selected: usize,
    pub settings: Settings,
    weather: Option<usize>,
    /// A line about the last thing done.
    pub status: String,
}

impl Menu {
    /// Acts on a key; what the game thread has to do, if anything.
    pub fn key(&mut self, k: Key) -> Option<Effect> {
        if k == Key::Toggle {
            self.open = !self.open;
            return self.open.then_some(Effect::FindModels);
        }
        if !self.open {
            return None;
        }
        let row = ROWS[self.selected].0;
        match k {
            Key::Toggle => None,
            Key::Back => {
                self.open = false;
                None
            }
            Key::Up => {
                self.selected = (self.selected + ROWS.len() - 1) % ROWS.len();
                None
            }
            Key::Down => {
                self.selected = (self.selected + 1) % ROWS.len();
                None
            }
            Key::Left | Key::Right | Key::Enter => {
                let step: i32 = if k == Key::Left { -1 } else { 1 };
                self.act(row, step)
            }
        }
    }

    fn act(&mut self, row: Row, step: i32) -> Option<Effect> {
        let s = &mut self.settings;
        let effect = match row {
            Row::ToSpawn => Some(Effect::ToSpawn),
            Row::Ahead => Some(Effect::Nudge([0.0, 10.0, 0.0])),
            Row::Up => Some(Effect::Nudge([0.0, 0.0, 5.0])),
            Row::SaveSpot => Some(Effect::SaveSpot),
            Row::ToSavedSpot => Some(Effect::ToSavedSpot),
            Row::StandIns => {
                let i = StandIns::ALL
                    .iter()
                    .position(|m| *m == s.stand_ins)
                    .unwrap_or(0);
                s.stand_ins = StandIns::ALL[cycle(i, step, StandIns::ALL.len())];
                None
            }
            Row::Gait => {
                let i = GAITS.iter().position(|(g, _)| *g == s.gait).unwrap_or(0);
                s.gait = GAITS[cycle(i, step, GAITS.len())].0;
                None
            }
            Row::Model => {
                // None, then each model in memory.
                let n = s.models.len() + 1;
                let i = s.model.map_or(0, |m| m + 1).min(n - 1);
                let j = cycle(i, step, n);
                s.model = j.checked_sub(1);
                s.remake += 1;
                None
            }
            Row::Remake => {
                s.remake += 1;
                None
            }
            Row::Time => Some(Effect::Hours(step)),
            Row::Weather => {
                let i = self
                    .weather
                    .unwrap_or(if step > 0 { WEATHERS.len() - 1 } else { 1 });
                let w = cycle(i, step, WEATHERS.len());
                self.weather = Some(w);
                Some(Effect::Weather(w))
            }
        };
        self.status = match row {
            Row::ToSpawn | Row::Ahead | Row::Up | Row::ToSavedSpot => "teleported".into(),
            Row::SaveSpot => "spot saved".into(),
            Row::Remake | Row::Model => "making the stand-ins again".into(),
            _ => String::new(),
        };
        effect
    }

    fn value(&self, row: Row, hour: Option<(u32, u32)>) -> String {
        let s = &self.settings;
        match row {
            Row::StandIns => s.stand_ins.label().into(),
            Row::Gait => GAITS
                .iter()
                .find(|(g, _)| *g == s.gait)
                .map_or("?", |(_, l)| l)
                .into(),
            Row::Model => match s.model.and_then(|m| s.models.get(m)) {
                None => "other players' model".into(),
                Some(i) => format!(
                    "model {i:#x} ({} of {})",
                    s.model.unwrap_or(0) + 1,
                    s.models.len()
                ),
            },
            Row::Time => hour.map_or("?".into(), |(h, m)| format!("{h:02}:{m:02}")),
            Row::Weather => self
                .weather
                .map_or("as the server says".into(), |w| WEATHERS[w].into()),
            _ => String::new(),
        }
    }

    /// A log line for a key just handled: where the menu is now.
    pub fn describe(&self, key: Key, hour: Option<(u32, u32)>) -> String {
        if !self.open {
            return format!("{key:?}: closed");
        }
        let (row, label) = ROWS[self.selected];
        let value = self.value(row, hour);
        let mut line = format!("{key:?}: {label}");
        if !value.is_empty() {
            line += &format!(" = {value}");
        }
        if !self.status.is_empty() {
            line += &format!(" ({})", self.status);
        }
        line
    }

    /// The page's message: rows, sections, the selected row and a status
    /// line with what the game thread knows (`info`).
    pub fn message(&self, hour: Option<(u32, u32)>, info: &str) -> String {
        use crate::loading::json_str;
        let rows: Vec<String> = ROWS
            .iter()
            .enumerate()
            .map(|(i, (row, label))| {
                let section = SECTIONS
                    .iter()
                    .find(|(at, _)| *at == i)
                    .map_or("null".into(), |(_, s)| json_str(s));
                let choice = matches!(
                    row,
                    Row::StandIns | Row::Gait | Row::Model | Row::Time | Row::Weather
                );
                format!(
                    "{{\"label\":{},\"value\":{},\"choice\":{choice},\"section\":{section}}}",
                    json_str(label),
                    json_str(&self.value(*row, hour))
                )
            })
            .collect();
        format!(
            "{{\"type\":\"americanm:debug\",\"open\":{},\"selected\":{},\"rows\":[{}],\"info\":{},\"status\":{}}}",
            self.open,
            self.selected,
            rows.join(","),
            json_str(info),
            json_str(&self.status)
        )
    }
}

/// A menu key script: one `<seconds> <key>` a line (seconds since the
/// world settled; keys: f5 (or f9), up, down, left, right, enter, back), `#`
/// starts a comment. Bad lines are skipped. In time order.
pub fn parse_script(text: &str) -> Vec<(f32, Key)> {
    let mut steps: Vec<(f32, Key)> = text
        .lines()
        .filter_map(|l| {
            let l = l.split('#').next()?.trim();
            let (t, k) = l.split_once(char::is_whitespace)?;
            let t: f32 = t.trim_end_matches('s').parse().ok()?;
            let k = match k.trim().to_ascii_lowercase().as_str() {
                "f5" | "f9" => Key::Toggle,
                "up" => Key::Up,
                "down" => Key::Down,
                "left" => Key::Left,
                "right" => Key::Right,
                "enter" => Key::Enter,
                "back" => Key::Back,
                _ => return None,
            };
            t.is_finite().then_some((t, k))
        })
        .collect();
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    steps
}

fn cycle(i: usize, step: i32, n: usize) -> usize {
    (i as i64 + i64::from(step)).rem_euclid(n as i64) as usize
}

static MENU: Mutex<Option<Menu>> = Mutex::new(None);
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the menu did since the last call, for the log.
pub fn take_notes() -> Vec<String> {
    NOTES
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

fn note(text: String) {
    if let Ok(mut n) = NOTES.lock() {
        n.push(text);
    }
}

fn with<R>(f: impl FnOnce(&mut Menu) -> R) -> R {
    let mut g = MENU.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(|| {
        let mut m = Menu::default();
        m.settings.stand_ins =
            StandIns::from_env(std::env::var("AMERICANM_TEST_PED").ok().as_deref());
        m
    });
    f(m)
}

/// What the menu set, for the remote module.
pub fn settings() -> Settings {
    with(|m| m.settings.clone())
}

#[cfg(windows)]
pub use game::tick;

#[cfg(windows)]
mod game {
    use super::*;
    use std::time::Instant;

    const VK_BACK: u16 = 0x08;
    const VK_RETURN: u16 = 0x0d;
    const VK_LEFT: u16 = 0x25;
    const VK_UP: u16 = 0x26;
    const VK_RIGHT: u16 = 0x27;
    const VK_DOWN: u16 = 0x28;
    const VK_F5: u16 = 0x74;
    const KEYS: [(u16, Key); 7] = [
        (VK_F5, Key::Toggle),
        (VK_UP, Key::Up),
        (VK_DOWN, Key::Down),
        (VK_LEFT, Key::Left),
        (VK_RIGHT, Key::Right),
        (VK_RETURN, Key::Enter),
        (VK_BACK, Key::Back),
    ];

    struct Run {
        held: [bool; 7],
        shown: bool,
        last_send: Option<Instant>,
        saved: Option<[f32; 3]>,
        /// AMERICANM_DEBUG_SCRIPT's steps not done yet, and when the menu
        /// first ran.
        script: Option<(Vec<(f32, Key)>, Instant)>,
    }

    static RUN: Mutex<Run> = Mutex::new(Run {
        held: [false; 7],
        shown: false,
        last_send: None,
        saved: None,
        script: None,
    });

    /// The scripted keys due now (AMERICANM_DEBUG_SCRIPT, for runs nobody
    /// plays: the keyboard can't be scripted the way larp scripts a pad).
    fn scripted(run: &mut Run) -> Vec<Key> {
        let (steps, t0) = run.script.get_or_insert_with(|| {
            let text = std::env::var_os("AMERICANM_DEBUG_SCRIPT")
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            let mut steps = parse_script(&text);
            steps.reverse();
            (steps, Instant::now())
        });
        let t = t0.elapsed().as_secs_f32();
        let mut due = Vec::new();
        while steps.last().is_some_and(|(at, _)| *at <= t) {
            if let Some((_, k)) = steps.pop() {
                due.push(k);
            }
        }
        due
    }

    fn in_front() -> bool {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        // SAFETY: queries only.
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
            pid == GetCurrentProcessId()
        }
    }

    fn down(vk: u16) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        // SAFETY: reads key state only.
        unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
    }

    /// Every frame on the game's main thread once the world runs: reads
    /// the menu's keys, carries out what was picked and keeps the page up
    /// to date. `teleport` moves the local player to a world position.
    pub fn tick(image: usize, spawn: [f32; 3], teleport: impl Fn([f32; 3])) {
        let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
        let front = in_front();
        let mut pressed = Vec::new();
        for (i, (vk, key)) in KEYS.iter().enumerate() {
            let now = front && down(*vk);
            if now && !run.held[i] {
                pressed.push(*key);
            }
            run.held[i] = now;
        }
        pressed.extend(scripted(&mut run));
        let me = crate::player::read(&am_memscan::SelfProcess, image, &crate::player::B99F876B);
        let mut changed = !pressed.is_empty();
        for key in pressed {
            // SAFETY: this build, on the main thread.
            let logged = || {
                note(with(|m| {
                    m.describe(key, unsafe { crate::world::local_hour(image) })
                }))
            };
            let Some(effect) = with(|m| m.key(key)) else {
                logged();
                continue;
            };
            match effect {
                Effect::ToSpawn => teleport(spawn),
                Effect::Nudge([x, y, z]) => {
                    if let Some(r) = &me {
                        // Right = (cos h, sin h), ahead = (-sin h, cos h).
                        let (sh, ch) = r.heading.sin_cos();
                        teleport([
                            r.pos[0] + x * ch - y * sh,
                            r.pos[1] + x * sh + y * ch,
                            r.pos[2] + z,
                        ]);
                    }
                }
                Effect::SaveSpot => run.saved = me.as_ref().map(|r| r.pos),
                Effect::ToSavedSpot => match run.saved {
                    Some(p) => teleport(p),
                    None => with(|m| m.status = "no spot saved yet".into()),
                },
                // SAFETY: this build, on the main thread.
                Effect::Hours(h) => unsafe {
                    crate::world::shift_local(image, i64::from(h) * 3600)
                },
                // SAFETY: as above.
                Effect::Weather(w) => unsafe { crate::world::weather_local(image, WEATHERS[w]) },
                Effect::FindModels => {
                    let models = crate::remote::character_models();
                    with(|m| m.settings.models = models);
                }
            }
            logged();
        }
        let open = with(|m| m.open);
        if open != run.shown {
            run.shown = open;
            changed = true;
            if open {
                crate::ui::send(am_nui::Command::Open {
                    resource: RESOURCE.into(),
                    path: PAGE.into(),
                });
            }
        }
        if !open {
            if changed {
                crate::ui::send(am_nui::Command::Close {
                    resource: RESOURCE.into(),
                });
            }
            return;
        }
        // The position line changes as the player moves: 4 times a second.
        if changed || run.last_send.is_none_or(|t| t.elapsed().as_millis() >= 250) {
            run.last_send = Some(Instant::now());
            let info = match &me {
                Some(r) => format!(
                    "x {:.1}  y {:.1}  z {:.1}  heading {:.0}°  ·  {}  ·  {}",
                    r.pos[0],
                    r.pos[1],
                    r.pos[2],
                    r.heading.to_degrees(),
                    crate::remote::summary(),
                    crate::vehicles::summary()
                ),
                None => "the player isn't readable yet".into(),
            };
            // SAFETY: as above.
            let hour = unsafe { crate::world::local_hour(image) };
            let msg = with(|m| m.message(hour, &info));
            crate::ui::send(am_nui::Command::Message {
                resource: RESOURCE.into(),
                json: msg,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        Menu {
            open: true,
            ..Menu::default()
        }
    }

    #[test]
    fn toggle_opens_and_asks_for_models() {
        let mut m = Menu::default();
        assert_eq!(m.key(Key::Toggle), Some(Effect::FindModels));
        assert!(m.open);
        assert_eq!(m.key(Key::Toggle), None);
        assert!(!m.open);
        // Closed, other keys do nothing.
        assert_eq!(m.key(Key::Enter), None);
    }

    #[test]
    fn selection_wraps_both_ways() {
        let mut m = menu();
        m.key(Key::Up);
        assert_eq!(m.selected, ROWS.len() - 1);
        m.key(Key::Down);
        assert_eq!(m.selected, 0);
    }

    #[test]
    fn teleport_rows_give_effects() {
        let mut m = menu();
        assert_eq!(m.key(Key::Enter), Some(Effect::ToSpawn));
        m.key(Key::Down);
        assert_eq!(m.key(Key::Enter), Some(Effect::Nudge([0.0, 10.0, 0.0])));
    }

    #[test]
    fn choices_cycle_with_left_and_right() {
        let mut m = menu();
        m.selected = ROWS.iter().position(|(r, _)| *r == Row::StandIns).unwrap();
        m.key(Key::Right);
        assert_eq!(m.settings.stand_ins, StandIns::Around);
        m.key(Key::Left);
        m.key(Key::Left);
        assert_eq!(m.settings.stand_ins, StandIns::Npc);
        m.selected = ROWS.iter().position(|(r, _)| *r == Row::Gait).unwrap();
        m.key(Key::Right);
        assert_eq!(m.settings.gait, Gait::Fixed(0.0));
    }

    #[test]
    fn model_choice_runs_over_the_models_and_remakes() {
        let mut m = menu();
        m.settings.models = vec![0x10, 0x20];
        m.selected = ROWS.iter().position(|(r, _)| *r == Row::Model).unwrap();
        m.key(Key::Right);
        assert_eq!(m.settings.model, Some(0));
        m.key(Key::Right);
        m.key(Key::Right);
        assert_eq!(m.settings.model, None);
        assert_eq!(m.settings.remake, 3);
        m.key(Key::Left);
        assert_eq!(m.settings.model, Some(1));
    }

    #[test]
    fn weather_starts_from_either_end() {
        let mut m = menu();
        m.selected = ROWS.iter().position(|(r, _)| *r == Row::Weather).unwrap();
        assert_eq!(m.key(Key::Right), Some(Effect::Weather(0)));
        let mut m = menu();
        m.selected = ROWS.iter().position(|(r, _)| *r == Row::Weather).unwrap();
        assert_eq!(m.key(Key::Left), Some(Effect::Weather(0)));
        assert_eq!(m.key(Key::Left), Some(Effect::Weather(WEATHERS.len() - 1)));
    }

    #[test]
    fn scripts_parse_in_time_order() {
        let s = parse_script("# test\n5 down\n2s F9\nnonsense\n7 jump\n6 enter # go\n");
        assert_eq!(
            s,
            vec![(2.0, Key::Toggle), (5.0, Key::Down), (6.0, Key::Enter)]
        );
    }

    #[test]
    fn env_picks_the_starting_stand_ins() {
        assert_eq!(StandIns::from_env(Some("lead")), StandIns::Lead);
        assert_eq!(StandIns::from_env(Some("1")), StandIns::Around);
        assert_eq!(StandIns::from_env(None), StandIns::Off);
    }

    #[test]
    fn message_lists_every_row() {
        let m = menu();
        let j = m.message(Some((13, 5)), "x \"1\"");
        assert!(j.starts_with("{\"type\":\"americanm:debug\",\"open\":true"));
        assert_eq!(j.matches("\"label\"").count(), ROWS.len());
        assert!(j.contains("\"13:05\""));
        assert!(j.contains("x \\\"1\\\""));
    }
}
