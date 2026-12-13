//! AmericanM's key binds: a Controls tab of the game's settings, a section per
//! kind of action, a row per action naming its keys ("Sprint: Shift").
//! Enter (or A) on a row, then a key, binds that key (Delete: no key, Esc:
//! keep the keys); the binds are saved to `keybinds.txt`.

use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};
use crate::frontend::KeyMapRow;
use crate::input::{self, Captured};

pub const PAGE: &str = "binds";

/// The actions in their sections (every action once).
const GROUPS: [&[&str]; 7] = [
    &[
        "move_forward",
        "move_back",
        "move_left",
        "move_right",
        "sprint",
        "jump",
        "reload",
        "cover",
        "crouch",
        "interact",
        "look_behind",
    ],
    &[
        "enter_vehicle",
        "accelerate",
        "brake",
        "steer_left",
        "steer_right",
        "handbrake",
        "horn",
        "lean_forward",
        "lean_back",
        "vehicle_aim",
    ],
    &[
        "throttle_up",
        "throttle_down",
        "yaw_left",
        "yaw_right",
        "pitch_down",
        "pitch_up",
        "roll_left",
        "roll_right",
    ],
    &[
        "weapon_wheel",
        "dpad_down",
        "dpad_left",
        "dpad_right",
        "pause",
        "map",
    ],
    &["phone", "phone_select", "phone_back"],
    &["push_to_talk", "voice_range"],
    &[
        "menu_accept",
        "menu_back",
        "menu_up",
        "menu_down",
        "menu_left",
        "menu_right",
        "menu_tab_left",
        "menu_tab_right",
        "menu_option",
    ],
];

/// The sections' keys in the language files (`binds.section.<key>`), in
/// the order of [`GROUPS`].
const SECTIONS: [&str; 7] = [
    "on_foot",
    "vehicles",
    "flying",
    "anywhere",
    "phone",
    "voice_chat",
    "menus",
];

/// An action's name in `w` (`binds.action.<name>`).
fn action(w: &Words, name: &str) -> String {
    let key = format!("binds.action.{name}");
    match w.get(&key) {
        t if t == key => name.replace('_', " "),
        t => t.to_owned(),
    }
}

