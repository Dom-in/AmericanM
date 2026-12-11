//! The Voice tab: voice chat's settings on the game's settings screen.
//!
//! How the player talks (push-to-talk, open mic, or voice off), how loud
//! open mic must hear them, the two volumes, the microphone and the
//! speakers (headphones) by name, and a meter of what the microphone hears
//! now. A change is used at once and saved to `voice.txt`.

use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};
use crate::voice;

pub const PAGE: &str = "voice";
/// A list names at most this many options (the screen's own limit).
const MAX_OPTIONS: usize = 16;

/// Open mic's level: steps of this much RMS.
const LEVEL_STEP: f32 = 0.005;
/// The volumes: steps of 0.1 (voices, 0-2) and 0.2 (microphone, 0-4).
const VOLUME_STEP: f32 = 0.1;
const MIC_STEP: f32 = 0.2;
/// The meter's top.
const METER_MAX: u32 = 20;

fn mode_of(s: &voice::Settings) -> u32 {
    match (s.enabled, s.open_mic) {
        (false, _) => 2,
        (true, true) => 1,
        (true, false) => 0,
    }
}

fn steps(x: f32, step: f32) -> u32 {
    (x / step).round() as u32
}

/// The most a device's name shows (more wraps the row).
const NAME_MAX: usize = 20;

/// Without the number Windows gives a second device of a kind ("2 —
/// Arctis", "3 - 27G4").
fn unnumbered(s: &str) -> &str {
    let s = s.trim();
    let digits = s.trim_start_matches(|c: char| c.is_ascii_digit());
    match digits
        .trim_start()
        .strip_prefix(['-', '\u{2013}', '\u{2014}'])
    {
        Some(rest) if digits.len() < s.len() && !rest.trim().is_empty() => rest.trim(),
        _ => s,
    }
}

/// A device's name in its two parts: Windows calls a device "Microphone
/// (HyperX QuadCast S)" (in its own language): what is in the brackets
/// names the device, what is before them its kind or place ("27G4" for a
/// screen's speakers).
fn parts(name: &str) -> (&str, &str) {
    match (name.find('('), name.rfind(')')) {
        (Some(a), Some(b)) if b > a + 1 => (unnumbered(&name[a + 1..b]), unnumbered(&name[..a])),
        _ => (unnumbered(name), ""),
    }
}

/// `s` by its start, cut to fit.
fn cut_end(s: &str) -> String {
    if s.chars().count() <= NAME_MAX {
        s.to_string()
    } else {
        let cut: String = s.chars().take(NAME_MAX - 1).collect();
        format!("{}\u{2026}", cut.trim_end())
    }
}

/// `s` by its end, cut to fit ("…Pro Wireless Chat").
fn cut_start(s: &str) -> String {
    let n = s.chars().count();
    if n <= NAME_MAX {
        return s.to_string();
    }
    let cut: String = s.chars().skip(n - (NAME_MAX - 1)).collect();
    // From a word's start when the cut is inside one.
    let cut = match cut.split_once(' ') {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => cut.as_str(),
    };
    format!("\u{2026}{cut}")
}

/// A device's name as the list shows it: the device, cut to fit.
#[cfg(test)]
fn short_name(name: &str) -> String {
    cut_end(parts(name).0)
}

/// The devices' options: "Default" then the names (as many as fit), each
/// short. Two devices named alike show their kinds ("27G4", "27G4HRE"),
/// names that start alike show their ends, and the same name twice gets a
/// number.
fn options(names: &[String], default: &str) -> Vec<String> {
    let names: Vec<&String> = names.iter().take(MAX_OPTIONS - 1).collect();
    let mut out = vec![default.to_string()];
    for (i, n) in names.iter().enumerate() {
        let (device, kind) = parts(n);
        let others = || {
            names
                .iter()
                .enumerate()
                .filter(move |(j, _)| *j != i)
                .map(|(_, o)| parts(o))
        };
        let base = if !kind.is_empty() && others().any(|(d, k)| d == device && k != kind) {
            cut_end(kind)
        } else if others().any(|(d, _)| d != device && cut_end(d) == cut_end(device)) {
            cut_start(device)
        } else {
            cut_end(device)
        };
        let mut s = base.clone();
        let mut k = 2;
        while out.contains(&s) {
            s = format!("{base} {k}");
            k += 1;
        }
        out.push(s);
    }
    out
}

fn index_of(names: &[String], name: &str) -> u32 {
    names
        .iter()
        .take(MAX_OPTIONS - 1)
        .position(|n| n == name)
        .map_or(0, |i| i as u32 + 1)
}

