//! Who is on the server, for client scripts: names from the session's
//! messages, and who is in this player's scope from the position datagrams
//! (the server sends only the players near enough, in the same routing
//! bucket).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use am_protocol::PlayerId;

/// A player not heard of for this long has left this player's scope.
const SCOPE_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Players {
    me: PlayerId,
    names: BTreeMap<PlayerId, String>,
    /// When each player's position last arrived, and where it was: position,
    /// heading (radians from +y, counter-clockwise).
    seen: HashMap<PlayerId, (Instant, [f32; 3], f32)>,
    /// Their health as their games said.
    vitals: HashMap<PlayerId, am_protocol::Vitals>,
}

static PLAYERS: Mutex<Option<Players>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Players) -> T) -> T {
    let mut g = PLAYERS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Players::default))
}

/// A new session: this player and everyone already there.
pub fn reset(me: PlayerId, others: impl IntoIterator<Item = (PlayerId, String)>) {
    with(|p| {
        *p = Players {
            me,
            names: others.into_iter().collect(),
            seen: HashMap::new(),
            vitals: HashMap::new(),
        }
    });
}

pub fn joined(id: PlayerId, name: String) {
    with(|p| p.names.insert(id, name));
}

pub fn left(id: PlayerId) {
    with(|p| {
        p.names.remove(&id);
        p.seen.remove(&id);
        p.vitals.remove(&id);
    });
}

/// Another player's health changed.
pub fn vitals_changed(id: PlayerId, v: am_protocol::Vitals) {
    with(|p| {
        if p.names.contains_key(&id) {
            p.vitals.insert(id, v);
        }
    });
}

/// Other players' health, as far as their games said.
pub fn vitals() -> Vec<(PlayerId, am_protocol::Vitals)> {
    with(|p| {
        let mut out: Vec<_> = p.vitals.iter().map(|(id, v)| (*id, *v)).collect();
        out.sort_by_key(|(id, _)| *id);
        out
    })
}

pub fn name(id: PlayerId) -> Option<String> {
    with(|p| p.names.get(&id).cloned())
}

/// Players whose positions just arrived: id, position, heading (radians
/// from +y, counter-clockwise).
pub fn seen(players: impl IntoIterator<Item = (PlayerId, [f32; 3], f32)>) {
    let now = Instant::now();
    with(|p| {
        for (id, pos, heading) in players {
            if p.names.contains_key(&id) {
                p.seen.insert(id, (now, pos, heading));
            }
        }
    });
}

/// The other players in this player's scope: id, position, heading.
pub fn places(now: Instant) -> Vec<(PlayerId, [f32; 3], f32)> {
    with(|p| {
        let mut out: Vec<_> = p
            .seen
            .iter()
            .filter(|(id, (t, _, _))| {
                **id != p.me && now.saturating_duration_since(*t) <= SCOPE_GRACE
            })
            .map(|(id, (_, pos, h))| (*id, *pos, *h))
            .collect();
        out.sort_by_key(|o| o.0);
        out
    })
}

/// This player first, then the players in its scope, by id.
pub fn active(now: Instant) -> Vec<(PlayerId, String)> {
    with(|p| {
        p.seen
            .retain(|_, (t, _, _)| now.saturating_duration_since(*t) <= SCOPE_GRACE);
        let mut out = Vec::new();
        if let Some(n) = p.names.get(&p.me) {
            out.push((p.me, n.clone()));
        }
        out.extend(
            p.names
                .iter()
                .filter(|(id, _)| **id != p.me && p.seen.contains_key(id))
                .map(|(id, n)| (*id, n.clone())),
        );
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_comes_from_recent_positions() {
        reset(2, [(1, "Ann".into()), (2, "Me".into())]);
        joined(5, "Bob".into());
        let now = Instant::now();
        assert_eq!(active(now), [(2, "Me".into())]);
        seen([1, 2, 5, 9].map(|id| (id, [id as f32, 0.0, 0.0], 0.5)));
        assert_eq!(
            active(Instant::now()),
            [(2, "Me".into()), (1, "Ann".into()), (5, "Bob".into())]
        );
        // Others only, known players only.
        assert_eq!(
            places(Instant::now()),
            [(1, [1.0, 0.0, 0.0], 0.5), (5, [5.0, 0.0, 0.0], 0.5)]
        );
        assert!(places(now + SCOPE_GRACE * 3).is_empty());
        left(1);
        assert_eq!(active(Instant::now()).len(), 2);
        assert_eq!(name(5).as_deref(), Some("Bob"));
        // Not heard of for a while: out of scope, still named.
        assert_eq!(active(now + SCOPE_GRACE * 3), [(2, "Me".into())]);
        assert_eq!(name(5).as_deref(), Some("Bob"));
    }
}
