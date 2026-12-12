//! Resources' tabs on the game's settings screen (`AddSettingsTab`): each
//! becomes one of our pages ([`pages`]), named `res:<resource>:<tab>`.
//!
//! The scripts thread carries out the scripts' tab requests ([`apply`]),
//! takes a stopped resource's tabs away ([`resource_stopped`]) and asks what
//! the player changed or picked ([`poll`]). The player's picks are saved
//! per server by the session (`server-settings\<server>.txt`).
//!
//! The screen makes its tab bar when it opens: a tab added while it is up
//! shows the next time it opens.

use am_client_script::tabs::{RowKind, Tab, TabOp};

use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};

/// The start of every resource page's id.
const PREFIX: &str = "res:";

fn page_id(resource: &str, tab: &str) -> String {
    format!("{PREFIX}{resource}:{tab}")
}

/// (resource, tab) of a resource page's id (tab ids have no `:`).
fn split(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(PREFIX)?.rsplit_once(':')
}

/// `tab` of `resource` as a page, in the words of `w`.
pub fn page(resource: &str, tab: &Tab, w: &Words) -> Page {
    let word = |own: &Option<String>, key: &str| match own {
        Some(s) if !s.is_empty() => s.clone(),
        _ => w.get(key).to_owned(),
    };
    Page {
        id: page_id(resource, &tab.id),
        label: tab.label.clone(),
        on: None,
        sections: tab
            .sections
            .iter()
            .map(|s| Section {
                title: s.title.clone(),
                rows: s
                    .rows
                    .iter()
                    .map(|r| Row {
                        id: r.id.clone(),
                        label: r.label.clone(),
                        description: r.description.clone(),
                        kind: match &r.kind {
                            RowKind::Switch { off, on } => Kind::Switch {
                                off: word(off, "tabs.off"),
                                on: word(on, "tabs.on"),
                            },
                            RowKind::List(o) => Kind::List(o.clone()),
                            RowKind::Slider { min, max } => Kind::Slider {
                                min: *min,
                                max: *max,
                            },
                            RowKind::Button => Kind::Button,
                        },
                        value: r.value,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// A page without its values: when this changes, a page that is up is
/// built again; values alone change in place.
fn shape(p: &Page) -> Page {
    let mut p = p.clone();
    for r in p.sections.iter_mut().flat_map(|s| &mut s.rows) {
        r.value = 0;
    }
    p
}

/// Carries out a resource's request for its tabs.
pub fn apply(resource: &str, op: &TabOp) {
    match op {
        TabOp::Set(tab) => {
            let p = page(resource, tab, &words::for_language(super::language()));
            let was = pages::with_pages(|ps| ps.iter().find(|q| q.id == p.id).map(shape));
            let values: Vec<(String, u32)> = p
                .sections
                .iter()
                .flat_map(|s| &s.rows)
                .filter(|r| r.kind != Kind::Button)
                .map(|r| (r.id.clone(), r.value))
                .collect();
            let id = p.id.clone();
            let changed = was.is_some_and(|w| w != shape(&p));
            if changed {
                super::retext(&p);
            }
            pages::set_page(p);
            // A row seen before keeps its cell: the script's value goes in.
            for (row, value) in values {
                super::update(&id, &row, value);
            }
            if changed {
                super::refresh();
            }
        }
        TabOp::Remove { tab } => pages::remove_page(&page_id(resource, tab)),
        TabOp::Value { tab, row, value } => super::update(&page_id(resource, tab), row, *value),
    }
}

/// A resource stopped: its tabs go.
pub fn resource_stopped(resource: &str) {
    let mine = format!("{PREFIX}{resource}:");
    pages::remove_pages(|id| {
        id.starts_with(&mine) && split(id).is_some_and(|(r, _)| r == resource)
    });
}

/// What the player changed on resources' tabs since the last call, as
/// (resource, tab, row, value); a picked button has no value.
pub fn poll() -> Vec<(String, String, String, Option<u32>)> {
    use std::sync::atomic::{AtomicU32, Ordering};
    /// The picks (Enter, A) counted at the last call; `u32::MAX` before it.
    static ACCEPTS: AtomicU32 = AtomicU32::new(u32::MAX);
    let mut out: Vec<_> = pages::changes(|p| p.starts_with(PREFIX))
        .into_iter()
        .filter_map(|(p, row, v)| {
            let (res, tab) = split(&p)?;
            Some((res.to_owned(), tab.to_owned(), row, Some(v)))
        })
        .collect();
    let now = crate::input::accepts();
    let was = ACCEPTS.swap(now, Ordering::Relaxed);
    if was != u32::MAX
        && was != now
        && let Some((p, row)) = super::focused()
        && pages::kind(&p, &row) == Some(Kind::Button)
        && let Some((res, tab)) = split(&p)
    {
        out.push((res.to_owned(), tab.to_owned(), row, None));
    }
    out
}

/// The file a server's picks are saved in: `server` (its address) made a
/// file name.
pub fn saved_file(root: &std::path::Path, server: &str) -> std::path::PathBuf {
    let name: String = server
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    root.join("server-settings").join(format!("{name}.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use am_client_script::tabs::{TabRow, TabSection};

    fn tab() -> Tab {
        let row = |id: &str, kind: RowKind, value: u32| TabRow {
            id: id.into(),
            label: id.to_uppercase(),
            description: format!("about {id}"),
            kind,
            value,
        };
        Tab {
            id: "main".into(),
            label: "HUD".into(),
            sections: vec![TabSection {
                title: "Display".into(),
                rows: vec![
                    row(
                        "speed",
                        RowKind::Switch {
                            off: None,
                            on: None,
                        },
                        1,
                    ),
                    row(
                        "lights",
                        RowKind::Switch {
                            off: Some("Dark".into()),
                            on: Some("Bright".into()),
                        },
                        0,
                    ),
                    row("units", RowKind::List(vec!["km/h".into(), "mph".into()]), 1),
                    row("size", RowKind::Slider { min: 1, max: 10 }, 5),
                    row("reset", RowKind::Button, 0),
                ],
            }],
        }
    }

    #[test]
    fn a_resources_tab_is_a_page_of_ours() {
        let p = page("my:hud", &tab(), &words::for_language(0));
        assert_eq!(p.id, "res:my:hud:main");
        assert_eq!(split(&p.id), Some(("my:hud", "main")));
        assert_eq!((p.label.as_str(), p.on), ("HUD", None));
        let rows = &p.sections[0].rows;
        assert_eq!(
            rows[0].kind,
            Kind::Switch {
                off: "Off".into(),
                on: "On".into()
            }
        );
        assert_eq!(
            rows[1].kind,
            Kind::Switch {
                off: "Dark".into(),
                on: "Bright".into()
            }
        );
        assert_eq!(rows[3].kind, Kind::Slider { min: 1, max: 10 });
        assert_eq!(rows[4].kind, Kind::Button);
        assert_eq!(
            rows.iter().map(|r| r.value).collect::<Vec<_>>(),
            [1, 0, 1, 5, 0]
        );
        let pl = page(
            "hud",
            &tab(),
            &words::for_language(am_protocol::joaat("pl")),
        );
        assert_eq!(
            pl.sections[0].rows[0].kind,
            Kind::Switch {
                off: "Wył.".into(),
                on: "Wł.".into()
            }
        );
    }

    #[test]
    fn values_alone_keep_the_shape() {
        let w = words::for_language(0);
        let a = page("hud", &tab(), &w);
        let mut t = tab();
        t.set("size", 9);
        assert_eq!(shape(&a), shape(&page("hud", &t, &w)));
        t.sections[0].rows[0].label = "Speed".into();
        assert_ne!(shape(&a), shape(&page("hud", &t, &w)));
    }

    #[test]
    fn a_stopped_resources_tabs_go_and_no_others() {
        let w = words::for_language(0);
        for r in ["stops", "stops2", "stops:x"] {
            pages::set_page(page(r, &tab(), &w));
        }
        resource_stopped("stops");
        let ids: Vec<String> = pages::with_pages(|ps| {
            ps.iter()
                .map(|p| p.id.clone())
                .filter(|i| i.contains("stops"))
                .collect()
        });
        assert_eq!(ids, ["res:stops2:main", "res:stops:x:main"]);
        resource_stopped("stops2");
        resource_stopped("stops:x");
    }

    #[test]
    fn a_servers_file_is_named_by_its_address() {
        let root = std::path::Path::new("home");
        assert_eq!(
            saved_file(root, "127.0.0.1:30120"),
            root.join("server-settings").join("127.0.0.1_30120.txt")
        );
        assert_eq!(
            saved_file(root, "..\\x/y"),
            root.join("server-settings").join(".._x_y.txt")
        );
    }
}
