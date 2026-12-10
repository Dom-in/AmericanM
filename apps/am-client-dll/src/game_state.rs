//! Whether a menu or pause is up, and which vehicle seat the local player
//! is in, read from the running title (build b99f876b only).
//!
//! Ported from larp's `crates/larp-hle/src/mousehook.rs` (GPL-3.0; larp
//! credits Darner's `mousehook.rs`, also GPL-3.0, for these checks): the
//! pause and menu flags, the HUD component table, the ped and vehicle
//! component tables and the seat manager. Same offsets and logic; here every
//! read goes through [`Memory`], so a stale pointer gives "no" instead of a
//! crash.

use am_memscan::Memory;

const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const EXTRA_PAUSE: usize = 0x0745_3ed0;
const UI_MODAL_MGR: usize = 0x09e2_4df8;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;
const HUD_PAUSE_MENU: u32 = 0x01c4_6ad2; // joaat("pause_menu")
const HUD_SHOP_MENU: u32 = 0x4ce0_2008; // joaat("shop_menu")
const HUD_QUICK_SELECT: u32 = 0x2c79_0e9c; // joaat("hud_quick_select")
const UI_MAP: u32 = 0x8646_b488; // joaat("map"): the pause map's UI app

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: usize = 0x1dc;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    Driver,
    Pilot,
    Passenger,
}

/// Typed little-endian reads through a [`Memory`].
struct R<'a>(&'a dyn Memory);

impl R<'_> {
    fn bytes<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        let mut b = [0u8; N];
        self.0.read(at, &mut b).then_some(b)
    }
    fn u8(&self, at: usize) -> Option<u8> {
        self.bytes::<1>(at).map(|b| b[0])
    }
    fn u16(&self, at: usize) -> Option<u16> {
        self.bytes(at).map(u16::from_le_bytes)
    }
    fn u32(&self, at: usize) -> Option<u32> {
        self.bytes(at).map(u32::from_le_bytes)
    }
    fn u64(&self, at: usize) -> Option<u64> {
        self.bytes(at).map(u64::from_le_bytes)
    }
    /// A pointer field that passes [`ptr_ok`].
    fn ptr(&self, at: usize) -> Option<usize> {
        self.u64(at).filter(|&p| ptr_ok(p)).map(|p| p as usize)
    }
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// Pause menu, front end, a shop or another modal screen is up, or there
/// is no player (loading). Unreadable flags count as "not paused".
pub fn paused(mem: &dyn Memory, base: usize) -> bool {
    let r = R(mem);
    let flag = |rva| r.u8(base + rva).is_some_and(|v| v != 0);
    if flag(UI_FRONTEND_ACTIVE) || flag(USER_PAUSE) || flag(MENU_PAUSE) || flag(SYS_PAUSE) {
        return true;
    }
    if r.u64(base + LOCAL_PLAYER) == Some(0) {
        return true;
    }
    if let Some((entries, count)) = hud_table(&r, base) {
        if hud_comp_visible(&r, base, entries, count, HUD_PAUSE_MENU)
            || hud_comp_visible(&r, base, entries, count, HUD_SHOP_MENU)
        {
            return true;
        }
        // The weapon / radio wheel is up: the game is not paused.
        if hud_comp_visible(&r, base, entries, count, HUD_QUICK_SELECT) {
            return false;
        }
    }
    if r.u32(base + EXTRA_PAUSE).is_some_and(|v| v != 0) {
        return true;
    }
    r.ptr(base + UI_MODAL_MGR)
        .and_then(|m| r.u32(m + 0x14))
        .is_some_and(|v| v != 0)
}

/// The pause map is up: its UI app (in the same table as the pause menu)
/// is running. Opened with VIEW it stays so on the screen's other tabs.
pub fn map_open(mem: &dyn Memory, base: usize) -> bool {
    let r = R(mem);
    hud_table(&r, base)
        .is_some_and(|(entries, count)| hud_comp_visible(&r, base, entries, count, UI_MAP))
}

