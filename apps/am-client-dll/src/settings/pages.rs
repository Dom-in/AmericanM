//! AmericanM's settings pages, as data: what each page shows and the
//! value of each of its rows.
//!
//! A page has an owner (the voice chat, the key binds, a resource) that
//! says what it shows with [`set_page`] and hears the player's changes
//! from [`changes`]. A row's value is a `u32` cell that the settings screen
//! reads and writes itself (see `native`); the owner sets it with
//! [`set_value`]. Nothing here touches the game: the screen's hooks read
//! the pages through [`with_pages`].

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

/// What a row is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// A number from `min` to `max`.
    Slider { min: u32, max: u32 },
    /// One of named options (at most 16); the value is the index.
    List(Vec<String>),
    /// Only its label: the player picks it (Enter, A).
    Button,
    /// A text on the right (such as a key's name), which the owner changes
    /// with `show_text`; the player picks the row (Enter, A).
    Text(String),
    /// Off or on (0 or 1), each with a word.
    Switch { off: String, on: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Unique in its page; names the value.
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: Kind,
    /// The value it starts with (the first time the row is seen).
    pub value: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Unique among the pages: names the tab.
    pub id: String,
    pub label: String,
    /// Shown on one of the game's own tabs (its id) instead of a tab of
    /// its own, after the tab's rows.
    pub on: Option<u32>,
    pub sections: Vec<Section>,
}

impl Row {
    /// The values the row can hold (first, last).
    fn range(&self) -> (u32, u32) {
        match &self.kind {
            Kind::Slider { min, max } => (*min, *max),
            Kind::List(o) => (0, o.len().saturating_sub(1) as u32),
            Kind::Switch { .. } | Kind::Text(_) => (0, 1),
            Kind::Button => (0, 0),
        }
    }
}

struct Cell {
    value: &'static AtomicU32,
    /// The value last told to the owner (or set by it).
    seen: u32,
}

#[derive(Default)]
struct State {
    /// In tab order: the order they came.
    pages: Vec<Page>,
    cells: HashMap<(String, String), Cell>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

impl State {
    fn add_cells(&mut self, page: &Page) {
        for row in page.sections.iter().flat_map(|s| &s.rows) {
            let (lo, hi) = row.range();
            let v = row.value.clamp(lo, hi);
            let c = self
                .cells
                .entry((page.id.clone(), row.id.clone()))
                .or_insert_with(|| Cell {
                    value: Box::leak(Box::new(AtomicU32::new(v))),
                    seen: v,
                });
            if !(lo..=hi).contains(&c.value.load(Ordering::Relaxed)) {
                c.value.store(v, Ordering::Relaxed);
                c.seen = v;
            }
        }
    }
}

/// Makes the values of `page`'s rows, without showing it (see
/// [`set_page`]).
pub fn add_cells(page: &Page) {
    with(|s| s.add_cells(page));
}

/// How many rows have a value on the pages `mine` picks, shown or not,
/// once `page` is among them: values are kept for the process.
pub fn cells_with(page: &Page, mine: impl Fn(&str) -> bool) -> usize {
    with(|s| {
        let new = page
            .sections
            .iter()
            .flat_map(|sec| &sec.rows)
            .filter(|r| !s.cells.contains_key(&(page.id.clone(), r.id.clone())))
            .count();
        new + s.cells.keys().filter(|(p, _)| mine(p)).count()
    })
}

/// Shows `page` (a new one, or in place of the page with its id). Rows new
/// to the page start at their `value`; rows seen before keep theirs, if
/// they can still hold it.
pub fn set_page(page: Page) {
    with(|s| {
        s.add_cells(&page);
        match s.pages.iter_mut().find(|p| p.id == page.id) {
            Some(p) => *p = page,
            None => s.pages.push(page),
        }
    });
}

/// Takes away every page `gone` picks; their ids.
pub fn remove_pages(gone: impl Fn(&str) -> bool) -> Vec<String> {
    with(|s| {
        let ids: Vec<String> = s
            .pages
            .iter()
            .filter(|p| gone(&p.id))
            .map(|p| p.id.clone())
            .collect();
        s.pages.retain(|p| !gone(&p.id));
        ids
    })
}

/// The kind of a row of a page shown now.
pub fn kind(page: &str, row: &str) -> Option<Kind> {
    with(|s| {
        s.pages
            .iter()
            .find(|p| p.id == page)?
            .sections
            .iter()
            .flat_map(|sec| &sec.rows)
            .find(|r| r.id == row)
            .map(|r| r.kind.clone())
    })
}

/// Sets a row's value (the owner's own change: not one of [`changes`]).
pub fn set_value(page: &str, row: &str, value: u32) {
    with(|s| {
        if let Some(c) = s.cells.get_mut(&(page.to_owned(), row.to_owned())) {
            c.value.store(value, Ordering::Relaxed);
            c.seen = value;
        }
    });
}

/// A row's value now.
pub fn value(page: &str, row: &str) -> Option<u32> {
    with(|s| {
        s.cells
            .get(&(page.to_owned(), row.to_owned()))
            .map(|c| c.value.load(Ordering::Relaxed))
    })
}

/// The values the player changed on the pages `mine` picks since the
/// last call: (page, row, value). Each owner asks for its own pages, so
/// one owner never takes another's changes.
pub fn changes(mine: impl Fn(&str) -> bool) -> Vec<(String, String, u32)> {
    with(|s| {
        let mut out = Vec::new();
        for ((p, r), c) in s.cells.iter_mut() {
            if !mine(p) {
                continue;
            }
            let v = c.value.load(Ordering::Relaxed);
            if v != c.seen {
                c.seen = v;
                out.push((p.clone(), r.clone(), v));
            }
        }
        out.sort();
        out
    })
}

/// The cell the screen reads and writes for a row.
pub fn cell(page: &str, row: &str) -> Option<&'static AtomicU32> {
    with(|s| {
        s.cells
            .get(&(page.to_owned(), row.to_owned()))
            .map(|c| c.value)
    })
}

