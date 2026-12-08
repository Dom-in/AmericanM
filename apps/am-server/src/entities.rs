//! Networked entities (vehicles, peds, objects): the server's registry,
//! who simulates each one, and which players see which.
//!
//! * Every entity has a server id, a kind, a model, its last state and an
//!   owner: the client that simulates it and sends its state. The server
//!   takes state only from the owner and passes it on.
//! * When the owner leaves, goes out of range or into another routing
//!   bucket, the nearest player in range in the entity's bucket takes over.
//!   With nobody there the entity is orphaned: deleted or kept without an
//!   owner, per its [`Orphan`] mode. A kept one gets an owner again as soon
//!   as a player comes in range.
//! * A player sees (has in scope) the entities within the focus radius in
//!   its own routing bucket. [`Scope`] turns each step's set into what
//!   entered and what left, for create and remove messages.
//!
//! Platform-free and without I/O; the simulation loop drives it.

use std::collections::{BTreeMap, HashSet};

use am_protocol::{EntityId, EntityInfo, EntityKind, EntityState, PlayerId};

/// OneSync's default focus radius, in metres.
pub const FOCUS_RADIUS: f32 = 424.0;
/// Most entities at once (ids 1..=MAX; 0 is never used).
pub const MAX: usize = 8192;

/// What happens to an entity nobody can own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orphan {
    /// Deleted (what a player's own vehicle wants when they leave).
    Delete,
    /// Kept where it is until someone comes in range (script-made ones).
    Keep,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub kind: EntityKind,
    pub model: u32,
    pub state: EntityState,
    pub owner: Option<PlayerId>,
    pub bucket: u32,
    pub orphan: Orphan,
}

/// A player, as ownership and scope see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewer {
    pub id: PlayerId,
    pub pos: [f32; 3],
    pub bucket: u32,
}

/// What changed for clients after a registry operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Owner(EntityId, Option<PlayerId>),
    Removed(EntityId),
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

#[derive(Debug, Default)]
pub struct Registry {
    entities: BTreeMap<EntityId, Entity>,
    /// Where the search for a free id starts (ids are not reused at once).
    next: EntityId,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    pub fn get(&self, id: EntityId) -> Option<&Entity> {
        self.entities.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &Entity)> {
        self.entities.iter().map(|(id, e)| (*id, e))
    }

    /// What a client needs to make it.
    pub fn info(&self, id: EntityId) -> Option<EntityInfo> {
        self.entities.get(&id).map(|e| EntityInfo {
            id,
            kind: e.kind,
            model: e.model,
            state: e.state,
            owner: e.owner,
        })
    }

    /// Adds an entity; `None` when the registry is full.
    pub fn create(&mut self, e: Entity) -> Option<EntityId> {
        if self.entities.len() >= MAX {
            return None;
        }
        let max = MAX as EntityId;
        let mut id = self.next;
        loop {
            id = if id >= max { 1 } else { id + 1 };
            if !self.entities.contains_key(&id) {
                break;
            }
        }
        self.next = id;
        self.entities.insert(id, e);
        Some(id)
    }

    pub fn remove(&mut self, id: EntityId) -> Option<Entity> {
        self.entities.remove(&id)
    }

    /// Takes a state from `from`: only the owner's, newer than the last,
    /// plausible. Whether it was taken.
    pub fn update(&mut self, id: EntityId, from: PlayerId, s: EntityState) -> bool {
        match self.entities.get_mut(&id) {
            Some(e) if e.owner == Some(from) && s.seq > e.state.seq && s.plausible() => {
                e.state = s;
                true
            }
            _ => false,
        }
    }

    /// Moves an entity to another routing bucket (its owner is checked at
    /// the next [`Registry::rebalance`]).
    pub fn set_bucket(&mut self, id: EntityId, bucket: u32) -> bool {
        self.entities
            .get_mut(&id)
            .map(|e| e.bucket = bucket)
            .is_some()
    }

