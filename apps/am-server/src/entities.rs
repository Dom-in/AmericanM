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
//! * A player sees (has in scope) the entities within range in its own
//!   routing bucket. The range is the focus radius unless the entity has
//!   its own. [`Scope`] turns each step's set into what entered and what
//!   left, for create and remove messages.
//!
//! Platform-free and without I/O; the simulation loop drives it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use am_protocol::{EntityId, EntityInfo, EntityKind, EntityState, PlayerId};

/// OneSync's default focus radius, in metres.
pub const FOCUS_RADIUS: f32 = 424.0;
/// Most entities at once (ids 1..=MAX; 0 is never used).
pub const MAX: usize = 8192;
/// Entities one player's game may register at once (its cars).
pub const CLIENT_MAX: usize = 8;

/// What happens to an entity when it loses its owner. The numbers are
/// FiveM's `SetEntityOrphanMode` ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orphan {
    /// 0: deleted when its owner is gone and nobody else can take over.
    Delete,
    /// 1: deleted when its owner leaves the server; otherwise kept.
    DeleteOnDisconnect,
    /// 2: kept where it is until someone comes in range (the default for
    /// script-made ones).
    Keep,
}

impl Orphan {
    pub fn from_mode(mode: i64) -> Option<Self> {
        match mode {
            0 => Some(Self::Delete),
            1 => Some(Self::DeleteOnDisconnect),
            2 => Some(Self::Keep),
            _ => None,
        }
    }