/// The page for these settings and devices.
pub fn page(s: &voice::Settings, inputs: &[String], outputs: &[String], t: &Words) -> Page {
    let row = |id: &str, label: &str, description: &str, kind: Kind, value: u32| Row {
        id: id.into(),
        label: label.into(),
        description: description.into(),
        kind,
        value,
    };
    Page {
        id: PAGE.into(),
        label: t.get("voice.tab").into(),
        on: None,
        sections: vec![
            Section {
                title: t.get("voice.chat").into(),
                rows: vec![
                    row(
                        "mode",
                        t.get("voice.mode"),
                        t.get("voice.mode_about"),
                        Kind::List(
                            ["push_to_talk", "open_mic", "off"]
                                .iter()
                                .map(|m| t.get(&format!("voice.mode.{m}")).to_owned())
                                .collect(),
                        ),
                        mode_of(s),
                    ),
                    row(
                        "level",
                        t.get("voice.level"),
                        t.get("voice.level_about"),
                        Kind::Slider { min: 1, max: 20 },
                        steps(s.open_mic_level, LEVEL_STEP).clamp(1, 20),
                    ),
                    row(
                        "volume",
                        t.get("voice.volume"),
                        t.get("voice.volume_about"),
                        Kind::Slider { min: 0, max: 20 },
                        steps(s.volume, VOLUME_STEP).min(20),
                    ),
                    row(
                        "mic_volume",
                        t.get("voice.mic_volume"),
                        t.get("voice.mic_volume_about"),
                        Kind::Slider { min: 0, max: 20 },
                        steps(s.mic_volume, MIC_STEP).min(20),
                    ),
                ],
            },
            Section {
                title: t.get("voice.devices").into(),
                rows: vec![
                    row(
                        "input",
                        t.get("voice.input"),
                        t.get("voice.input_about"),
                        Kind::List(options(inputs, t.get("voice.default"))),
                        index_of(inputs, &s.input_device),
                    ),
                    row(
                        "output",
                        t.get("voice.output"),
                        t.get("voice.output_about"),
                        Kind::List(options(outputs, t.get("voice.default"))),
                        index_of(outputs, &s.output_device),
                    ),
                    row(
                        "meter",
                        t.get("voice.meter"),
                        t.get("voice.meter_about"),
                        Kind::Slider {
                            min: 0,
                            max: METER_MAX,
                        },
                        0,
                    ),
                ],
            },
        ],
    }
}

/// Applies the player's change of `row` to `value`.
fn apply(
    row: &str,
    value: u32,
    inputs: &[String],
    outputs: &[String],
) -> Option<std::io::Result<()>> {
    let device = |names: &[String]| {
        value
            .checked_sub(1)
            .and_then(|i| names.get(i as usize))
            .cloned()
            .unwrap_or_default()
    };
    Some(match row {
        "mode" => voice::change(|s| {
            s.enabled = value != 2;
            s.open_mic = value == 1;
        }),
        "level" => voice::change(|s| s.open_mic_level = value.max(1) as f32 * LEVEL_STEP),
        "volume" => voice::change(|s| s.volume = value as f32 * VOLUME_STEP),
        "mic_volume" => voice::change(|s| s.mic_volume = value as f32 * MIC_STEP),
        "input" => {
            let d = device(inputs);
            voice::change(|s| s.input_device = d)
        }
        "output" => {
            let d = device(outputs);
            voice::change(|s| s.output_device = d)
        }
        _ => return None,
    })
}

/// Shows these settings and devices: the page (its lists may have changed)
/// and every value, the screen open or not.
fn publish(s: &voice::Settings, inputs: &[String], outputs: &[String], language: u32) {
    let p = page(s, inputs, outputs, &words::for_language(language));
    let values: Vec<(String, u32)> = p
        .sections
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .filter(|r| r.id != "meter")
        .map(|r| (r.id.clone(), r.value))
        .collect();
    pages::set_page(p);
    for (row, value) in values {
        super::update(PAGE, &row, value);
    }
}

