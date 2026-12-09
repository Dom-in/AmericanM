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
    seen: HashMap<PlayerId, Instant>,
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
    });
}

pub fn name(id: PlayerId) -> Option<String> {
    with(|p| p.names.get(&id).cloned())
}

/// Players whose positions just arrived.
pub fn seen(ids: impl IntoIterator<Item = PlayerId>) {
    let now = Instant::now();
    with(|p| {
        for id in ids {
            if p.names.contains_key(&id) {
                p.seen.insert(id, now);
            }
        }
    });
}

/// This player first, then the players in its scope, by id.
pub fn active(now: Instant) -> Vec<(PlayerId, String)> {
    with(|p| {
        p.seen
            .retain(|_, t| now.saturating_duration_since(*t) <= SCOPE_GRACE);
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
        seen([1, 5, 9]);
        assert_eq!(
            active(Instant::now()),
            [(2, "Me".into()), (1, "Ann".into()), (5, "Bob".into())]
        );
        left(1);
        assert_eq!(active(Instant::now()).len(), 2);
        assert_eq!(name(5).as_deref(), Some("Bob"));
        // Not heard of for a while: out of scope, still named.
        assert_eq!(active(now + SCOPE_GRACE * 3), [(2, "Me".into())]);
        assert_eq!(name(5).as_deref(), Some("Bob"));
    }
}
