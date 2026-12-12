//! Portal state for a route (`0x64F2C0`) and the portal check cache it
//! fills ("Routing/PortalCheckCache", constructor `0x6298F0`).
//!
//! The state is 1 (locked), 2 (unlocked) or 3 (discouraged); the values are
//! those of `Sims3.SimIFace.PortalLockedCallbackResults` that the managed
//! callback `WorldEvent.OnPortalLocked` (`0x3B`, `0x791C00`) returns.

use std::collections::HashMap;

use super::portal_cost::{path_type_mask, PortalObject};

/// `PortalLockedCallbackResults.PortalLocked`: the edge is closed.
pub(crate) const LOCKED: u32 = 1;
/// `PortalLockedCallbackResults.PortalUnlocked`.
pub(crate) const UNLOCKED: u32 = 2;
/// `PortalLockedCallbackResults.PortalDiscouraged`: penalty 500.
pub(crate) const DISCOURAGED: u32 = 3;
/// `0xFED008`: a portal cost at or above this starts locked.
const LOCKED_COST: f32 = 1.0e6;

/// The plan parameters a check cache points to (`cache+0x40`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlanParams {
    /// `+0x00`: path type.
    pub(crate) path_type: u32,
    /// `+0x08`/`+0x0C`: the routing object (passed to the managed callback
    /// as `routingObjectId`).
    pub(crate) router: u64,
}

/// Key of a cache entry: the portal owner `+0x08`/`+0x0C` and the two areas
/// `+0x48`/`+0x4A` (12 bytes hashed by `0x64F1E0`).
type CacheKey = (u64, u16, u16);

/// The portal check cache: the plan parameters (`+0x40`, may be null) and
/// the hash of portal states. A value keeps the state of the first query
/// (`second = 0`) in its low byte and that of the second in the next byte;
/// 0 means "not known yet".
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PortalCheckCache {
    pub(crate) params: Option<PlanParams>,
    states: HashMap<CacheKey, u32>,
}

impl PortalCheckCache {
    pub(crate) fn new(params: Option<PlanParams>) -> Self {
        Self {
            params,
            states: HashMap::new(),
        }
    }

    /// The packed value of a cache entry, for tests and diagnostics.
    pub(crate) fn entry(&self, portal: &PortalObject) -> Option<u32> {
        self.states.get(&key(portal)).copied()
    }
}

fn key(portal: &PortalObject) -> CacheKey {
    (portal.owner, portal.sides[0], portal.sides[1])
}

/// The world data `0x64F2C0` reads besides the portal itself.
pub(crate) trait PortalStateWorld {
    /// `0x8292D0` -> `0x8294E0(world, params)` -> `0x81C9B0`: the route
    /// filter object of the plan parameters lists the owner in its
    /// forbidden portals (`+0x68..+0x6C`, 8-byte ids). False without a
    /// planner world or filter object.
    fn portal_forbidden(&self, params: &PlanParams, owner: u64) -> bool;
    /// `0x938B50` -> `0x939560(owner)` -> component `[0x11ECF08]`
    /// (`0x935770`): the lot id at `+0x08`/`+0x0C` of the component of the
    /// portal's owner object. `None` without an object manager, object or
    /// component.
    fn portal_lot(&self, owner: u64) -> Option<u64>;
    /// `0x62FB60(cache+0x44, lot)`: the lot connectivity of the lot, and its
    /// byte `+0x8F` ("ask the managed callback"). `None` when the planner
    /// has no data for the lot.
    fn lock_callbacks(&self, lot: u64) -> Option<bool>;
    /// Clears byte `+0x8F` of the lot connectivity of `lot`.
    fn disable_lock_callbacks(&self, lot: u64);
    /// `0x791C00` -> `0x78F2B0(0x3B, ...)`: the managed callback
    /// `WorldEvent.OnPortalLocked(lotId, routingObjectId, portalObjectId,
    /// roomFrom, roomTo, initialLockedSetting)`; the rooms travel as
    /// 16-bit values.
    fn portal_locked(
        &self,
        lot: u64,
        router: u64,
        portal: u64,
        room_from: u16,
        room_to: u16,
        initially_locked: bool,
    ) -> u32;
}

