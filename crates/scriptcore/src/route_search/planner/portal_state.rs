//! Route-specific portal states and the portal check cache.
//!
//! The managed `WorldEvent.OnPortalLocked` callback (`0x3B`) returns
//! `Sims3.SimIFace.PortalLockedCallbackResults` values 1 (locked), 2 (unlocked)
//! and 3 (discouraged).

use std::collections::HashMap;

use crate::route_plan::Unsupported;

use super::portal_cost::{path_type_mask, PortalObject};
use super::tunnels::TunnelFootprint;

/// `PortalLockedCallbackResults.PortalLocked`: the edge is closed.
pub(crate) const LOCKED: u32 = 1;
/// `PortalLockedCallbackResults.PortalUnlocked`.
pub(crate) const UNLOCKED: u32 = 2;
/// `PortalLockedCallbackResults.PortalDiscouraged`: penalty 500.
pub(crate) const DISCOURAGED: u32 = 3;
/// Quadtree checks performed while selecting or traversing portals.
pub(crate) const PORTAL_SEARCH: u32 = 1 << 16;
/// A portal at or above this cost starts locked.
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

/// The 12-byte cache key combines the portal owner (`+0x08`/`+0x0C`) and both
/// areas (`+0x48`/`+0x4A`).
type CacheKey = (u64, u16, u16);

/// The portal check cache: the plan parameters (`+0x40`, may be null) and
/// the hash of portal states. A value keeps the state of the first query
/// (`second = 0`) in its low byte and that of the second in the next byte;
/// 0 means "not known yet".
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PortalCheckCache {
    pub(crate) params: Option<PlanParams>,
    /// Search flags. A component retry sets bit 19.
    pub(crate) flags: u32,
    /// Route filter banks and owners exempted from its geometry checks.
    pub(crate) options: Option<crate::route_search::options::RouteOptions>,
    pub(crate) ignored: Vec<u64>,
    /// Owners whose shapes the query does not count. Where they stand may
    /// be unknown.
    pub(crate) excepted: Vec<u64>,
    pub(crate) forbidden: Vec<u64>,
    /// Changes relative to the lot's saved geometry for this search.
    pub(crate) footprints: Vec<TunnelFootprint>,
    /// Obsolete saved tunnel IDs. Newly built footprints take precedence.
    pub(crate) removed_footprints: Vec<u64>,
    states: HashMap<CacheKey, u32>,
}

impl PortalCheckCache {
    pub(crate) fn new(params: Option<PlanParams>) -> Self {
        Self {
            params,
            ..Self::default()
        }
    }

    pub(crate) fn excepting<'a>(mut self, owners: impl IntoIterator<Item = &'a u64>) -> Self {
        self.excepted.extend(owners);
        self
    }

    /// Whether the query passes the owner's shapes wherever they stand.
    pub(crate) fn excepts(&self, owner: u64) -> bool {
        self.ignored.contains(&owner)
            || self.excepted.contains(&owner)
            || self.params.is_some_and(|params| params.router == owner)
    }

    /// A copy without the portal states, which no geometry query reads.
    pub(crate) fn filters(&self) -> Self {
        Self {
            states: HashMap::new(),
            ..self.clone()
        }
    }

    /// Whether every geometry query gives the same answer with both.
    pub(crate) fn same_filters(&self, other: &Self) -> bool {
        let Self {
            params,
            flags,
            options,
            ignored,
            excepted,
            forbidden,
            footprints,
            removed_footprints,
            states: _,
        } = self;
        *params == other.params
            && *flags == other.flags
            && *options == other.options
            && *ignored == other.ignored
            && *excepted == other.excepted
            && *forbidden == other.forbidden
            && *footprints == other.footprints
            && *removed_footprints == other.removed_footprints
    }

    /// The packed value of a cache entry, for tests and diagnostics.
    pub(crate) fn entry(&self, portal: &PortalObject) -> Option<u32> {
        self.states.get(&key(portal)).copied()
    }
}

fn key(portal: &PortalObject) -> CacheKey {
    (portal.owner, portal.sides[0], portal.sides[1])
}