    /// The nearest of `viewers` that may own `e`, within `radius`.
    fn nearest(e: &Entity, viewers: &[Viewer], radius: f32) -> Option<PlayerId> {
        viewers
            .iter()
            .filter(|v| v.bucket == e.bucket)
            .map(|v| (dist2(v.pos, e.state.pos), v.id))
            .filter(|(d, _)| *d <= radius * radius)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    /// Gives every entity a fitting owner: one that left (not in
    /// `viewers`), is out of `radius` or in another bucket hands over to the
    /// nearest that fits; an entity nobody can own is orphaned. Ownerless
    /// kept entities get the nearest player that comes in range.
    pub fn rebalance(&mut self, viewers: &[Viewer], radius: f32) -> Vec<Change> {
        let mut changes = Vec::new();
        let mut gone = Vec::new();
        for (id, e) in &mut self.entities {
            let fits = e.owner.is_some_and(|o| {
                viewers.iter().any(|v| {
                    v.id == o
                        && v.bucket == e.bucket
                        && dist2(v.pos, e.state.pos) <= radius * radius
                })
            });
            if fits {
                continue;
            }
            match Self::nearest(e, viewers, radius) {
                Some(n) => {
                    e.owner = Some(n);
                    changes.push(Change::Owner(*id, Some(n)));
                }
                None if e.owner.is_none() => {}
                None => match e.orphan {
                    Orphan::Delete => gone.push(*id),
                    Orphan::Keep => {
                        e.owner = None;
                        changes.push(Change::Owner(*id, None));
                    }
                },
            }
        }
        for id in gone {
            self.entities.remove(&id);
            changes.push(Change::Removed(id));
        }
        changes
    }

    /// The entities `v` sees: in its bucket, within `radius`.
    pub fn in_scope(&self, v: &Viewer, radius: f32) -> HashSet<EntityId> {
        self.entities
            .iter()
            .filter(|(_, e)| e.bucket == v.bucket && dist2(v.pos, e.state.pos) <= radius * radius)
            .map(|(id, _)| *id)
            .collect()
    }
}

/// What one player has been told exists.
#[derive(Debug, Default)]
pub struct Scope {
    known: HashSet<EntityId>,
}

impl Scope {
    /// The step's scope against what the player knows: (entered, left),
    /// each sorted. The player now knows `now`.
    pub fn diff(&mut self, now: HashSet<EntityId>) -> (Vec<EntityId>, Vec<EntityId>) {
        let mut entered: Vec<EntityId> = now.difference(&self.known).copied().collect();
        let mut left: Vec<EntityId> = self.known.difference(&now).copied().collect();
        entered.sort_unstable();
        left.sort_unstable();
        self.known = now;
        (entered, left)
    }

    /// Forgets an entity that was deleted (the player was told).
    pub fn forget(&mut self, id: EntityId) {
        self.known.remove(&id);
    }

    pub fn knows(&self, id: EntityId) -> bool {
        self.known.contains(&id)
    }

    /// The entities the player knows, in no order.
    pub fn known(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.known.iter().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }
}

/// The registry and players' routing buckets, shared by the simulation
/// and the scripts it runs (on the same thread; the lock is never held
/// across a script call).
#[derive(Debug, Default)]
pub struct Hub {
    pub registry: Registry,
    /// Every player's bucket (0 unless a script moved them).
    pub buckets: std::collections::HashMap<PlayerId, u32>,
}

impl Hub {
    pub fn joined(&mut self, p: PlayerId) {
        self.buckets.insert(p, 0);
    }

    pub fn left(&mut self, p: PlayerId) {
        self.buckets.remove(&p);
    }

    pub fn bucket(&self, p: PlayerId) -> u32 {
        self.buckets.get(&p).copied().unwrap_or(0)
    }
}

pub type SharedHub = std::sync::Arc<std::sync::Mutex<Hub>>;

/// What scripts reach: [`am_script_lua::EntityHost`] over the hub.
pub struct Host(pub SharedHub);

impl Host {
    fn hub(&self) -> std::sync::MutexGuard<'_, Hub> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl am_script_lua::EntityHost for Host {
    fn create(
        &self,
        kind: EntityKind,
        model: u32,
        pos: [f32; 3],
        heading: f32,
    ) -> Option<EntityId> {
        let state = EntityState {
            seq: 0,
            pos,
            vel: [0.0; 3],
            rot: [0.0, 0.0, heading],
        };
        if !state.plausible() {
            return None;
        }
        self.hub().registry.create(Entity {
            kind,
            model,
            state,
            owner: None,
            bucket: 0,
            orphan: Orphan::Keep,
        })
    }

    fn delete(&self, id: EntityId) -> bool {
        self.hub().registry.remove(id).is_some()
    }

    fn get(&self, id: EntityId) -> Option<(EntityKind, u32, EntityState, Option<PlayerId>)> {
        self.hub()
            .registry
            .get(id)
            .map(|e| (e.kind, e.model, e.state, e.owner))
    }

    fn all(&self, kind: Option<EntityKind>) -> Vec<EntityId> {
        self.hub()
            .registry
            .iter()
            .filter(|(_, e)| kind.is_none_or(|k| e.kind == k))
            .map(|(id, _)| id)
            .collect()
    }

    fn entity_bucket(&self, id: EntityId) -> Option<u32> {
        self.hub().registry.get(id).map(|e| e.bucket)
    }

    fn set_entity_bucket(&self, id: EntityId, bucket: u32) -> bool {
        self.hub().registry.set_bucket(id, bucket)
    }

    fn player_bucket(&self, player: PlayerId) -> Option<u32> {
        self.hub().buckets.get(&player).copied()
    }

