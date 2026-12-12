//! Route option banks as the native route filter tests them.

/// The two option banks of a route filter (`RouteFilter+0x28` and `+0x30`).
///
/// The saved filter keeps them as the first two `leading_objects`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RouteOptions {
    /// `Sims3.SimIFace.Route.RouteOption`.
    pub(crate) primary: u64,
    /// `Sims3.SimIFace.Route.RouteOption2`.
    pub(crate) secondary: u64,
}

/// `RouteOption` bits that the search reads.
pub(crate) mod primary {
    pub(crate) const PASS_THROUGH_WALLS: u64 = 0x1;
    pub(crate) const BLOCKED_BY_PEOPLE: u64 = 0x4;
    pub(crate) const DISABLE_PLANNING_AS_PEDESTRIAN: u64 = 0x20;
    pub(crate) const MAKE_DYNAMIC_OBJECT_ADJUSTMENTS: u64 = 0x200;
    pub(crate) const PUSH_SIMS_AT_DESTINATION: u64 = 0x400;
    pub(crate) const DO_NOT_EMIT_DEGENERATE_ROUTES_FOR_RADIAL_RANGE_GOALS: u64 = 0x100_0000;
    pub(crate) const ALLOW_GOALS_TO_LEAVE_POOLS: u64 = 0x1000_0000;
    pub(crate) const ROUTE_AS_GHOST: u64 = 0x8000_0000;
    pub(crate) const ROUTE_AS_FLIER: u64 = 0x2_0000_0000_0000;
    pub(crate) const ROUTE_AS_SIM_WALKING_DOG: u64 = 0x4_0000_0000_0000;
    pub(crate) const ROUTE_AS_SIM_WALKING_LITTLE_DOG: u64 = 0x8_0000_0000_0000;
    pub(crate) const ROUTE_AS_SIM_LEADING_HORSE: u64 = 0x10_0000_0000_0000;
    pub(crate) const ENABLE_POND_PLANNING: u64 = 0x2000_0000_0000_0000;
}

/// `RouteOption2` bits that the search reads.
pub(crate) mod secondary {
    pub(crate) const DESTINATION_MUST_BE_IN_DEEP_WATER: u64 = 0x1;
    pub(crate) const DISABLE_PLANNING_ON_LAND: u64 = 0x4;
    pub(crate) const ROUTE_AS_SHARK: u64 = 0x20;
}

impl RouteOptions {
    /// `0x81C880`: true when the selected bank shares a bit with `mask`.
    pub(crate) fn has(self, mask: u64, secondary: bool) -> bool {
        let bank = if secondary {
            self.secondary
        } else {
            self.primary
        };
        bank & mask != 0
    }

    pub(crate) fn primary(self, mask: u64) -> bool {
        self.has(mask, false)
    }

    pub(crate) fn secondary(self, mask: u64) -> bool {
        self.has(mask, true)
    }

    /// Path type that `0x7606E0` writes to `Route+0x3C` before it asks the
    /// destinations for candidates. The first matching option wins; with
    /// none of them the route keeps its previous value.
    pub(crate) fn path_type(self, previous: u32) -> u32 {
        [
            (primary::ROUTE_AS_FLIER, false, 0x800),
            (primary::ROUTE_AS_SIM_WALKING_DOG, false, 0x900),
            (primary::ROUTE_AS_SIM_WALKING_LITTLE_DOG, false, 0xA00),
            (primary::ROUTE_AS_SIM_LEADING_HORSE, false, 0xB00),
            (secondary::ROUTE_AS_SHARK, true, 0x4400),
        ]
        .into_iter()
        .find(|&(mask, bank, _)| self.has(mask, bank))
        .map_or(previous, |(_, _, path_type)| path_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_type_takes_the_first_matching_option() {
        let options = |primary, secondary| RouteOptions { primary, secondary };
        assert_eq!(options(0, 0).path_type(7), 7);
        assert_eq!(
            options(
                primary::ROUTE_AS_FLIER | primary::ROUTE_AS_SIM_LEADING_HORSE,
                0
            )
            .path_type(0),
            0x800
        );
        assert_eq!(
            options(
                primary::ROUTE_AS_SIM_LEADING_HORSE,
                secondary::ROUTE_AS_SHARK
            )
            .path_type(0),
            0xB00
        );
        assert_eq!(options(0, secondary::ROUTE_AS_SHARK).path_type(0), 0x4400);
        // RouteOption.RouteAsShark is a secondary bit; the same primary bit is
        // DisablePlanningAsPedestrian and selects nothing.
        assert_eq!(
            options(primary::DISABLE_PLANNING_AS_PEDESTRIAN, 0).path_type(3),
            3
        );
    }

    #[test]
    fn option_test_selects_one_bank() {
        let options = RouteOptions {
            primary: 0x1000_0008_20a0_4510,
            secondary: 0x102,
        };
        assert!(options.primary(primary::PUSH_SIMS_AT_DESTINATION));
        assert!(!options.primary(primary::MAKE_DYNAMIC_OBJECT_ADJUSTMENTS));
        assert!(options.has(0x100, true));
        assert!(!options.has(0x1, true));
        assert!(options.has(0x1_0000_0000 | 0x10, false));
    }
}