/// The game's own pause menu (its HUD component) is up.
pub fn pause_menu_open(mem: &dyn Memory, base: usize) -> bool {
    let r = R(mem);
    hud_table(&r, base).is_some_and(|(e, n)| hud_comp_visible(&r, base, e, n, HUD_PAUSE_MENU))
}

fn hud_table(r: &R, base: usize) -> Option<(usize, usize)> {
    let mgr = r.ptr(base + UI_HUD_MGR)?;
    let entries = r.ptr(mgr + 0x20)?;
    let count = r.u16(mgr + 0x28)? as usize;
    (1..=4096).contains(&count).then_some((entries, count))
}

/// One HUD component as the table holds it (a reverse-engineering view).
#[derive(Debug, Clone, Copy)]
pub struct HudComp {
    pub hash: u32,
    /// Whether its vtable has the standard state function.
    pub standard: bool,
    /// The bytes [`hud_comp_visible`] reads: flags at +0x34, state at
    /// +0x3a, the word at +0x38.
    pub flags: u32,
    pub state: u8,
    pub word: u16,
}

/// Every HUD component in the manager's table.
pub fn hud_components(mem: &dyn Memory, base: usize) -> Vec<HudComp> {
    let r = R(mem);
    let Some((entries, count)) = hud_table(&r, base) else {
        return Vec::new();
    };
    (0..count)
        .filter_map(|i| {
            let entry = entries + i * 16;
            let hash = r.u32(entry)?;
            let comp = r.ptr(entry + 8)?;
            let vtbl = r.ptr(comp)?;
            Some(HudComp {
                hash,
                standard: r.u64(vtbl + 0x28)? == (base + HUD_STD_STATE_VFN) as u64,
                flags: r.u32(comp + 0x34)?,
                state: r.u8(comp + 0x3a)?,
                word: r.u16(comp + 0x38)?,
            })
        })
        .collect()
}

/// The HUD manager's table is sorted by hash: 16-byte entries of
/// `(hash: u32, _, component: *const)`.
fn hud_comp_visible(r: &R, base: usize, entries: usize, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + mid * 16;
        let Some(h) = r.u32(entry) else { return false };
        match h.cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let visible = || {
                    let comp = r.ptr(entry + 8)?;
                    let vtbl = r.ptr(comp)?;
                    if r.u64(vtbl + 0x28)? != (base + HUD_STD_STATE_VFN) as u64
                        || r.u8(comp + 0x3a)? != 2
                        || r.u16(comp + 0x38)? != 0
                    {
                        return Some(false);
                    }
                    let vis = r.u32(comp + 0x34)?;
                    Some((vis & 2) != 0 || (vis & 1) == 0)
                };
                return visible().unwrap_or(false);
            }
        }
    }
    false
}

/// An entity's component from a `(stride, map, pools)` table.
fn ecs_slot(
    r: &R,
    ent_idx: usize,
    stride: usize,
    map: u64,
    pools: u64,
    comp: usize,
) -> Option<usize> {
    if ent_idx == INVALID_HANDLE_IDX as usize
        || !(1..=512).contains(&stride)
        || comp >= stride
        || !ptr_ok_u16(map)
        || !ptr_ok(pools)
    {
        return None;
    }
    let slot = r.u16(map as usize + (ent_idx * stride + comp) * 2)?;
    if slot == 0xffff {
        return None;
    }
    let pool_base = r.ptr(pools as usize + comp * 16)?;
    let elem_size = r.u64(pools as usize + comp * 16 + 8)?;
    if !(1..=0x4_0000).contains(&elem_size) {
        return None;
    }
    let c = (pool_base as u64).checked_add(u64::from(slot).checked_mul(elem_size)?)?;
    ptr_ok(c).then_some(c as usize)
}