/// World queries needed to evaluate a portal's state.
pub(crate) trait PortalStateWorld {
    /// Check the plan filter's forbidden portal list (`+0x68..+0x6C`, 8-byte
    /// IDs) for the owner. Return false without a planner world or filter.
    fn portal_forbidden(&self, params: &PlanParams, owner: u64) -> bool;
    /// Lot ID from the portal owner's Location component (`+0x08`/`+0x0C`).
    /// Return `None` if the object manager, owner or component is absent.
    fn portal_lot(&self, owner: u64) -> Option<u64>;
    /// Read the lot's managed callback flag (`+0x8F`) from the planner at
    /// `cache+0x44`. Missing lot data gives `None`.
    fn lock_callbacks(&self, lot: u64) -> Option<bool>;
    /// Clears byte `+0x8F` of the lot connectivity of `lot`.
    fn disable_lock_callbacks(&self, lot: u64);
    /// Invoke `WorldEvent.OnPortalLocked` as event `0x3B`. Pass `lotId`,
    /// `routingObjectId`, `portalObjectId`, `roomFrom`, `roomTo` and
    /// `initialLockedSetting` in order, with 16-bit room numbers.
    fn portal_locked(
        &self,
        lot: u64,
        router: u64,
        portal: u64,
        room_from: u16,
        room_to: u16,
        initially_locked: bool,
    ) -> Result<u32, Unsupported>;
    /// Diagnostics: the portal ends locked for `cause` with path type `mask`.
    fn trace_locked(&self, _portal: &PortalObject, _cause: &'static str, _mask: u64) {}
}

/// Path type families exempt from portal permission checks.
fn unrestricted_family(family: u32) -> bool {
    matches!(
        family,
        0xE00 | 0xD00 | 0xF00 | 0xC00 | 0x4100 | 0x4200 | 0x4300 | 0x4500 | 0x4600
    )
}

/// Room number `area − 0x10` for areas above `0x10`, otherwise 0.
pub(crate) fn area_room(area: u16) -> u16 {
    area.saturating_sub(0x10)
}

/// Resolve portal state for the route in the cache's plan parameters. Without a
/// cache or parameters return 2. Otherwise return the cached directional byte
/// selected by `second` if known.
///
/// An initial cost of at least `1e6` gives state 1, otherwise 2. Unless already
/// locked or exempt, the path type mask must be covered by the default
/// permissions (`+0x78`) or a variant (`+0x30` of a `+0x5C` record). A failed
/// permission check or a forbidden owner locks the portal.
///
/// Without owner or lot data, return the state uncached. If the lot requests
/// `OnPortalLocked`, pass whether the state is 1 and the rooms in query order,
/// first area to second or reversed for `second`. Answers 1 through 3 replace
/// the state. Other answers disable callbacks for the lot. Cache the resulting
/// state.
pub(crate) fn portal_state<W: PortalStateWorld>(
    world: &W,
    cache: Option<&mut PortalCheckCache>,
    portal: &PortalObject,
    second: bool,
) -> Result<u32, Unsupported> {
    let Some(cache) = cache else {
        return Ok(UNLOCKED);
    };
    let Some(params) = cache.params else {
        return Ok(UNLOCKED);
    };
    let shift = if second { 8 } else { 0 };
    let entry = cache.states.entry(key(portal)).or_insert(0);
    let known = (*entry >> shift) & 0xFF;
    if known != 0 {
        return Ok(known);
    }
    let mut state = if portal.cost >= LOCKED_COST {
        LOCKED
    } else {
        UNLOCKED
    };
    let mut cause = "cost";
    let mask = path_type_mask(params.path_type);
    if !unrestricted_family(params.path_type & 0xCF00)
        && state != LOCKED
        && portal.permissions & mask != mask
        && !portal.variants.iter().any(|v| v.mask & mask == mask)
    {
        state = LOCKED;
        cause = "permissions";
    }
    if cache.forbidden.contains(&portal.owner) || world.portal_forbidden(&params, portal.owner) {
        state = LOCKED;
        cause = "forbidden";
    }
    let traced = |state, cause| {
        if state == LOCKED {
            world.trace_locked(portal, cause, mask);
        }
        state
    };
    let Some(lot) = world.portal_lot(portal.owner) else {
        return Ok(traced(state, cause));
    };
    let Some(ask) = world.lock_callbacks(lot) else {
        return Ok(traced(state, cause));
    };
    if ask {
        let [first, other] = portal.sides.map(area_room);
        let (from, to) = if second {
            (other, first)
        } else {
            (first, other)
        };
        let answer =
            world.portal_locked(lot, params.router, portal.owner, from, to, state == LOCKED)?;
        if (LOCKED..=DISCOURAGED).contains(&answer) {
            if answer == LOCKED && state != LOCKED {
                cause = "callback";
            }
            state = answer;
        } else {
            world.disable_lock_callbacks(lot);
        }
    }
    // The entry may have been rehashed but not removed; look it up again.
    *cache.states.entry(key(portal)).or_insert(0) |= state << shift;
    Ok(traced(state, cause))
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
        missing: bool,
        calls: RefCell<Vec<Call>>,
        locked: RefCell<Vec<&'static str>>,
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
        ) -> Result<u32, Unsupported> {
            self.calls
                .borrow_mut()
                .push((lot, router, portal, from, to, locked));
            if self.missing {
                Err(Unsupported)
            } else {
                Ok(self.answer)
            }
        }
        fn trace_locked(&self, _: &PortalObject, cause: &'static str, _: u64) {
            self.locked.borrow_mut().push(cause);
        }
    }

    #[test]
    fn diagnostics_name_the_last_reason_a_portal_ends_locked() {
        let mut world = World {
            lot: Some(5),
            ask: Cell::new(Some(true)),
            answer: LOCKED,
            ..World::default()
        };
        let state = |world: &World, portal: &PortalObject| {
            let mut cache = PortalCheckCache::new(params(0x4100));
            portal_state(world, Some(&mut cache), portal, false)
        };
        assert_eq!(state(&world, &portal()), Ok(LOCKED));
        world.answer = UNLOCKED;
        assert_eq!(state(&world, &portal()), Ok(UNLOCKED));
        world.forbidden.push(0x55);
        world.ask.set(None);
        assert_eq!(state(&world, &portal()), Ok(LOCKED));
        let expensive = PortalObject {
            cost: LOCKED_COST,
            owner: 0x56,
            ..portal()
        };
        assert_eq!(state(&world, &expensive), Ok(LOCKED));
        assert_eq!(*world.locked.borrow(), ["callback", "forbidden", "cost"]);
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
    fn callback_failure_never_caches_a_lock_or_disables_future_callbacks() {
        let mut world = World {
            lot: Some(5),
            ask: Cell::new(Some(true)),
            missing: true,
            answer: DISCOURAGED,
            ..World::default()
        };
        let mut cache = PortalCheckCache::new(params(0x4100));
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false),
            Err(Unsupported)
        );
        assert_eq!(cache.entry(&portal()), Some(0));
        assert_eq!(world.ask.get(), Some(true));
        world.missing = false;
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false),
            Ok(DISCOURAGED)
        );
        assert_eq!(world.calls.borrow().len(), 2);
    }

    #[test]
    fn without_parameters_portals_are_unlocked() {
        let world = World::default();
        assert_eq!(
            portal_state(&world, None, &portal(), false).unwrap(),
            UNLOCKED
        );
        let mut cache = PortalCheckCache::new(None);
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), true).unwrap(),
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
            portal_state(&world, Some(&mut cache), &costly, false).unwrap(),
            LOCKED
        );
        // Default permissions miss the type and no variant serves it.
        let mut denied = portal();
        denied.permissions = 0;
        assert_eq!(
            portal_state(&world, Some(&mut cache), &denied, false).unwrap(),
            LOCKED
        );
        denied.variants.push(PortalVariant {
            mask: 0x400_0000,
            ..PortalVariant::default()
        });
        assert_eq!(
            portal_state(&world, Some(&mut cache), &denied, false).unwrap(),
            UNLOCKED
        );
        // Unrestricted families skip the permission test.
        let mut cache = PortalCheckCache::new(params(0xE00));
        denied.variants.clear();
        assert_eq!(
            portal_state(&world, Some(&mut cache), &denied, false).unwrap(),
            UNLOCKED
        );
        world.forbidden.push(0x55);
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), true).unwrap(),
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
            portal_state(&world, Some(&mut cache), &portal(), false).unwrap(),
            DISCOURAGED
        );
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), true).unwrap(),
            DISCOURAGED
        );
        assert_eq!(
            *world.calls.borrow(),
            [(7, 0x99, 0x55, 2, 0, false), (7, 0x99, 0x55, 0, 2, false)]
        );
        assert_eq!(cache.entry(&portal()), Some(0x303));
        // Cached: no third call.
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false).unwrap(),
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
            portal_state(&world, Some(&mut cache), &costly, true).unwrap(),
            LOCKED
        );
        assert!(world.calls.borrow()[0].5);
        assert_eq!(world.ask.get(), Some(false));
        assert_eq!(cache.entry(&costly), Some(0x100));
        // Lot data without callbacks still caches the state.
        let mut cache = PortalCheckCache::new(params(0x800));
        assert_eq!(
            portal_state(&world, Some(&mut cache), &portal(), false).unwrap(),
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