/// Runs `f` on the pages, in tab order.
pub fn with_pages<R>(f: impl FnOnce(&[Page]) -> R) -> R {
    with(|s| f(&s.pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, rows: &[(&str, Kind, u32)]) -> Page {
        Page {
            id: id.into(),
            label: id.into(),
            on: None,
            sections: vec![Section {
                title: "S".into(),
                rows: rows
                    .iter()
                    .map(|(r, k, v)| Row {
                        id: (*r).into(),
                        label: (*r).into(),
                        description: String::new(),
                        kind: k.clone(),
                        value: *v,
                    })
                    .collect(),
            }],
        }
    }

    #[test]
    fn the_players_changes_are_told_once_and_the_owners_are_not() {
        let slider = Kind::Slider { min: 0, max: 10 };
        set_page(page(
            "t1",
            &[
                ("a", slider.clone(), 3),
                ("b", Kind::List(vec!["x".into(), "y".into()]), 9),
            ],
        ));
        // Clamped to the options.
        assert_eq!(value("t1", "b"), Some(1));
        // The screen writes the cell.
        cell("t1", "a").unwrap().store(7, Ordering::Relaxed);
        // Another owner does not take this page's changes.
        assert!(changes(|p| p == "t0").is_empty());
        let c = changes(|p| p == "t1");
        assert_eq!(c, vec![("t1".to_string(), "a".to_string(), 7)]);
        assert!(changes(|p| p == "t1").is_empty());
        // The owner's own value is not a change.
        set_value("t1", "a", 2);
        assert!(changes(|p| p == "t1").is_empty());
        // Shown again: the value stays.
        set_page(page("t1", &[("a", slider, 5)]));
        assert_eq!(value("t1", "a"), Some(2));
        // A value the row cannot hold any more does not stay, and is not
        // the player's change.
        let narrow = Kind::Slider { min: 4, max: 6 };
        set_page(page("t1", &[("a", narrow, 5)]));
        assert_eq!(value("t1", "a"), Some(5));
        assert!(changes(|p| p == "t1").is_empty());
        assert_eq!(remove_pages(|p| p == "t1"), ["t1"]);
    }
}