    fn set_player_bucket(&self, player: PlayerId, bucket: u32) -> bool {
        match self.hub().buckets.get_mut(&player) {
            Some(b) => {
                *b = bucket;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car(pos: [f32; 3], owner: Option<PlayerId>, orphan: Orphan) -> Entity {
        Entity {
            kind: EntityKind::Vehicle,
            model: 0x1234,
            state: EntityState {
                pos,
                ..Default::default()
            },
            owner,
            bucket: 0,
            orphan,
        }
    }

    fn at(id: PlayerId, x: f32) -> Viewer {
        Viewer {
            id,
            pos: [x, 0.0, 0.0],
            bucket: 0,
        }
    }

    #[test]
    fn ids_are_not_reused_at_once() {
        let mut r = Registry::new();
        let a = r.create(car([0.0; 3], None, Orphan::Keep)).unwrap();
        let b = r.create(car([0.0; 3], None, Orphan::Keep)).unwrap();
        assert_eq!((a, b), (1, 2));
        r.remove(a);
        assert_eq!(r.create(car([0.0; 3], None, Orphan::Keep)), Some(3));
    }

    #[test]
    fn ids_wrap_and_the_registry_fills_up() {
        let mut r = Registry::new();
        for _ in 0..MAX {
            assert!(r.create(car([0.0; 3], None, Orphan::Keep)).is_some());
        }
        assert_eq!(r.create(car([0.0; 3], None, Orphan::Keep)), None);
        r.remove(5);
        assert_eq!(r.create(car([0.0; 3], None, Orphan::Keep)), Some(5));
    }

    #[test]
    fn only_the_owner_sends_newer_plausible_state() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        let s = |seq, x: f32| EntityState {
            seq,
            pos: [x, 0.0, 0.0],
            ..Default::default()
        };
        assert!(!r.update(id, 2, s(1, 5.0)), "not the owner");
        assert!(r.update(id, 1, s(2, 5.0)));
        assert!(!r.update(id, 1, s(2, 6.0)), "not newer");
        assert!(!r.update(id, 1, s(3, f32::NAN)), "not plausible");
        assert!(!r.update(id, 1, s(3, 1e9)), "outside the world");
        assert_eq!(r.get(id).unwrap().state.pos[0], 5.0);
    }

    #[test]
    fn a_leaving_owner_hands_over_to_the_nearest_in_range() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Delete)).unwrap();
        // Owner 1 left; 2 at 100 m, 3 at 50 m, 4 too far.
        let v = [at(2, 100.0), at(3, -50.0), at(4, 1000.0)];
        assert_eq!(
            r.rebalance(&v, FOCUS_RADIUS),
            vec![Change::Owner(id, Some(3))]
        );
        // Nothing more to do while 3 stays.
        assert!(r.rebalance(&v, FOCUS_RADIUS).is_empty());
    }

    #[test]
    fn an_owner_out_of_range_hands_over() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        let v = [at(1, 500.0), at(2, 10.0)];
        assert_eq!(
            r.rebalance(&v, FOCUS_RADIUS),
            vec![Change::Owner(id, Some(2))]
        );
    }

    #[test]
    fn orphans_are_deleted_or_kept_per_mode_and_kept_ones_get_an_owner_back() {
        let mut r = Registry::new();
        let del = r.create(car([0.0; 3], Some(1), Orphan::Delete)).unwrap();
        let keep = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        let changes = r.rebalance(&[at(2, 2000.0)], FOCUS_RADIUS);
        assert_eq!(
            changes,
            vec![Change::Owner(keep, None), Change::Removed(del)]
        );
        assert!(r.get(del).is_none());
        assert_eq!(r.get(keep).unwrap().owner, None);
        // Nobody near: nothing changes.
        assert!(r.rebalance(&[at(2, 2000.0)], FOCUS_RADIUS).is_empty());
        // Someone comes in range: they own it.
        assert_eq!(
            r.rebalance(&[at(2, 20.0)], FOCUS_RADIUS),
            vec![Change::Owner(keep, Some(2))]
        );
    }

    #[test]
    fn buckets_keep_players_and_entities_apart() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        let mut other = at(2, 5.0);
        other.bucket = 7;
        assert!(r.in_scope(&other, FOCUS_RADIUS).is_empty());
        // Owner 1 moved to bucket 7 too: it may not own a bucket-0 entity.
        let mut owner = at(1, 0.0);
        owner.bucket = 7;
        assert_eq!(
            r.rebalance(&[owner, other], FOCUS_RADIUS),
            vec![Change::Owner(id, None)]
        );
        // The entity follows them into bucket 7.
        r.set_bucket(id, 7);
        assert!(r.in_scope(&other, FOCUS_RADIUS).contains(&id));
        assert_eq!(
            r.rebalance(&[owner, other], FOCUS_RADIUS),
            vec![Change::Owner(id, Some(1))]
        );
    }

    #[test]
    fn scope_reports_what_entered_and_left() {
        let mut r = Registry::new();
        let near = r.create(car([10.0, 0.0, 0.0], None, Orphan::Keep)).unwrap();
        let far = r
            .create(car([1000.0, 0.0, 0.0], None, Orphan::Keep))
            .unwrap();
        let mut s = Scope::default();
        let me = at(9, 0.0);
        assert_eq!(s.diff(r.in_scope(&me, FOCUS_RADIUS)), (vec![near], vec![]));
        assert_eq!(s.diff(r.in_scope(&me, FOCUS_RADIUS)), (vec![], vec![]));
        let moved = at(9, 900.0);
        assert_eq!(
            s.diff(r.in_scope(&moved, FOCUS_RADIUS)),
            (vec![far], vec![near])
        );
        assert!(s.knows(far) && !s.knows(near));
    }
}