/// `0x55DA60`: path type families whose portal permissions are not checked.
fn unrestricted_family(family: u32) -> bool {
    matches!(
        family,
        0xE00 | 0xD00 | 0xF00 | 0xC00 | 0x4100 | 0x4200 | 0x4300 | 0x4500 | 0x4600
    )
}

/// `0x6240C0`: the room number of an area, `area − 0x10` above `0x10`,
/// otherwise 0.
pub(crate) fn area_room(area: u16) -> u16 {
    area.saturating_sub(0x10)
}

/// `0x64F2C0(portal, cache, second)`: the state of a portal for the route
/// described by the cache's plan parameters.
///
/// * No cache or no plan parameters — 2.
/// * A known state of the side (`second` selects the byte) is returned.
/// * Otherwise the state starts at 1 when the portal cost is at least
///   `1e6`, else 2. Unless the path type family is unrestricted or the
///   state is already 1, a portal whose default permissions (`+0x78`) and
///   variants (`+0x30` of each `+0x5C` record) all miss the path type mask
///   (`0x624180`) is locked. A portal the route filter forbids is locked.
/// * When the owner object belongs to a lot the planner knows: if the lot
///   still asks the managed callback, `OnPortalLocked` gets the rooms in
///   the direction of the query (first query: from the first area to the
///   second; second query: the other way) and whether the state is 1; an
///   answer 1..3 becomes the state, any other answer clears the lot's
///   callback byte for good. The state is then stored in the cache.
///   Without an object or lot data the state is returned uncached.
pub(crate) fn portal_state<W: PortalStateWorld>(
    world: &W,
    cache: Option<&mut PortalCheckCache>,
    portal: &PortalObject,
    second: bool,
) -> u32 {
    let Some(cache) = cache else {
        return UNLOCKED;
    };
    let Some(params) = cache.params else {
        return UNLOCKED;
    };
    let shift = if second { 8 } else { 0 };
    let entry = cache.states.entry(key(portal)).or_insert(0);
    let known = (*entry >> shift) & 0xFF;
    if known != 0 {
        return known;
    }
    let mut state = if portal.cost >= LOCKED_COST {
        LOCKED
    } else {
        UNLOCKED
    };
    let mask = path_type_mask(params.path_type);
    if !unrestricted_family(params.path_type & 0xCF00)
        && state != LOCKED
        && portal.permissions & mask != mask
        && !portal.variants.iter().any(|v| v.mask & mask == mask)
    {
        state = LOCKED;
    }
    if world.portal_forbidden(&params, portal.owner) {
        state = LOCKED;
    }
    let Some(lot) = world.portal_lot(portal.owner) else {
        return state;
    };
    let Some(ask) = world.lock_callbacks(lot) else {
        return state;
    };
    if ask {
        let [first, other] = portal.sides.map(area_room);
        let (from, to) = if second {
            (other, first)
        } else {
            (first, other)
        };
        let answer =
            world.portal_locked(lot, params.router, portal.owner, from, to, state == LOCKED);
        if (LOCKED..=DISCOURAGED).contains(&answer) {
            state = answer;
        } else {
            world.disable_lock_callbacks(lot);
        }
    }
    // The entry may have been rehashed but not removed; look it up again.
    *cache.states.entry(key(portal)).or_insert(0) |= state << shift;
    state
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::super::portal_cost::PortalVariant;
    use super::*;

    type Call = (u64, u64, u64, u16, u16, bool);

    #[derive(Default)]
    struct World {
        forbidden: Vec<u64>,
        lot: Option<u64>,
        ask: Cell<Option<bool>>,
        answer: u32,
        calls: RefCell<Vec<Call>>,
    }

    impl PortalStateWorld for World {
        fn portal_forbidden(&self, _: &PlanParams, owner: u64) -> bool {
            self.forbidden.contains(&owner)
        }
        fn portal_lot(&self, _: u64) -> Option<u64> {
            self.lot
        }
        fn lock_callbacks(&self, _: u64) -> Option<bool> {
            self.ask.get()
        }
        fn disable_lock_callbacks(&self, _: u64) {
            self.ask.set(Some(false));
        }
        fn portal_locked(
            &self,
            lot: u64,
            router: u64,
            portal: u64,
            from: u16,
            to: u16,
            locked: bool,
        ) -> u32 {
            self.calls
                .borrow_mut()
                .push((lot, router, portal, from, to, locked));
            self.answer
        }
    }

    fn portal() -> PortalObject {
        PortalObject {
            id: 1,
            owner: 0x55,
            sides: [0x12, 0x10],
            cost: 1.0,
            permissions: u64::MAX,
            ..PortalObject::default()
        }
    }

    fn params(path_type: u32) -> Option<PlanParams> {
        Some(PlanParams {
            path_type,
            router: 0x99,
        })
    }

    #[test]
    fn without_parameters_portals_are_unlocked() {
        let world = World::default();
        assert_eq!(portal_state(&world, None, &portal(), false), UNLOCKED);
        let mut cache = PortalCheckCache::new(None);
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), true),
            UNLOCKED
        );
        assert_eq!(cache.entry(&portal()), None);
    }

    #[test]
    fn cost_permissions_and_filter_lock_portals() {
        let mut world = World::default();
        let mut cache = PortalCheckCache::new(params(0x800));
        let mut costly = portal();
        costly.cost = 1.0e6;
        assert_eq!(
            portal_state(&world, Some(&mut cache), &costly, false),
            LOCKED
        );
        // Default permissions miss the type and no variant serves it.
        let mut denied = portal();
        denied.permissions = 0;
        assert_eq!(
            portal_state(&world, Some(&mut cache), &denied, false),
            LOCKED
        );
        denied.variants.push(PortalVariant {
            mask: 0x400_0000,
            ..PortalVariant::default()
        });
        assert_eq!(
            portal_state(&world, Some(&mut cache), &denied, false),
            UNLOCKED
        );
        // Unrestricted families skip the permission test.
        let mut cache = PortalCheckCache::new(params(0xE00));
        denied.variants.clear();
        assert_eq!(
            portal_state(&world, Some(&mut cache), &denied, false),
            UNLOCKED
        );
        world.forbidden.push(0x55);
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), true),
            LOCKED
        );
        // Without an owner lot nothing was cached.
        assert_eq!(cache.entry(&portal()), Some(0));
    }

    #[test]
    fn the_managed_callback_decides_and_the_cache_keeps_each_side() {
        let world = World {
            lot: Some(7),
            ask: Cell::new(Some(true)),
            answer: DISCOURAGED,
            ..World::default()
        };
        let mut cache = PortalCheckCache::new(params(0x800));
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false),
            DISCOURAGED
        );
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), true),
            DISCOURAGED
        );
        assert_eq!(
            *world.calls.borrow(),
            [(7, 0x99, 0x55, 2, 0, false), (7, 0x99, 0x55, 0, 2, false)]
        );
        assert_eq!(cache.entry(&portal()), Some(0x303));
        // Cached: no third call.
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false),
            DISCOURAGED
        );
        assert_eq!(world.calls.borrow().len(), 2);
    }

    #[test]
    fn an_unknown_answer_disables_the_callback_of_the_lot() {
        let world = World {
            lot: Some(7),
            ask: Cell::new(Some(true)),
            answer: 0,
            ..World::default()
        };
        let mut cache = PortalCheckCache::new(params(0x800));
        let mut costly = portal();
        costly.cost = 2.0e6;
        assert_eq!(
            portal_state(&world, Some(&mut cache), &costly, true),
            LOCKED
        );
        assert!(world.calls.borrow()[0].5);
        assert_eq!(world.ask.get(), Some(false));
        assert_eq!(cache.entry(&costly), Some(0x100));
        // Lot data without callbacks still caches the state.
        let mut cache = PortalCheckCache::new(params(0x800));
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false),
            UNLOCKED
        );
        assert_eq!(cache.entry(&portal()), Some(2));
        assert_eq!(world.calls.borrow().len(), 1);
    }

    #[test]
    fn rooms_are_areas_above_sixteen() {
        assert_eq!(area_room(0x10), 0);
        assert_eq!(area_room(3), 0);
        assert_eq!(area_room(0x11), 1);
        assert_eq!(area_room(0xFFFF), 0xFFEF);
    }
}
