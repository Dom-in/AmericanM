//! Loading progress for the in-game loading screen.
//!
//! The launcher reads the translation layer's output, turns the lines it
//! knows into [`Step`]s and appends them, one per line, to a file it names
//! in [`ENV`]; the client inside the game reads that file and adds its own
//! steps (boot states, resource downloads). The loading screen page shows
//! them.

/// The variable naming the progress file in the game's environment.
pub const ENV: &str = "AMERICANM_LOADING";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// A short machine name: `layer`, `game`, `graphics`, `pipelines`,
    /// `pipelines-done`, `session`, `world`, `resources`, `ready`.
    pub stage: String,
    /// What to show.
    pub text: String,
}

impl Step {
    pub fn new(stage: &str, text: impl Into<String>) -> Step {
        Step {
            stage: stage.to_owned(),
            text: text.into(),
        }
    }

    /// One line of the progress file (no newline).
    pub fn encode(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
        format!("{}\t{}", clean(&self.stage), clean(&self.text))
    }

    pub fn decode(line: &str) -> Option<Step> {
        let (stage, text) = line.trim_end_matches(['\r', '\n']).split_once('\t')?;
        (!stage.is_empty()).then(|| Step::new(stage, text))
    }
}

/// Drops terminal colour codes (`ESC [ ... m`).
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The value of `key=value` in a log line.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace()
        .find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
}

/// A step for a line of the layer's (larp's) output, if it marks one.
pub fn from_layer_line(line: &str) -> Option<Step> {
    let line = plain(line);
    let l = line.as_str();
    if l.contains("mod loaded") && l.contains("americanm_client") {
        return Some(Step::new("layer", "Translation layer started"));
    }
    if l.starts_with("mapped at") {
        return Some(Step::new("game", "Game loaded into memory"));
    }
    if l.contains("host device: D3D12 device made") {
        return Some(Step::new("graphics", "Graphics device ready"));
    }
    if l.contains("host pipeline workers: started") {
        let workers = field(l, "workers").unwrap_or("?");
        return Some(Step::new(
            "pipelines",
            format!("Compiling graphics pipelines ({workers} workers)"),
        ));
    }
    if l.contains("pipelines: every queued one is made") {
        let made = field(l, "made").unwrap_or("all");
        let secs = field(l, "held_ms")
            .and_then(|ms| ms.parse::<f64>().ok())
            .map(|ms| format!(" in {:.1} s", ms / 1000.0))
            .unwrap_or_default();
        return Some(Step::new(
            "pipelines-done",
            format!("{made} graphics pipelines ready{secs}"),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_lines_become_steps() {
        let s = from_layer_line(
            "\u{1b}[2m2026-12-08T09:43:52Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m larp_gpu::pipeline::make: pipelines: every queued one is made, the title gets its input made=107604 held_ms=12013",
        )
        .unwrap();
        assert_eq!(s.stage, "pipelines-done");
        assert_eq!(s.text, "107604 graphics pipelines ready in 12.0 s");
        let s = from_layer_line(
            "2026Z  INFO larp_gpu::pipeline::make: host pipeline workers: started workers=12",
        )
        .unwrap();
        assert_eq!(s.text, "Compiling graphics pipelines (12 workers)");
        assert_eq!(
            from_layer_line("mapped at      0x7ff97a1c0000 (preferred 0x140000000)")
                .unwrap()
                .stage,
            "game"
        );
        assert!(from_layer_line("WARN shader: does not translate").is_none());
    }

    #[test]
    fn steps_round_trip_one_line_each() {
        let s = Step::new("world", "Loading\tthe\nworld");
        let line = s.encode();
        assert!(!line.contains('\n'));
        assert_eq!(
            Step::decode(&line),
            Some(Step::new("world", "Loading the world"))
        );
        assert_eq!(Step::decode("no tab"), None);
    }
}
