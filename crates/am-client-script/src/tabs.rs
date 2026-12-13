//! Settings tabs that resources add to the game's settings screen: a tab of
//! sections, each a list of switches, lists, sliders and buttons.
//!
//! Scripts describe a tab with `AddSettingsTab(id, label, sections)` and
//! hear the player's changes as `americanm:settingChanged(tab, row,
//! value)`. What the player picks is saved for the server they are on
//! ([`SavedValues`]) and comes back the next time the resource adds the tab.
//! Nothing here touches the game: the client DLL shows the tab and tells
//! the script what the player changed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mlua::Table;

/// The event a resource hears when the player changes one of its rows.
pub const CHANGED_EVENT: &str = "americanm:settingChanged";

/// Tabs one resource may have.
pub const TABS_MAX: usize = 4;
pub const SECTIONS_MAX: usize = 8;
/// Rows in one section.
pub const ROWS_MAX: usize = 32;
/// A list's options (the settings screen's own limit).
pub const OPTIONS_MAX: usize = 16;
/// The longest tab or row id.
pub const ID_MAX: usize = 32;
/// The most characters a label shows (more wraps the row).
pub const LABEL_MAX: usize = 40;
pub const DESCRIPTION_MAX: usize = 300;
/// The top of a slider.
pub const SLIDER_MAX: u32 = 1000;

/// What a row is, and what its value means.
#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    /// Off (0) or on (1); the words shown for each (the game's language's
    /// "Off" and "On" when none).
    Switch {
        off: Option<String>,
        on: Option<String>,
    },
    /// One of named options; the value is the index (from 0).
    List(Vec<String>),
    /// A whole number from `min` to `max`.
    Slider { min: u32, max: u32 },
    /// Only its label: the player picks it.
    Button,
}

impl RowKind {
    /// The values a row of this kind can hold.
    pub fn range(&self) -> (u32, u32) {
        match self {
            RowKind::Switch { .. } => (0, 1),
            RowKind::List(o) => (0, o.len().saturating_sub(1) as u32),
            RowKind::Slider { min, max } => (*min, *max),
            RowKind::Button => (0, 0),
        }
    }