fn ped_comp(r: &R, base: usize, ped_handle: u32, comp: usize) -> Option<usize> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    let stride = r.u32(base + PED_COMP_STRIDE)? as usize;
    let map = r.u64(base + PED_COMP_MAP)?;
    let pools = r.u64(base + PED_COMP_POOLS)?;
    ecs_slot(
        r,
        (ped_handle & INVALID_HANDLE_IDX) as usize,
        stride,
        map,
        pools,
        comp,
    )
}

fn ped_from_pool_ref(r: &R, base: usize, ped_ref: u32) -> Option<usize> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    let pool = r
        .ptr(base + PED_POOL)
        .or_else(|| r.ptr(base + ENTITY_POOL_PED))?;
    let storage = r.ptr(pool)?;
    let elem_size = u64::from(r.u32(pool + 0x08)?);
    let flags = r.ptr(pool + 0x28)?;
    let occupied = r.u32(pool + 0x30)?;
    if occupied == 0 || !(1..=0x4_0000).contains(&elem_size) {
        return None;
    }
    let flag = r.u32(flags + idx as usize * 4)?;
    if (flag & occupied) != occupied || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
        return None;
    }
    let ped = (storage as u64).checked_add(u64::from(idx).checked_mul(elem_size)?)?;
    (ptr_ok(ped) && r.u8(ped as usize + 0x30)? == ENTITY_TYPE_PED).then_some(ped as usize)
}

fn is_vehicle(r: &R, veh: u64) -> bool {
    ptr_ok(veh) && r.u8(veh as usize + 0x30) == Some(ENTITY_TYPE_VEHICLE)
}

fn vehicle_ped_is_in(r: &R, base: usize, ped_handle: u32) -> Option<usize> {
    if let Some(c) = ped_comp(r, base, ped_handle, PED_COMP_VEHICLE)
        && r.u32(c + 0x10).is_some_and(|f| f & PED_IN_VEHICLE_BIT != 0)
        && let Some(veh) = r.u64(c + 0x898)
        && is_vehicle(r, veh)
    {
        return Some(veh as usize);
    }
    let c = ped_comp(r, base, ped_handle, PED_COMP_VEH_ALT)?;
    if r.u8(c + 0xdb2)? & 1 == 0 {
        return None;
    }
    let veh = r.u64(c + 0xda0)?;
    is_vehicle(r, veh).then_some(veh as usize)
}

fn vehicle_seat_comp(r: &R, base: usize, veh_handle: u32) -> Option<usize> {
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    let reg = base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
    let stride = r.u32(reg + 0x14)? as usize;
    let slot = r.u8(reg + VEH_SEAT_COMP_SLOT_OFF)?;
    if slot == 0xff {
        return None;
    }
    let map = r.u64(reg + 0x20)?;
    let pools = r.u64(reg + 0x30)?;
    ecs_slot(r, ent_idx, stride, map, pools, slot as usize)
}

fn driver(r: &R, base: usize, veh: usize) -> Option<usize> {
    let seats = vehicle_seat_comp(r, base, r.u32(veh + 0x9c)?)? + 0x40;
    let driver_seat = r.u8(seats)? as usize;
    if driver_seat > 0x0f {
        return None;
    }
    ped_from_pool_ref(r, base, r.u32(seats + 0x44 + driver_seat * 4)?)
}

fn is_driver(r: &R, base: usize, veh: usize, player: usize) -> bool {
    driver(r, base, veh) == Some(player)
}

/// The character in a vehicle's driver's seat, if any.
pub fn driver_of(mem: &dyn Memory, base: usize, veh: usize) -> Option<usize> {
    driver(&R(mem), base, veh)
}

fn is_aircraft(r: &R, veh: usize) -> bool {
    let check = || {
        let model = r.ptr((veh & !0x0f) + 0x20)?;
        if r.u8(model + 0x99)? & MODEL_TYPE_MASK != MODEL_TYPE_VEHICLE {
            return Some(false);
        }
        let t = r.u32(model + VEH_MODEL_TYPE_OFF)?;
        Some(t <= 6 && (VEH_TYPE_AIRCRAFT_MASK >> t) & 1 != 0)
    };
    check().unwrap_or(false)
}

