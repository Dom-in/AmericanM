//! The F8 console: drops down from the top of the game window with the
//! client's log and a command line (`ui/console/index.html`).
//!
//! Its own commands: `connect <address>`, `disconnect`, `quit`, `clear`,
//! `help`; anything else runs a client resource's command (`RegisterCommand`)
//! or, when none has it, goes to the server as a command (as `/name` in
//! chat). Every client log line shows up here too.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::loading::json_str;

pub const RESOURCE: &str = "americanm-console";
pub const PAGE: &str = "console/index.html";
/// Lines kept.
const KEEP: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Log,
    Input,
    Reply,
}

#[derive(Default)]
struct Console {
    /// Lines typed on the page, not handled yet.
    typed: VecDeque<String>,
    /// The page (re)loaded and wants everything.
    wants_all: bool,
    lines: VecDeque<(Kind, String)>,
    /// Lines added since the page last got them (sent as they come).
    fresh: Vec<(Kind, String)>,
    /// The page should start over (cleared).
    reset: bool,
}

static CONSOLE: Mutex<Option<Console>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Console) -> R) -> R {
    let mut g = CONSOLE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Console::default))
}

/// Handles a page's message: `{"op":"command","line":...}` or
/// `{"op":"ready"}`.
pub fn from_page(text: &str) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    with(|c| match v["op"].as_str() {
        Some("command") => {
            if let Some(l) = v["line"].as_str() {
                c.typed.push_back(l.chars().take(512).collect());
            }
        }
        Some("ready") => c.wants_all = true,
        _ => {}
    });
}

/// The next line typed on the page.
pub fn next_typed() -> Option<String> {
    with(|c| c.typed.pop_front())
}

/// Whether the page asked for everything since the last call.
pub fn take_wants_all() -> bool {
    with(|c| std::mem::take(&mut c.wants_all))
}

/// Adds a line (every log line comes through here).
pub fn push(kind: Kind, text: &str) {
    with(|c| {
        for line in text.lines() {
            c.lines.push_back((kind.clone(), line.to_owned()));
            c.fresh.push((kind.clone(), line.to_owned()));
        }
        while c.lines.len() > KEEP {
            c.lines.pop_front();
        }
        if c.fresh.len() > KEEP {
            let drop = c.fresh.len() - KEEP;
            c.fresh.drain(..drop);
        }
    });
}

pub fn clear() {
    with(|c| {
        c.lines.clear();
        c.fresh.clear();
        c.reset = true;
    });
}

/// What a typed line asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Connect(String),
    Disconnect,
    Quit,
    Clear,
    Help,
    /// For the server: the line without a leading `/`.
    Server(String),
    Nothing,
}

pub fn parse(line: &str) -> Command {
    let line = line.trim().trim_start_matches('/');
    let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match cmd.to_ascii_lowercase().as_str() {
        "" => Command::Nothing,
        "connect" if !rest.trim().is_empty() => Command::Connect(rest.trim().to_owned()),
        "disconnect" => Command::Disconnect,
        "quit" | "exit" => Command::Quit,
        "clear" | "cls" => Command::Clear,
        "help" | "?" => Command::Help,
        _ => Command::Server(line.to_owned()),
    }
}

pub const HELP: &str = "connect <address>  join a server\n\
                        disconnect         leave the server\n\
                        quit               close the game\n\
                        clear              empty this console\n\
                        resources          the client resources running\n\
                        anything else      a client resource's command (RegisterCommand),\n                   \
                        or else the server's (/command in chat)";

fn line_json((kind, text): &(Kind, String)) -> String {
    let k = match kind {
        Kind::Log => "log",
        Kind::Input => "in",
        Kind::Reply => "reply",
    };
    format!("{{\"k\":\"{k}\",\"t\":{}}}", json_str(text))
}

/// The page's message: everything (`all`), or only what is new.
pub fn message(open: bool, all: bool) -> Option<String> {
    with(|c| {
        let reset = std::mem::take(&mut c.reset);
        let (lines, replace): (Vec<String>, bool) = if all || reset {
            c.fresh.clear();
            (c.lines.iter().map(line_json).collect(), true)
        } else if c.fresh.is_empty() {
            return None;
        } else {
            (c.fresh.drain(..).map(|l| line_json(&l)).collect(), false)
        };
        Some(format!(
            "{{\"type\":\"americanm:console\",\"open\":{open},\"replace\":{replace},\"lines\":[{}]}}",
            lines.join(",")
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_ours_or_the_servers() {
        assert_eq!(
            parse(" connect 1.2.3.4:30199 "),
            Command::Connect("1.2.3.4:30199".into())
        );
        assert_eq!(parse("/disconnect"), Command::Disconnect);
        assert_eq!(parse("QUIT"), Command::Quit);
        assert_eq!(parse("connect"), Command::Server("connect".into()));
        assert_eq!(parse("/hello a b"), Command::Server("hello a b".into()));
        assert_eq!(parse("   "), Command::Nothing);
    }

    #[test]
    fn lines_go_out_once_then_all_on_reopen() {
        clear();
        let _ = message(false, true);
        push(Kind::Log, "one\ntwo");
        let m = message(true, false).unwrap();
        assert!(m.contains("\"t\":\"one\"") && m.contains("\"replace\":false"));
        assert!(message(true, false).is_none());
        push(Kind::Input, "help");
        let m = message(true, true).unwrap();
        assert!(m.contains("\"replace\":true") && m.contains("\"k\":\"in\""));
    }
}