/// Keeps the page and voice chat in step, for ever: the player's changes
/// are saved, the meter follows the microphone, and changes from elsewhere
/// (voice.txt read, devices plugged in, the game's language) are shown.
pub fn run(mut log: impl FnMut(String)) -> ! {
    let (mut inputs, mut outputs) = voice::device_names();
    log(format!("settings: microphones: {}", inputs.join(" | ")));
    log(format!("settings: speakers: {}", outputs.join(" | ")));
    let mut shown = voice::settings();
    let mut language = super::language();
    publish(&shown, &inputs, &outputs, language);
    let mut listed = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        for (p, row, value) in pages::changes() {
            if p != PAGE {
                continue;
            }
            if let Some(Err(e)) = apply(&row, value, &inputs, &outputs) {
                log(format!("settings: voice.txt not saved: {e}"));
            }
        }
        let meter = (voice::mic_level() * METER_MAX as f32 * 4.0).round() as u32;
        super::update(PAGE, "meter", meter.min(METER_MAX));
        // Devices come and go: listed again now and then.
        let mut changed = false;
        if listed.elapsed() > std::time::Duration::from_secs(5) {
            listed = std::time::Instant::now();
            let now = voice::device_names();
            if now != (inputs.clone(), outputs.clone()) {
                (inputs, outputs) = now;
                changed = true;
            }
        }
        let s = voice::settings();
        let l = super::language();
        if changed || s != shown || l != language {
            (shown, language) = (s, l);
            publish(&shown, &inputs, &outputs, language);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_shows_the_settings() {
        let s = voice::Settings {
            open_mic: true,
            input_device: "Mic B".into(),
            ..Default::default()
        };
        let names = vec!["Mic A".to_string(), "Mic B".to_string()];
        let p = page(&s, &names, &[], &words::for_language(0));
        let rows: Vec<&Row> = p.sections.iter().flat_map(|s| &s.rows).collect();
        let v = |id: &str| rows.iter().find(|r| r.id == id).unwrap().value;
        assert_eq!(v("mode"), 1);
        assert_eq!(v("level"), 2);
        assert_eq!(v("volume"), 10);
        assert_eq!(v("mic_volume"), 5);
        assert_eq!(v("input"), 2);
        assert_eq!(v("output"), 0);
        let input = rows.iter().find(|r| r.id == "input").unwrap();
        assert_eq!(
            input.kind,
            Kind::List(vec!["Default".into(), "Mic A".into(), "Mic B".into()])
        );
    }

    #[test]
    fn device_names_are_short() {
        assert_eq!(
            short_name("Mikrofon (HyperX QuadCast S)"),
            "HyperX QuadCast S"
        );
        assert_eq!(
            short_name("Głośniki (Realtek(R) Audio)"),
            "Realtek(R) Audio"
        );
        assert_eq!(short_name("USB Audio"), "USB Audio");
        assert_eq!(
            short_name("Speakers (Very Long Device Name Of Some Kind)"),
            "Very Long Device Na\u{2026}"
        );
        assert_eq!(
            short_name("3 - 27G4 (AMD High Definition Audio Device)"),
            "AMD High Definition\u{2026}"
        );
        assert_eq!(short_name("Speakers (2- USB Audio)"), "USB Audio");
        assert_eq!(short_name("Speakers (2 Ears)"), "2 Ears");
        assert_eq!(short_name("Speakers (7-)"), "7-");
        let o = options(
            &["A (Same)".into(), "B (Same)".into(), "B (Same)".into()],
            "Default",
        );
        assert_eq!(o, vec!["Default", "A", "B", "B 2"]);
        // Names that start alike show their ends.
        let o = options(
            &[
                "Słuchawki (2 \u{2014} Arctis Pro Wireless Game)".into(),
                "Zestaw słuchawkowy (2 \u{2014} Arctis Pro Wireless Chat)".into(),
                "Mikrofon (HyperX QuadCast S)".into(),
            ],
            "Default",
        );
        assert_eq!(
            o,
            vec![
                "Default",
                "\u{2026}Pro Wireless Game",
                "\u{2026}Pro Wireless Chat",
                "HyperX QuadCast S"
            ]
        );
        // Two screens' speakers, the same device: named by the screens.
        let o = options(
            &[
                "3 - 27G4 (AMD High Definition Audio Device)".into(),
                "4 - 27G4HRE (AMD High Definition Audio Device)".into(),
                "Wyjście cyfrowe (High Definition Audio Device)".into(),
            ],
            "Default",
        );
        assert_eq!(
            o,
            vec!["Default", "27G4", "27G4HRE", "High Definition Aud\u{2026}"]
        );
    }

    #[test]
    fn a_long_device_list_is_cut_to_what_a_list_holds() {
        let names: Vec<String> = (0..30).map(|i| format!("d{i}")).collect();
        assert_eq!(options(&names, "Default").len(), MAX_OPTIONS);
        assert_eq!(index_of(&names, "d20"), 0, "not listed: default");
    }
}