/// The vehicle the local player drives (the driver's seat), if any.
pub fn driven_vehicle(mem: &dyn Memory, base: usize) -> Option<usize> {
    let r = R(mem);
    let player = r.ptr(base + LOCAL_PLAYER)?;
    if r.u8(player + 0x30)? != ENTITY_TYPE_PED {
        return None;
    }
    let veh = vehicle_ped_is_in(&r, base, r.u32(player + 0x9c)?)?;
    is_driver(&r, base, veh, player).then_some(veh)
}

/// The local player's seat, or `None` on foot (or if anything is unreadable).
pub fn seat(mem: &dyn Memory, base: usize) -> Option<Seat> {
    let r = R(mem);
    let player = r.ptr(base + LOCAL_PLAYER)?;
    if r.u8(player + 0x30)? != ENTITY_TYPE_PED {
        return None;
    }
    let veh = vehicle_ped_is_in(&r, base, r.u32(player + 0x9c)?)?;
    Some(if !is_driver(&r, base, veh, player) {
        Seat::Passenger
    } else if is_aircraft(&r, veh) {
        Seat::Pilot
    } else {
        Seat::Driver
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Sparse memory: unwritten bytes are unreadable.
    #[derive(Default)]
    struct Fake(HashMap<usize, u8>);

    impl Fake {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn u8(&mut self, at: usize, v: u8) {
            self.put(at, &[v]);
        }
        fn u16(&mut self, at: usize, v: u16) {
            self.put(at, &v.to_le_bytes());
        }
        fn u32(&mut self, at: usize, v: u32) {
            self.put(at, &v.to_le_bytes());
        }
        fn u64(&mut self, at: usize, v: u64) {
            self.put(at, &v.to_le_bytes());
        }
    }

    impl Memory for Fake {
        fn regions(&self) -> Vec<am_memscan::Region> {
            Vec::new()
        }
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            for (i, b) in buf.iter_mut().enumerate() {
                match self.0.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    const BASE: usize = 0x7ff9_0000_0000;
    const PLAYER: usize = 0x2_0000_1000;
    const PED_IDX: u32 = 7;
    const PED_HANDLE: u32 = 0x0006_0000 | PED_IDX;
    const VEH: usize = 0x2_0000_8000;
    const VEH_IDX: u32 = 3;
    const VEH_HANDLE: u32 = 0x0004_0000 | VEH_IDX; // type index 2

    /// A world with the player on foot and no menus.
    fn on_foot() -> Fake {
        let mut m = Fake::default();
        for rva in [UI_FRONTEND_ACTIVE, USER_PAUSE, MENU_PAUSE, SYS_PAUSE] {
            m.u8(BASE + rva, 0);
        }
        m.u32(BASE + EXTRA_PAUSE, 0);
        m.u64(BASE + UI_MODAL_MGR, 0);
        m.u64(BASE + UI_HUD_MGR, 0);
        m.u64(BASE + LOCAL_PLAYER, PLAYER as u64);
        m.u8(PLAYER + 0x30, ENTITY_TYPE_PED);
        m.u32(PLAYER + 0x9c, PED_HANDLE);
        // Ped component table: stride 0x50, component 0x47 in pool slot 0.
        let (map, pools, comps) = (0x3_0000_0000usize, 0x3_1000_0000usize, 0x3_2000_0000usize);
        m.u32(BASE + PED_COMP_STRIDE, 0x50);
        m.u64(BASE + PED_COMP_MAP, map as u64);
        m.u64(BASE + PED_COMP_POOLS, pools as u64);
        m.u16(map + (PED_IDX as usize * 0x50 + PED_COMP_VEHICLE) * 2, 0);
        m.u16(
            map + (PED_IDX as usize * 0x50 + PED_COMP_VEH_ALT) * 2,
            0xffff,
        );
        m.u64(pools + PED_COMP_VEHICLE * 16, comps as u64);
        m.u64(pools + PED_COMP_VEHICLE * 16 + 8, 0x900);
        m.u32(comps + 0x10, 0);
        m.u64(comps + 0x898, 0);
        m
    }

    /// The player sits in `VEH`; `driver` puts them in the driver's seat.
    fn in_vehicle(driver: bool, aircraft: bool) -> Fake {
        let mut m = on_foot();
        let comps = 0x3_2000_0000usize;
        m.u32(comps + 0x10, PED_IN_VEHICLE_BIT);
        m.u64(comps + 0x898, VEH as u64);
        m.u8(VEH + 0x30, ENTITY_TYPE_VEHICLE);
        m.u32(VEH + 0x9c, VEH_HANDLE);
        // Vehicle model info.
        let model = 0x4_0000_0000usize;
        m.u64(VEH + 0x20, model as u64);
        m.u8(model + 0x99, MODEL_TYPE_VEHICLE);
        m.u32(model + VEH_MODEL_TYPE_OFF, if aircraft { 1 } else { 0 });
        // Seat component through the registry for type index 2.
        let reg = BASE + GLOBAL_COMP_REGISTRY + 2 * GLOBAL_COMP_REG_STRIDE;
        let (map, pools, seats) = (0x5_0000_0000usize, 0x5_1000_0000usize, 0x5_2000_0000usize);
        m.u32(reg + 0x14, 0x20);
        m.u8(reg + VEH_SEAT_COMP_SLOT_OFF, 4);
        m.u64(reg + 0x20, map as u64);
        m.u64(reg + 0x30, pools as u64);
        m.u16(map + (VEH_IDX as usize * 0x20 + 4) * 2, 0);
        m.u64(pools + 4 * 16, seats as u64);
        m.u64(pools + 4 * 16 + 8, 0x100);
        m.u8(seats + 0x40, 0);
        // Seat 0 holds a pool reference: to the player, or to someone else.
        let idx = if driver { PED_IDX } else { PED_IDX + 1 };
        let ped_ref = (5 << 17) | idx;
        m.u32(seats + 0x40 + 0x44, ped_ref);
        let (pool, storage, flags) = (
            0x6_0000_0000usize,
            PLAYER - PED_IDX as usize * 0x400,
            0x6_1000_0000usize,
        );
        m.u64(BASE + PED_POOL, pool as u64);
        m.u64(pool, storage as u64);
        m.u32(pool + 0x08, 0x400);
        m.u64(pool + 0x28, flags as u64);
        m.u32(pool + 0x30, 0x80);
        m.u32(flags + idx as usize * 4, 0x80 | (ped_ref & 0x07fe_0000));
        m.u8(storage + idx as usize * 0x400 + 0x30, ENTITY_TYPE_PED);
        m
    }

    #[test]
    fn on_foot_is_no_seat_and_not_paused() {
        let m = on_foot();
        assert_eq!(seat(&m, BASE), None);
        assert!(!paused(&m, BASE));
    }

    #[test]
    fn reads_driver_pilot_and_passenger() {
        assert_eq!(seat(&in_vehicle(true, false), BASE), Some(Seat::Driver));
        assert_eq!(seat(&in_vehicle(true, true), BASE), Some(Seat::Pilot));
        assert_eq!(seat(&in_vehicle(false, false), BASE), Some(Seat::Passenger));
    }

    #[test]
    fn pause_flags_and_missing_player_pause() {
        let mut m = on_foot();
        m.u8(BASE + MENU_PAUSE, 1);
        assert!(paused(&m, BASE));
        let mut m = on_foot();
        m.u64(BASE + LOCAL_PLAYER, 0);
        assert!(paused(&m, BASE));
        assert_eq!(seat(&m, BASE), None);
    }

    #[test]
    fn unreadable_memory_is_no_seat_and_not_paused() {
        let m = Fake::default();
        assert_eq!(seat(&m, BASE), None);
        assert!(!paused(&m, BASE));
    }
}