    fn holds(&self, v: u32) -> bool {
        let (lo, hi) = self.range();
        !matches!(self, RowKind::Button) && (lo..=hi).contains(&v)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabRow {
    /// Unique in its tab.
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: RowKind,
    pub value: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabSection {
    pub title: String,
    pub rows: Vec<TabRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    /// Unique among the resource's tabs.
    pub id: String,
    pub label: String,
    pub sections: Vec<TabSection>,
}

impl Tab {
    pub fn row(&self, id: &str) -> Option<&TabRow> {
        self.sections
            .iter()
            .flat_map(|s| &s.rows)
            .find(|r| r.id == id)
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut TabRow> {
        self.sections
            .iter_mut()
            .flat_map(|s| &mut s.rows)
            .find(|r| r.id == id)
    }

    /// Sets a row's value; true when it changed (an unknown row, a button
    /// or a value it cannot hold changes nothing).
    pub fn set(&mut self, row: &str, value: u32) -> bool {
        match self.row_mut(row) {
            Some(r) if r.kind.holds(value) && r.value != value => {
                r.value = value;
                true
            }
            _ => false,
        }
    }
}

/// What a resource does with its tabs.
#[derive(Debug, Clone, PartialEq)]
pub enum TabOp {
    /// `AddSettingsTab`: a new tab, or one in place of the tab with its id.
    Set(Tab),
    /// `RemoveSettingsTab`.
    Remove { tab: String },
    /// `SetSettingsValue`: the resource's own change of a row's value.
    Value {
        tab: String,
        row: String,
        value: u32,
    },
}

/// The values the player picked on one server's tabs, by (resource, tab,
/// row). Saved as text: a line per value, `resource<TAB>tab<TAB>row<TAB>value`.
#[derive(Debug, Default)]
pub struct SavedValues {
    values: BTreeMap<(String, String, String), u32>,
    dirty: bool,
}

/// [`SavedValues`] shared by the resources of one session.
pub type SavedTabs = Arc<Mutex<SavedValues>>;

impl SavedValues {
    /// Reads saved values; lines that are not values are left out.
    pub fn parse(text: &str) -> Self {
        let mut values = BTreeMap::new();
        for line in text.lines() {
            let mut f = line.split('\t');
            let (Some(r), Some(t), Some(row), Some(v), None) =
                (f.next(), f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            if r.is_empty() || check_id(t).is_err() || check_id(row).is_err() {
                continue;
            }
            if let Ok(v) = v.trim().parse::<u32>() {
                values.insert((r.to_owned(), t.to_owned(), row.to_owned()), v);
            }
        }
        Self {
            values,
            dirty: false,
        }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for ((r, t, row), v) in &self.values {
            out.push_str(&format!("{r}\t{t}\t{row}\t{v}\n"));
        }
        out
    }

    pub fn get(&self, resource: &str, tab: &str, row: &str) -> Option<u32> {
        self.values
            .get(&(resource.to_owned(), tab.to_owned(), row.to_owned()))
            .copied()
    }

    pub fn set(&mut self, resource: &str, tab: &str, row: &str, value: u32) {
        // A name that would break its line is not saved.
        if resource.is_empty() || resource.contains(['\t', '\n', '\r']) {
            return;
        }
        let key = (resource.to_owned(), tab.to_owned(), row.to_owned());
        if self.values.insert(key, value) != Some(value) {
            self.dirty = true;
        }
    }

    /// Whether values changed since the last call (they are to be saved).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

/// A tab's or row's id: 1-32 of `A-Z a-z 0-9 _ -`.
pub fn check_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{id:?}: ids are 1-{ID_MAX} letters, digits, _ or -"
        ))
    }
}

/// `s` on one line, cut to `max` characters, without the game's markup:
/// it reads `~...~` in its texts as codes (colours, key glyphs), which are
/// not a server's to write. A code goes whole, a lone `~` alone.
fn one_line(s: &str, max: usize) -> String {
    let mut plain = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('~') {
        plain.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        rest = match after.find('~') {
            Some(j) if j <= 32 && !after[..j].contains(char::is_whitespace) => &after[j + 1..],
            _ => after,
        };
    }
    plain.push_str(rest);
    plain
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn whole(v: &mlua::Value, what: &str) -> mlua::Result<i64> {
    match v {
        mlua::Value::Integer(i) => Ok(*i),
        mlua::Value::Number(n) if n.fract() == 0.0 && n.is_finite() => Ok(*n as i64),
        _ => Err(mlua::Error::runtime(format!(
            "{what} must be a whole number"
        ))),
    }
}

/// A row's value from what a script gave: a switch's boolean, a list's
/// option (its number from 1, or its text), a slider's number.
pub fn value_from_lua(kind: &RowKind, v: &mlua::Value) -> mlua::Result<u32> {
    let bad = |m: &str| Err(mlua::Error::runtime(m.to_owned()));
    let value = match (kind, v) {
        (RowKind::Switch { .. }, mlua::Value::Boolean(b)) => u32::from(*b),
        (RowKind::Switch { .. }, _) => return bad("a switch's value is true or false"),
        (RowKind::List(options), mlua::Value::String(s)) => {
            // Cut as the options are.
            let s = one_line(&s.to_str()?, LABEL_MAX);
            match options.iter().position(|o| *o == s) {
                Some(i) => i as u32,
                None => return bad("not one of the list's options"),
            }
        }
        (RowKind::List(options), v) => {
            let n = whole(v, "a list's value")?;
            if n < 1 || n as usize > options.len() {
                return bad("a list's value is an option's number, from 1");
            }
            (n - 1) as u32
        }
        (RowKind::Slider { min, max }, v) => {
            let n = whole(v, "a slider's value")?;
            if n < i64::from(*min) || n > i64::from(*max) {
                return bad("the value is outside the slider");
            }
            n as u32
        }
        (RowKind::Button, _) => return bad("a button has no value"),
    };
    Ok(value)
}

/// A row's value as scripts see it (nil for a button).
pub fn value_to_lua(kind: &RowKind, v: u32) -> mlua::Value {
    match kind {
        RowKind::Switch { .. } => mlua::Value::Boolean(v != 0),
        RowKind::List(_) => mlua::Value::Integer(i64::from(v) + 1),
        RowKind::Slider { .. } => mlua::Value::Integer(i64::from(v)),
        RowKind::Button => mlua::Value::Nil,
    }
}

/// The same, as an event argument.
pub fn value_to_arg(kind: &RowKind, v: Option<u32>) -> am_protocol::Value {
    use am_protocol::Value;
    match (kind, v) {
        (RowKind::Switch { .. }, Some(v)) => Value::Bool(v != 0),
        (RowKind::List(_), Some(v)) => Value::Int(i64::from(v) + 1),
        (RowKind::Slider { .. }, Some(v)) => Value::Int(i64::from(v)),
        // A button picked.
        (RowKind::Button, _) => Value::Bool(true),
        (_, None) => Value::Nil,
    }
}

fn opt_text(t: &Table, key: &str, max: usize) -> mlua::Result<String> {
    Ok(t.get::<Option<String>>(key)?
        .map(|s| one_line(&s, max))
        .unwrap_or_default())
}

/// A tab from `AddSettingsTab`'s arguments:
///
/// ```lua
/// { { title = "HUD", rows = {
///     { id = "speed", type = "switch", label = "Speedometer", value = true },
///     { id = "units", type = "list", label = "Units", options = { "km/h", "mph" } },
///     { id = "size", type = "slider", label = "Size", min = 1, max = 10, value = 5 },
///     { id = "reset", type = "button", label = "Reset", description = "..." },
/// } } }
/// ```
pub fn tab_from_lua(id: &str, label: &str, sections: &Table) -> mlua::Result<Tab> {
    let err = |m: String| mlua::Error::runtime(m);
    check_id(id).map_err(err)?;
    let label = one_line(label, LABEL_MAX);
    if label.is_empty() {
        return Err(err("a tab needs a label".into()));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (si, sec) in sections.sequence_values::<Table>().enumerate() {
        let sec = sec.map_err(|_| err(format!("section {}: not a table", si + 1)))?;
        if si >= SECTIONS_MAX {
            return Err(err(format!("at most {SECTIONS_MAX} sections")));
        }
        let title = opt_text(&sec, "title", LABEL_MAX)?;
        let rows_t: Table = sec
            .get::<Option<Table>>("rows")?
            .ok_or_else(|| err(format!("section {}: no rows", si + 1)))?;
        let mut rows = Vec::new();
        for (ri, row) in rows_t.sequence_values::<Table>().enumerate() {
            let at = format!("section {}, row {}", si + 1, ri + 1);
            let row = row.map_err(|_| err(format!("{at}: not a table")))?;
            if ri >= ROWS_MAX {
                return Err(err(format!("at most {ROWS_MAX} rows a section")));
            }
            let rid: String = row
                .get::<Option<String>>("id")?
                .ok_or_else(|| err(format!("{at}: no id")))?;
            check_id(&rid).map_err(|e| err(format!("{at}: {e}")))?;
            if !seen.insert(rid.clone()) {
                return Err(err(format!("{at}: id {rid:?} twice")));
            }
            let kind_name: String = row.get::<Option<String>>("type")?.unwrap_or_default();
            let kind = match kind_name.to_ascii_lowercase().as_str() {
                "switch" | "toggle" | "checkbox" => RowKind::Switch {
                    off: row
                        .get::<Option<String>>("off")?
                        .map(|s| one_line(&s, LABEL_MAX)),
                    on: row
                        .get::<Option<String>>("on")?
                        .map(|s| one_line(&s, LABEL_MAX)),
                },
                "list" => {
                    let o: Table = row
                        .get::<Option<Table>>("options")?
                        .ok_or_else(|| err(format!("{at}: a list needs options")))?;
                    let options: Vec<String> = o
                        .sequence_values::<String>()
                        .map(|s| s.map(|s| one_line(&s, LABEL_MAX)))
                        .collect::<mlua::Result<_>>()?;
                    if options.is_empty() || options.len() > OPTIONS_MAX {
                        return Err(err(format!("{at}: a list has 1-{OPTIONS_MAX} options")));
                    }
                    RowKind::List(options)
                }
                "slider" => {
                    let min = match row.get::<mlua::Value>("min")? {
                        mlua::Value::Nil => 0,
                        v => whole(&v, "min")?,
                    };
                    let max = whole(&row.get::<mlua::Value>("max")?, "a slider's max")?;
                    if min < 0 || max > i64::from(SLIDER_MAX) || min >= max {
                        return Err(err(format!(
                            "{at}: a slider runs from min to max, 0 to {SLIDER_MAX}"
                        )));
                    }
                    RowKind::Slider {
                        min: min as u32,
                        max: max as u32,
                    }
                }
                "button" => RowKind::Button,
                _ => {
                    return Err(err(format!("{at}: type is switch, list, slider or button")));
                }
            };
            let value = match (row.get::<mlua::Value>("value")?, &kind) {
                (_, RowKind::Button) | (mlua::Value::Nil, _) => kind.range().0,
                (v, k) => value_from_lua(k, &v).map_err(|e| err(format!("{at}: {e}")))?,
            };
            let label = opt_text(&row, "label", LABEL_MAX)?;
            rows.push(TabRow {
                label: if label.is_empty() { rid.clone() } else { label },
                id: rid,
                description: opt_text(&row, "description", DESCRIPTION_MAX)?,
                kind,
                value,
            });
        }
        out.push(TabSection { title, rows });
    }
    if out.iter().all(|s| s.rows.is_empty()) {
        return Err(err("a tab needs at least one row".into()));
    }
    Ok(Tab {
        id: id.to_owned(),
        label,
        sections: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_values_round_trip_and_skip_bad_lines() {
        let mut s = SavedValues::parse("hud\tmain\tspeed\t1\nbad line\nhud\tmain\tsize\tx\n");
        assert_eq!(s.get("hud", "main", "speed"), Some(1));
        assert_eq!(s.get("hud", "main", "size"), None);
        assert!(!s.take_dirty());
        s.set("hud", "main", "speed", 1);
        assert!(!s.take_dirty(), "the same value is no change");
        s.set("hud", "main", "size", 7);
        s.set("bad\tname", "main", "size", 7);
        assert!(s.take_dirty());
        assert!(!s.take_dirty());
        let again = SavedValues::parse(&s.to_text());
        assert_eq!(again.get("hud", "main", "size"), Some(7));
        assert_eq!(again.to_text(), s.to_text());
    }

    #[test]
    fn texts_are_one_short_line_without_markup() {
        assert_eq!(one_line(" a\nb\u{7}~INPUT_JUMP~ ", 40), "a b");
        assert_eq!(one_line("~r~Red~s~ car", 40), "Red car");
        assert_eq!(one_line("5 ~ 6 ~ 7", 40), "5  6  7");
        assert_eq!(one_line(&"ż".repeat(60), LABEL_MAX).chars().count(), 40);
        // An option is found by its text as the script wrote it.
        let long = "x".repeat(LABEL_MAX + 9);
        let lua = mlua::Lua::new();
        let kind = RowKind::List(vec!["y".into(), one_line(&long, LABEL_MAX)]);
        let v = mlua::Value::String(lua.create_string(&long).unwrap());
        assert_eq!(value_from_lua(&kind, &v).unwrap(), 1);
    }

    #[test]
    fn ids_are_short_and_plain() {
        assert!(check_id("hud_main-2").is_ok());
        for bad in ["", "a b", "a:b", "a\tb", &"x".repeat(ID_MAX + 1)] {
            assert!(check_id(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_tab_keeps_values_it_can_hold() {
        let mut t = Tab {
            id: "t".into(),
            label: "T".into(),
            sections: vec![TabSection {
                title: String::new(),
                rows: vec![
                    TabRow {
                        id: "s".into(),
                        label: "S".into(),
                        description: String::new(),
                        kind: RowKind::Slider { min: 2, max: 4 },
                        value: 2,
                    },
                    TabRow {
                        id: "b".into(),
                        label: "B".into(),
                        description: String::new(),
                        kind: RowKind::Button,
                        value: 0,
                    },
                ],
            }],
        };
        assert!(t.set("s", 4));
        assert!(!t.set("s", 4));
        assert!(!t.set("s", 5));
        assert!(!t.set("s", 1));
        assert!(!t.set("b", 0));
        assert!(!t.set("nope", 3));
        assert_eq!(t.row("s").unwrap().value, 4);
    }
}
