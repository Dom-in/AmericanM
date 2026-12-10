//! The client's copy of the server's entities (vehicles, peds, objects in
//! this player's scope): what the server announced, who owns each, and the
//! newest state its owner sent.

use std::collections::BTreeMap;

use am_protocol::{EntityId, EntityInfo, EntityKind, EntityState, PlayerId};

#[derive(Debug, Clone, PartialEq)]
pub struct Mirrored {
    pub kind: EntityKind,
    pub model: u32,
    pub owner: Option<PlayerId>,
    pub state: EntityState,
    /// The owner changed and no state from the new one came yet: the next
    /// state is taken whatever its sequence number (each owner counts on
    /// its own).
    fresh_owner: bool,
}

/// Entities in scope, by id.
#[derive(Debug, Default)]
pub struct EntityMirror {
    me: Option<PlayerId>,
    entities: BTreeMap<EntityId, Mirrored>,
}

impl EntityMirror {
    pub fn new(me: PlayerId) -> Self {
        Self {
            me: Some(me),
            entities: BTreeMap::new(),
        }
    }

    /// An entity came into scope (or was made).
    pub fn created(&mut self, info: EntityInfo) {
        self.entities.insert(
            info.id,
            Mirrored {
                kind: info.kind,
                model: info.model,
                owner: info.owner,
                state: info.state,
                fresh_owner: false,
            },
        );
    }

    /// An entity left scope or was deleted. Whether it was known.
    pub fn removed(&mut self, id: EntityId) -> bool {
        self.entities.remove(&id).is_some()
    }

    /// The server moved an entity to another owner (or none).
    pub fn owner(&mut self, id: EntityId, owner: Option<PlayerId>) {
        if let Some(e) = self.entities.get_mut(&id)
            && e.owner != owner
        {
            e.owner = owner;
            e.fresh_owner = true;
        }
    }

    /// States relayed by the server. Ones older than what is known are
    /// dropped (datagrams can come out of order), and so are states of
    /// entities this player owns: its own copy is the truth.
    pub fn states(&mut self, states: &[(EntityId, EntityState)]) -> usize {
        let mut taken = 0;
        for (id, s) in states {
            let Some(e) = self.entities.get_mut(id) else {
                continue;
            };
            // Our own cars we simulate and send; peds and objects stand where
            // the server has them, ours too.
            if e.kind == EntityKind::Vehicle && e.owner.is_some() && e.owner == self.me {
                continue;
            }
            if e.fresh_owner || s.seq > e.state.seq {
                e.state = *s;
                e.fresh_owner = false;
                taken += 1;
            }
        }
        taken
    }

    /// This player's own state of an entity it owns, to be sent on.
    pub fn update_own(&mut self, id: EntityId, state: EntityState) -> bool {
        match self.entities.get_mut(&id) {
            Some(e) if e.owner.is_some() && e.owner == self.me => {
                e.state = state;
                true
            }
            _ => false,
        }
    }

    pub fn get(&self, id: EntityId) -> Option<&Mirrored> {
        self.entities.get(&id)
    }

    /// Ids of every entity of a kind (all kinds: `None`), in id order.
    pub fn all(&self, kind: Option<EntityKind>) -> Vec<EntityId> {
        self.entities
            .iter()
            .filter(|(_, e)| kind.is_none_or(|k| e.kind == k))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Ids this player owns.
    pub fn owned(&self) -> Vec<EntityId> {
        self.entities
            .iter()
            .filter(|(_, e)| e.owner.is_some() && e.owner == self.me)
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: EntityId, owner: Option<PlayerId>) -> EntityInfo {
        EntityInfo {
            id,
            kind: EntityKind::Vehicle,
            model: 7,
            state: EntityState {
                seq: 1,
                pos: [1.0, 2.0, 3.0],
                ..Default::default()
            },
            owner,
        }
    }

    fn at(seq: u32, x: f32) -> EntityState {
        EntityState {
            seq,
            pos: [x, 0.0, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn newer_states_win_and_old_ones_are_dropped() {
        let mut m = EntityMirror::new(1);
        m.created(info(5, Some(2)));
        assert_eq!(m.states(&[(5, at(3, 10.0))]), 1);
        assert_eq!(m.states(&[(5, at(2, 20.0))]), 0);
        assert_eq!(m.get(5).unwrap().state.pos[0], 10.0);
        // Unknown ids are ignored.
        assert_eq!(m.states(&[(9, at(9, 1.0))]), 0);
    }

    #[test]
    fn a_new_owner_starts_its_own_count() {
        let mut m = EntityMirror::new(1);
        m.created(info(5, Some(2)));
        m.states(&[(5, at(50, 1.0))]);
        m.owner(5, Some(3));
        assert_eq!(m.states(&[(5, at(1, 9.0))]), 1);
        assert_eq!(m.get(5).unwrap().state.pos[0], 9.0);
        assert_eq!(m.states(&[(5, at(1, 8.0))]), 0);
    }

    #[test]
    fn own_entities_keep_the_local_state() {
        let mut m = EntityMirror::new(1);
        m.created(info(5, Some(1)));
        m.created(info(6, Some(2)));
        assert_eq!(m.owned(), vec![5]);
        assert!(m.update_own(5, at(4, 4.0)));
        assert!(!m.update_own(6, at(4, 4.0)));
        assert_eq!(m.states(&[(5, at(99, 0.0))]), 0);
        assert_eq!(m.get(5).unwrap().state.pos[0], 4.0);
        // A ped of ours is not simulated here: the server's state counts.
        m.created(EntityInfo {
            kind: EntityKind::Ped,
            ..info(7, Some(1))
        });
        assert_eq!(m.states(&[(7, at(2, 6.0))]), 1);
        assert_eq!(m.get(7).unwrap().state.pos[0], 6.0);
    }

    #[test]
    fn scope_comes_and_goes() {
        let mut m = EntityMirror::new(1);
        m.created(info(5, None));
        m.created(EntityInfo {
            kind: EntityKind::Ped,
            ..info(6, None)
        });
        assert_eq!(m.all(None), vec![5, 6]);
        assert_eq!(m.all(Some(EntityKind::Ped)), vec![6]);
        assert!(m.removed(5));
        assert!(!m.removed(5));
        assert_eq!(m.len(), 1);
    }
}