    pub fn mode(self) -> u8 {
        match self {
            Self::Delete => 0,
            Self::DeleteOnDisconnect => 1,
            Self::Keep => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub kind: EntityKind,
    pub model: u32,
    pub state: EntityState,
    pub owner: Option<PlayerId>,
    pub bucket: u32,
    pub orphan: Orphan,
    /// Its own scope and ownership range, in metres (`None`: the default).
    pub radius: Option<f32>,
    /// The player whose game made it (`None`: a server script).
    pub creator: Option<PlayerId>,
    /// The resource whose script made it: deleted when that resource stops.
    pub resource: Option<String>,
}

impl Entity {
    /// Whether `v` may see it (and so own it): same bucket, in range.
    fn reaches(&self, v: &Viewer, default_radius: f32) -> bool {
        let r = self.radius.unwrap_or(default_radius);
        v.bucket == self.bucket && dist2(v.pos, self.state.pos) <= r * r
    }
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
    Owner {
        id: EntityId,
        owner: Option<PlayerId>,
        old: Option<PlayerId>,
    },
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

    /// Deletes the entities a resource's scripts made (it stopped).
    pub fn remove_resource(&mut self, resource: &str) -> Vec<EntityId> {
        let ids: Vec<EntityId> = self
            .entities
            .iter()
            .filter(|(_, e)| e.resource.as_deref() == Some(resource))
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            self.entities.remove(id);
        }
        ids
    }

    /// Registers an entity `player`'s game made (its car): the player owns
    /// it, in its bucket; it goes when the player leaves. Only vehicles,
    /// with a plausible state, at most [`CLIENT_MAX`] per player.
    pub fn create_for(
        &mut self,
        player: PlayerId,
        bucket: u32,
        kind: EntityKind,
        model: u32,
        state: EntityState,
    ) -> Option<EntityId> {
        if kind != EntityKind::Vehicle || !state.plausible() {
            return None;
        }
        let made = self
            .entities
            .values()
            .filter(|e| e.creator == Some(player))
            .count();
        if made >= CLIENT_MAX {
            return None;
        }
        self.create(Entity {
            kind,
            model,
            state: EntityState { seq: 0, ..state },
            owner: Some(player),
            bucket,
            orphan: Orphan::DeleteOnDisconnect,
            radius: None,
            creator: Some(player),
            resource: None,
        })
    }

    /// `player` deletes an entity its game made, while it owns it.
    pub fn delete_by(&mut self, id: EntityId, player: PlayerId) -> bool {
        let mine = self
            .entities
            .get(&id)
            .is_some_and(|e| e.creator == Some(player) && e.owner == Some(player));
        mine && self.entities.remove(&id).is_some()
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

    /// Puts an entity at `pos`, standing still (a server script's
    /// `SetEntityCoords`). A car a player simulates is theirs to move: that
    /// player is returned, to be told; everything else changes here, and its
    /// state counts up so every client moves its copy. `None`: no such entity.
    pub fn move_to(&mut self, id: EntityId, pos: [f32; 3]) -> Option<Option<PlayerId>> {
        let e = self.entities.get_mut(&id)?;
        e.state.pos = pos;
        e.state.vel = [0.0; 3];
        if e.kind == EntityKind::Vehicle
            && let Some(owner) = e.owner
        {
            return Some(Some(owner));
        }
        e.state.seq = e.state.seq.wrapping_add(1);
        Some(None)
    }

    /// Turns an entity to `rot` (pitch, roll, yaw in degrees), as
    /// [`Registry::move_to`] moves it: clients see a new state, except for
    /// a car a player simulates, whose owner's next state decides (its
    /// owner is returned).
    pub fn rotate_to(&mut self, id: EntityId, rot: [f32; 3]) -> Option<Option<PlayerId>> {
        let e = self.entities.get_mut(&id)?;
        e.state.rot = rot;
        if e.kind == EntityKind::Vehicle
            && let Some(owner) = e.owner
        {
            return Some(Some(owner));
        }
        e.state.seq = e.state.seq.wrapping_add(1);
        Some(None)
    }

    /// Moves an entity to another routing bucket (its owner is checked at
    /// the next [`Registry::rebalance`]).
    pub fn set_bucket(&mut self, id: EntityId, bucket: u32) -> bool {
        self.entities
            .get_mut(&id)
            .map(|e| e.bucket = bucket)
            .is_some()
    }

    pub fn set_orphan(&mut self, id: EntityId, orphan: Orphan) -> bool {
        self.entities
            .get_mut(&id)
            .map(|e| e.orphan = orphan)
            .is_some()
    }

    /// Gives an entity its own scope and ownership range (`None`: back to
    /// the default). Checked at the next step.
    pub fn set_radius(&mut self, id: EntityId, radius: Option<f32>) -> bool {
        self.entities
            .get_mut(&id)
            .map(|e| e.radius = radius)
            .is_some()
    }

    /// Deletes the entities `player` owned that go with their owner
    /// ([`Orphan::DeleteOnDisconnect`]); the player left the server. Its
    /// other entities hand over at the next [`Registry::rebalance`].
    pub fn owner_left(&mut self, player: PlayerId) -> Vec<EntityId> {
        let gone: Vec<EntityId> = self
            .entities
            .iter()
            .filter(|(_, e)| e.owner == Some(player) && e.orphan == Orphan::DeleteOnDisconnect)
            .map(|(id, _)| *id)
            .collect();
        for id in &gone {
            self.entities.remove(id);
        }
        gone
    }

    /// The nearest of `viewers` that may own `e`.
    fn nearest(e: &Entity, viewers: &[Viewer], radius: f32) -> Option<PlayerId> {
        viewers
            .iter()
            .filter(|v| e.reaches(v, radius))
            .map(|v| (dist2(v.pos, e.state.pos), v.id))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    /// Gives every entity a fitting owner: one that left (not in
    /// `viewers`), is out of range (the entity's own radius, or `radius`)
    /// or in another bucket hands over to the nearest that fits; an entity
    /// nobody can own is orphaned. Ownerless kept entities get the nearest
    /// player that comes in range. A new owner counts its state's `seq`
    /// from 0.
    pub fn rebalance(&mut self, viewers: &[Viewer], radius: f32) -> Vec<Change> {
        let mut changes = Vec::new();
        let mut gone = Vec::new();
        for (id, e) in &mut self.entities {
            let fits = e
                .owner
                .is_some_and(|o| viewers.iter().any(|v| v.id == o && e.reaches(v, radius)));
            if fits {
                continue;
            }
            let old = e.owner;
            match Self::nearest(e, viewers, radius) {
                Some(n) => {
                    e.owner = Some(n);
                    e.state.seq = 0;
                    changes.push(Change::Owner {
                        id: *id,
                        owner: Some(n),
                        old,
                    });
                }
                None if old.is_none() => {}
                None => match e.orphan {
                    Orphan::Delete => gone.push(*id),
                    Orphan::DeleteOnDisconnect | Orphan::Keep => {
                        e.owner = None;
                        e.state.seq = 0;
                        changes.push(Change::Owner {
                            id: *id,
                            owner: None,
                            old,
                        });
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

    /// The entities `v` sees: in its bucket, within the entity's own
    /// radius or `radius`.
    pub fn in_scope(&self, v: &Viewer, radius: f32) -> HashSet<EntityId> {
        self.entities
            .iter()
            .filter(|(_, e)| e.reaches(v, radius))
            .map(|(id, _)| *id)
            .collect()
    }
}

/// Most time between two states of an entity that stands still, to one
/// player.
pub const HEARTBEAT: Duration = Duration::from_secs(1);
/// Ticks in a row an entity's state is sent again after it stopped
/// changing, in case a datagram is lost.
pub const REST_REPEATS: u8 = 3;

/// The last state of an entity sent to one player.
#[derive(Debug)]
struct Sent {
    state: EntityState,
    owner: Option<PlayerId>,
    at: Instant,
    /// Sends still due although nothing changed.
    repeats: u8,
}

/// Whether two states show the same place and motion: within 1 cm, 1 cm/s
/// and 0.1 degrees. The sequence number does not count: owners count up
/// while their car is parked.
fn same_motion(a: &EntityState, b: &EntityState) -> bool {
    let near = |x: [f32; 3], y: [f32; 3], d: f32| x.iter().zip(y).all(|(x, y)| (x - y).abs() <= d);
    near(a.pos, b.pos, 0.01) && near(a.vel, b.vel, 0.01) && near(a.rot, b.rot, 0.1)
}

/// What one player has been told exists, and the entity states it was
/// last sent.
#[derive(Debug, Default)]
pub struct Scope {
    known: HashSet<EntityId>,
    sent: HashMap<EntityId, Sent>,
}

impl Scope {
    /// The step's scope against what the player knows: (entered, left),
    /// each sorted. The player now knows `now`.
    pub fn diff(&mut self, now: HashSet<EntityId>) -> (Vec<EntityId>, Vec<EntityId>) {
        let mut entered: Vec<EntityId> = now.difference(&self.known).copied().collect();
        let mut left: Vec<EntityId> = self.known.difference(&now).copied().collect();
        entered.sort_unstable();
        left.sort_unstable();
        for id in entered.iter().chain(&left) {
            self.sent.remove(id);
        }
        self.known = now;
        (entered, left)
    }

    /// Forgets an entity that was deleted (the player was told).
    pub fn forget(&mut self, id: EntityId) {
        self.known.remove(&id);
        self.sent.remove(&id);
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

    /// Whether `state` of entity `id` should go to the player now: when it
    /// moved or changed owner since the last one sent, for
    /// [`REST_REPEATS`] ticks after, and at least every [`HEARTBEAT`].
    /// Records the send.
    pub fn due(
        &mut self,
        id: EntityId,
        state: EntityState,
        owner: Option<PlayerId>,
        now: Instant,
    ) -> bool {
        let fresh = Sent {
            state,
            owner,
            at: now,
            repeats: REST_REPEATS,
        };
        match self.sent.get_mut(&id) {
            Some(s) if s.owner == owner && same_motion(&s.state, &state) => {
                if s.repeats == 0 && now.duration_since(s.at) < HEARTBEAT {
                    return false;
                }
                s.repeats = s.repeats.saturating_sub(1);
                s.at = now;
                s.state = state;
                true
            }
            Some(s) => {
                *s = fresh;
                true
            }
            None => {
                self.sent.insert(id, fresh);
                true
            }
        }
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
    /// Cars scripts moved that players simulate: the player to tell, the
    /// car and where.
    pub moves: Vec<(PlayerId, EntityId, [f32; 3])>,
}

impl Hub {
    pub fn joined(&mut self, p: PlayerId) {
        self.buckets.insert(p, 0);
    }

    /// A player left: forgets its bucket and deletes the entities that go
    /// with it (see [`Registry::owner_left`]).
    pub fn left(&mut self, p: PlayerId) -> Vec<EntityId> {
        self.buckets.remove(&p);
        self.registry.owner_left(p)
    }

    pub fn bucket(&self, p: PlayerId) -> u32 {
        self.buckets.get(&p).copied().unwrap_or(0)
    }
}

pub type SharedHub = std::sync::Arc<std::sync::Mutex<Hub>>;

/// What one resource's scripts reach: [`am_script_lua::EntityHost`] over
/// the hub. Entities it creates are marked as the resource's.
pub struct Host {
    pub hub: SharedHub,
    pub resource: String,
}

impl Host {
    fn hub(&self) -> std::sync::MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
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
            radius: None,
            creator: None,
            resource: Some(self.resource.clone()),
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

    fn set_coords(&self, id: EntityId, pos: [f32; 3]) -> bool {
        let mut hub = self.hub();
        match hub.registry.move_to(id, pos) {
            Some(Some(owner)) => {
                hub.moves.push((owner, id, pos));
                true
            }
            Some(None) => true,
            None => false,
        }
    }

    fn set_rotation(&self, id: EntityId, rot: [f32; 3]) -> bool {
        self.hub().registry.rotate_to(id, rot).is_some()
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

    fn orphan_mode(&self, id: EntityId) -> Option<u8> {
        self.hub().registry.get(id).map(|e| e.orphan.mode())
    }

    fn set_orphan_mode(&self, id: EntityId, mode: u8) -> bool {
        Orphan::from_mode(i64::from(mode)).is_some_and(|o| self.hub().registry.set_orphan(id, o))
    }

    fn set_culling_radius(&self, id: EntityId, radius: Option<f32>) -> bool {
        self.hub().registry.set_radius(id, radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many of `ticks` 50 ms ticks send entity 1, standing at `pos(t)`.
    fn sends(scope: &mut Scope, start: Instant, ticks: u32, pos: impl Fn(u32) -> f32) -> u32 {
        (0..ticks)
            .filter(|&t| {
                let state = EntityState {
                    seq: t,
                    pos: [pos(t), 0.0, 0.0],
                    ..Default::default()
                };
                let now = start + Duration::from_millis(50) * t;
                scope.due(1, state, Some(1), now)
            })
            .count() as u32
    }

    #[test]
    fn still_entities_go_at_a_heartbeat() {
        let mut scope = Scope::default();
        let start = Instant::now();
        // 10 s standing still, seq counting up: the first state, 3 repeats,
        // then one a second.
        assert_eq!(sends(&mut scope, start, 200, |_| 5.0), 1 + 3 + 9);
    }

    #[test]
    fn moving_entities_go_every_tick() {
        let mut scope = Scope::default();
        let start = Instant::now();
        assert_eq!(sends(&mut scope, start, 40, |t| t as f32 * 0.1), 40);
    }

    #[test]
    fn a_new_owner_or_a_new_scope_sends_at_once() {
        let mut scope = Scope::default();
        let start = Instant::now();
        let s = EntityState::default();
        sends(&mut scope, start, 10, |_| 0.0);
        let later = start + Duration::from_millis(500);
        assert!(!scope.due(1, s, Some(1), later));
        assert!(scope.due(1, s, Some(2), later));
        scope.diff(HashSet::from([1]));
        scope.forget(1);
        assert!(scope.due(1, s, Some(2), later));
    }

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
            radius: None,
            creator: None,
            resource: None,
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

    fn own(id: EntityId, owner: Option<PlayerId>, old: Option<PlayerId>) -> Change {
        Change::Owner { id, owner, old }
    }

    #[test]
    fn a_leaving_owner_hands_over_to_the_nearest_in_range() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Delete)).unwrap();
        // Owner 1 left; 2 at 100 m, 3 at 50 m, 4 too far.
        let v = [at(2, 100.0), at(3, -50.0), at(4, 1000.0)];
        assert_eq!(
            r.rebalance(&v, FOCUS_RADIUS),
            vec![own(id, Some(3), Some(1))]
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
            vec![own(id, Some(2), Some(1))]
        );
    }

    #[test]
    fn the_focus_radius_is_inclusive_and_ties_go_to_the_lower_id() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        // Exactly 424 m away: still fits.
        assert!(r.rebalance(&[at(1, 424.0)], FOCUS_RADIUS).is_empty());
        // Half a metre more: 5 and 3 are both 10 m away; 3 wins.
        let v = [at(1, 424.5), at(5, 10.0), at(3, -10.0)];
        assert_eq!(
            r.rebalance(&v, FOCUS_RADIUS),
            vec![own(id, Some(3), Some(1))]
        );
    }

    #[test]
    fn an_owner_changing_bucket_hands_over_to_a_player_still_there() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Delete)).unwrap();
        let mut owner = at(1, 0.0);
        owner.bucket = 3;
        // 2 is further away but in the entity's bucket.
        assert_eq!(
            r.rebalance(&[owner, at(2, 300.0)], FOCUS_RADIUS),
            vec![own(id, Some(2), Some(1))]
        );
    }

    #[test]
    fn a_new_owner_counts_state_from_zero() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        let s = |seq| EntityState {
            seq,
            ..Default::default()
        };
        assert!(r.update(id, 1, s(500)));
        r.rebalance(&[at(2, 5.0)], FOCUS_RADIUS);
        assert_eq!(r.get(id).unwrap().owner, Some(2));
        assert!(r.update(id, 2, s(1)), "the new owner's first update");
        assert!(!r.update(id, 1, s(501)), "the old owner is ignored");
    }

    #[test]
    fn a_stopped_resource_takes_its_entities_along() {
        let mut r = Registry::new();
        let made_by = |resource: Option<&str>| Entity {
            resource: resource.map(str::to_owned),
            ..car([0.0; 3], None, Orphan::Keep)
        };
        let a = r.create(made_by(Some("cars"))).unwrap();
        let b = r.create(made_by(Some("peds"))).unwrap();
        let c = r.create(made_by(Some("cars"))).unwrap();
        let players = r.create(made_by(None)).unwrap();
        let mut gone = r.remove_resource("cars");
        gone.sort_unstable();
        assert_eq!(gone, [a, c]);
        assert!(r.get(b).is_some() && r.get(players).is_some());
        assert!(r.remove_resource("cars").is_empty());
    }
    #[test]
    fn scripts_move_entities_and_owned_cars_through_their_owner() {
        let mut r = Registry::new();
        let free = r.create(car([0.0; 3], None, Orphan::Keep)).unwrap();
        let driven = r.create(car([0.0; 3], Some(4), Orphan::Keep)).unwrap();
        let ped = r
            .create(Entity {
                kind: EntityKind::Ped,
                ..car([0.0; 3], Some(4), Orphan::Keep)
            })
            .unwrap();
        let to = [10.0, 20.0, 30.0];
        // Nobody simulates it: moved here, and clients see a new state.
        assert_eq!(r.move_to(free, to), Some(None));
        assert_eq!(r.get(free).unwrap().state.pos, to);
        assert_eq!(r.get(free).unwrap().state.seq, 1);
        // Player 4 drives it: they are told, and their next state counts.
        assert_eq!(r.move_to(driven, to), Some(Some(4)));
        assert_eq!(r.get(driven).unwrap().state.seq, 0);
        assert!(r.update(
            driven,
            4,
            EntityState {
                seq: 1,
                pos: to,
                ..Default::default()
            }
        ));
        // Peds are not simulated by their owner: moved here.
        assert_eq!(r.move_to(ped, to), Some(None));
        assert_eq!(r.get(ped).unwrap().state.pos, to);
        assert_eq!(r.move_to(999, to), None);
    }
    #[test]
    fn scripts_turn_entities_but_an_owned_car_turns_with_its_owner() {
        let mut r = Registry::new();
        let prop = r
            .create(Entity {
                kind: EntityKind::Object,
                ..car([0.0; 3], Some(4), Orphan::Keep)
            })
            .unwrap();
        let driven = r.create(car([0.0; 3], Some(4), Orphan::Keep)).unwrap();
        let rot = [10.0, 0.0, 90.0];
        assert_eq!(r.rotate_to(prop, rot), Some(None));
        assert_eq!(r.get(prop).unwrap().state.rot, rot);
        assert_eq!(r.get(prop).unwrap().state.seq, 1);
        assert_eq!(r.rotate_to(driven, rot), Some(Some(4)));
        assert_eq!(r.get(driven).unwrap().state.seq, 0);
        assert_eq!(r.rotate_to(999, rot), None);
    }
    #[test]
    fn orphans_are_deleted_or_kept_per_mode_and_kept_ones_get_an_owner_back() {
        let mut r = Registry::new();
        let del = r.create(car([0.0; 3], Some(1), Orphan::Delete)).unwrap();
        let keep = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        let on_dc = r
            .create(car([0.0; 3], Some(1), Orphan::DeleteOnDisconnect))
            .unwrap();
        let changes = r.rebalance(&[at(1, 2000.0)], FOCUS_RADIUS);
        assert_eq!(
            changes,
            vec![
                own(keep, None, Some(1)),
                own(on_dc, None, Some(1)),
                Change::Removed(del)
            ]
        );
        assert!(r.get(del).is_none());
        assert_eq!(r.get(keep).unwrap().owner, None);
        // Nobody near: nothing changes.
        assert!(r.rebalance(&[at(2, 2000.0)], FOCUS_RADIUS).is_empty());
        // Someone comes in range: they own them.
        assert_eq!(
            r.rebalance(&[at(2, 20.0)], FOCUS_RADIUS),
            vec![own(keep, Some(2), None), own(on_dc, Some(2), None)]
        );
    }

    #[test]
    fn delete_mode_waits_for_a_first_owner() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], None, Orphan::Delete)).unwrap();
        assert!(r.rebalance(&[at(2, 2000.0)], FOCUS_RADIUS).is_empty());
        assert!(r.get(id).is_some());
        r.rebalance(&[at(2, 10.0)], FOCUS_RADIUS);
        assert_eq!(
            r.rebalance(&[at(2, 2000.0)], FOCUS_RADIUS),
            vec![Change::Removed(id)]
        );
    }

    #[test]
    fn delete_on_disconnect_goes_with_its_owner_only() {
        let mut h = Hub::default();
        h.joined(1);
        h.joined(2);
        let mine = h
            .registry
            .create(car([0.0; 3], Some(1), Orphan::DeleteOnDisconnect))
            .unwrap();
        let theirs = h
            .registry
            .create(car([0.0; 3], Some(2), Orphan::DeleteOnDisconnect))
            .unwrap();
        let kept = h
            .registry
            .create(car([0.0; 3], Some(1), Orphan::Keep))
            .unwrap();
        // 2 is right there, but the entity still goes with 1.
        assert_eq!(h.left(1), vec![mine]);
        assert!(h.registry.get(mine).is_none());
        assert_eq!(h.bucket(1), 0);
        assert!(!h.buckets.contains_key(&1));
        // The rest hand over as usual.
        assert_eq!(
            h.registry.rebalance(&[at(2, 0.0)], FOCUS_RADIUS),
            vec![own(kept, Some(2), Some(1))]
        );
        assert!(h.registry.get(theirs).is_some());
    }

    #[test]
    fn players_register_their_own_cars_within_limits() {
        let mut r = Registry::new();
        let s = EntityState {
            seq: 77,
            pos: [1.0, 2.0, 3.0],
            ..Default::default()
        };
        let id = r.create_for(4, 2, EntityKind::Vehicle, 0xabc, s).unwrap();
        let e = r.get(id).unwrap();
        assert_eq!((e.owner, e.creator, e.bucket), (Some(4), Some(4), 2));
        assert_eq!(e.orphan, Orphan::DeleteOnDisconnect);
        assert_eq!(e.state.seq, 0, "the owner counts from 0");
        assert!(r.update(id, 4, EntityState { seq: 1, ..s }));
        // Only vehicles, only plausible states.
        assert!(r.create_for(4, 0, EntityKind::Ped, 1, s).is_none());
        let far = EntityState {
            pos: [1e9, 0.0, 0.0],
            ..s
        };
        assert!(r.create_for(4, 0, EntityKind::Vehicle, 1, far).is_none());
        for _ in 1..CLIENT_MAX {
            assert!(r.create_for(4, 0, EntityKind::Vehicle, 1, s).is_some());
        }
        assert!(r.create_for(4, 0, EntityKind::Vehicle, 1, s).is_none());
        assert!(r.create_for(5, 0, EntityKind::Vehicle, 1, s).is_some());
        // Deleted by its maker while it owns it; nobody else.
        assert!(!r.delete_by(id, 5));
        assert!(r.delete_by(id, 4));
        assert!(!r.delete_by(id, 4));
        let script = r.create(car([0.0; 3], Some(4), Orphan::Keep)).unwrap();
        assert!(!r.delete_by(script, 4), "a script's entity stays");
    }

    #[test]
    fn orphan_modes_use_fivem_numbers() {
        for m in 0..3 {
            assert_eq!(Orphan::from_mode(m).unwrap().mode(), m as u8);
        }
        assert_eq!(Orphan::from_mode(0), Some(Orphan::Delete));
        assert_eq!(Orphan::from_mode(2), Some(Orphan::Keep));
        assert_eq!(Orphan::from_mode(3), None);
        assert_eq!(Orphan::from_mode(-1), None);
    }

    #[test]
    fn an_entity_radius_sets_its_scope_and_ownership_range() {
        let mut r = Registry::new();
        let id = r.create(car([0.0; 3], Some(1), Orphan::Keep)).unwrap();
        assert!(r.set_radius(id, Some(50.0)));
        assert!(!r.set_radius(99, Some(50.0)));
        // 1 at 100 m no longer sees or owns it; 2 at 40 m does.
        assert!(r.in_scope(&at(1, 100.0), FOCUS_RADIUS).is_empty());
        assert!(r.in_scope(&at(2, 40.0), FOCUS_RADIUS).contains(&id));
        assert_eq!(
            r.rebalance(&[at(1, 100.0), at(2, 40.0)], FOCUS_RADIUS),
            vec![own(id, Some(2), Some(1))]
        );
        // Larger than the default: seen from 1000 m.
        r.set_radius(id, Some(2000.0));
        assert!(r.in_scope(&at(3, 1000.0), FOCUS_RADIUS).contains(&id));
        // Back to the default.
        r.set_radius(id, None);
        assert!(r.in_scope(&at(3, 1000.0), FOCUS_RADIUS).is_empty());
        assert!(r.in_scope(&at(3, 400.0), FOCUS_RADIUS).contains(&id));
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
            vec![own(id, None, Some(1))]
        );
        // The entity follows them into bucket 7.
        r.set_bucket(id, 7);
        assert!(r.in_scope(&other, FOCUS_RADIUS).contains(&id));
        assert_eq!(
            r.rebalance(&[owner, other], FOCUS_RADIUS),
            vec![own(id, Some(1), None)]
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