/// An action's keys as the row shows them ("Shift", "Up, Z", "-").
pub fn keys_text(keys: &[u8]) -> String {
    if keys.is_empty() {
        "-".into()
    } else {
        keys.iter()
            .map(|&k| input::key_name(k))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The row of a server's command (`RegisterKeyMapping`).
const SERVER_ROW: &str = "km:";

/// The binds page: the actions' sections, then the keys servers ask for
/// (`server`, a section only when there are any).
pub fn page(keys_of: &dyn Fn(&str) -> Vec<u8>, server: &[KeyMapRow], w: &Words) -> Page {
    let mut sections: Vec<Section> = GROUPS
        .iter()
        .zip(SECTIONS)
        .map(|(names, key)| Section {
            title: w.get(&format!("binds.section.{key}")).into(),
            rows: names
                .iter()
                .map(|&name| Row {
                    id: name.into(),
                    label: action(w, name),
                    description: w.get("binds.about").into(),
                    kind: Kind::Text(keys_text(&keys_of(name))),
                    value: 0,
                })
                .collect(),
        })
        .collect();
    if !server.is_empty() {
        sections.push(Section {
            title: w.get("binds.server").into(),
            rows: server
                .iter()
                .map(|m| Row {
                    id: format!("{SERVER_ROW}{}", m.command),
                    label: if m.description.trim().is_empty() {
                        m.command.clone()
                    } else {
                        m.description.clone()
                    },
                    description: w.get("binds.server_about").replace("{command}", &m.command),
                    kind: Kind::Text(keys_text(&m.vk.into_iter().collect::<Vec<_>>())),
                    value: 0,
                })
                .collect(),
        });
    }
    Page {
        id: PAGE.into(),
        label: w.get("binds.tab").into(),
        on: None,
        sections,
    }
}

/// The text on the right of each row of `p`.
fn texts(p: &Page) -> Vec<(String, String)> {
    p.sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter_map(|r| match &r.kind {
            Kind::Text(t) => Some((r.id.clone(), t.clone())),
            _ => None,
        })
        .collect()
}

/// The page's rows and words without the keys: when these change, the
/// page is built again; keys alone change in place.
fn shape(p: &Page) -> Vec<String> {
    let mut v = vec![p.label.clone()];
    for s in &p.sections {
        v.push(s.title.clone());
        for r in &s.rows {
            v.extend([r.id.clone(), r.label.clone(), r.description.clone()]);
        }
    }
    v
}

fn server_rows() -> Vec<KeyMapRow> {
    crate::frontend::KEY_MAPS
        .lock()
        .map(|k| k.rows())
        .unwrap_or_default()
}

/// The player's keys for servers' commands.
const OWN_KEYS: &str = "keymaps.txt";

/// Keeps the binds rows, for ever: shows the keys, and binds a key when
/// the player picks a row and presses one.
pub fn run(mut log: impl FnMut(String)) -> ! {
    let home = std::env::var_os("AMERICANM_HOME").map(std::path::PathBuf::from);
    if let Some(text) = home
        .as_ref()
        .and_then(|h| std::fs::read_to_string(h.join(OWN_KEYS)).ok())
        && let Ok(mut k) = crate::frontend::KEY_MAPS.lock()
    {
        k.load_own(&text);
    }
    let mut waiting: Option<String> = None;
    let mut built: Option<Vec<String>> = None;
    let mut shown: Vec<(String, String)> = Vec::new();
    let mut accepts = input::accepts();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let now = input::accepts();
        let picked = now != accepts;
        accepts = now;
        let on = super::focused().filter(|(p, _)| p == PAGE).map(|(_, r)| r);
        match &waiting {
            None => {
                if picked && let Some(a) = on {
                    input::capture_start();
                    waiting = Some(a);
                }
            }
            Some(a) => {
                if let Some(got) = input::capture_take() {
                    let key = match got {
                        Captured::Key(k) => Some(Some(k)),
                        Captured::Clear => Some(None),
                        Captured::Cancel => None,
                    };
                    if let Some(key) = key {
                        bind(home.as_deref(), a, key, &mut log);
                    }
                    waiting = None;
                } else if on.as_deref() != Some(a.as_str()) {
                    // Left the row or the screen: nothing bound.
                    input::capture_stop();
                    waiting = None;
                }
            }
        }
        let w = words::for_language(super::language());
        let p = page(&input::keys_of, &server_rows(), &w);
        let mut want = texts(&p);
        if let Some(a) = &waiting {
            for (id, t) in &mut want {
                if id == a {
                    *t = w.get("binds.press").into();
                }
            }
        }
        let s = shape(&p);
        if built.as_ref() != Some(&s) {
            super::retext(&p);
            pages::set_page(p);
            if built.is_some() {
                // New rows or words on a page that may be up.
                super::refresh(PAGE);
            }
            built = Some(s);
            shown.clone_from(&want);
        }
        for (id, t) in &want {
            if !shown.iter().any(|(i, s)| i == id && s == t) {
                super::show_text(PAGE, id, t);
            }
        }
        shown = want;
    }
}

/// Binds `key` (`None`: no key) to the row `row`'s action or server
/// command, and saves it.
fn bind(home: Option<&std::path::Path>, row: &str, key: Option<u8>, log: &mut impl FnMut(String)) {
    let keys: Vec<u8> = key.into_iter().collect();
    if let Some(command) = row.strip_prefix(SERVER_ROW) {
        let text = crate::frontend::KEY_MAPS.lock().map(|mut k| {
            k.set_own(command, key);
            k.own_text()
        });
        if let (Ok(text), Some(home)) = (text, home) {
            match std::fs::write(home.join(OWN_KEYS), text) {
                Ok(()) => log(format!("binds: {command} = {}", keys_text(&keys))),
                Err(e) => log(format!("binds: {OWN_KEYS} not saved: {e}")),
            }
        }
    } else if let Some(home) = home {
        match input::set_binding(home, row, &keys) {
            Ok(()) => log(format!("binds: {row} = {}", keys_text(&keys))),
            Err(e) => log(format!("binds: keybinds.txt not saved: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_one_row_and_words() {
        let mut listed: Vec<&str> = GROUPS.iter().flat_map(|g| g.iter().copied()).collect();
        let mut all: Vec<&str> = input::ACTIONS.iter().map(|a| a.name).collect();
        listed.sort_unstable();
        all.sort_unstable();
        assert_eq!(listed, all);
        for code in ["en", "pl"] {
            let w = words::for_language(am_protocol::joaat(code));
            for a in &all {
                let key = format!("binds.action.{a}");
                assert_ne!(w.get(&key), key, "{code}: {a}");
            }
            for s in SECTIONS {
                let key = format!("binds.section.{s}");
                assert_ne!(w.get(&key), key, "{code}: {s}");
            }
        }
    }

    #[test]
    fn a_row_shows_its_keys_on_the_right() {
        let keys = |a: &str| match a {
            "sprint" => vec![0x10],
            "dpad_down" => vec![0x28, b'Z'],
            _ => Vec::new(),
        };
        let p = page(&keys, &[], &words::for_language(0));
        let rows: Vec<&Row> = p.sections.iter().flat_map(|s| &s.rows).collect();
        let row = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(row("sprint").label, "Sprint");
        assert_eq!(row("sprint").kind, Kind::Text("Shift".into()));
        assert_eq!(row("dpad_down").kind, Kind::Text("Down, Z".into()));
        assert_eq!(row("horn").kind, Kind::Text("-".into()));
        assert_eq!(
            (p.label.as_str(), p.on, p.sections.len()),
            ("Controls", None, 7)
        );
    }

    #[test]
    fn servers_keys_come_last() {
        let server = [
            KeyMapRow {
                command: "wave".into(),
                description: "Wave Gesture".into(),
                vk: Some(0x74),
            },
            KeyMapRow {
                command: "+radio".into(),
                description: " ".into(),
                vk: None,
            },
        ];
        let p = page(&|_| Vec::new(), &server, &words::for_language(0));
        let last = p.sections.last().unwrap();
        assert_eq!(last.title, "Server");
        assert_eq!(last.rows[0].id, "km:wave");
        assert_eq!(last.rows[0].label, "Wave Gesture");
        assert_eq!(last.rows[0].kind, Kind::Text("F5".into()));
        assert!(last.rows[0].description.contains("wave"));
        assert_eq!(last.rows[1].label, "+radio");
        assert_eq!(last.rows[1].kind, Kind::Text("-".into()));
        // Only keys changed: the page is not built again.
        let mut moved = server.clone();
        moved[0].vk = Some(b'G');
        let q = page(&|_| Vec::new(), &moved, &words::for_language(0));
        assert_eq!(shape(&p), shape(&q));
        assert_ne!(texts(&p), texts(&q));
    }

    #[test]
    fn polish_has_its_words() {
        let w = words::for_language(am_protocol::joaat("pl"));
        let p = page(&|_| vec![b'W'], &[], &w);
        assert_eq!(p.sections[0].title, "Pieszo");
        assert_eq!(p.sections[0].rows[0].label, "Idź do przodu");
        assert_eq!(w.get("binds.press"), "Naciśnij dowolny klawisz");
    }
}
