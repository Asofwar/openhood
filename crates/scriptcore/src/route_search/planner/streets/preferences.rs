//! Preferences for routes crossing the boundary of a lot.

use super::super::{path::LotExit, settings};
use crate::route_plan::Unsupported;

// The per-side availability bits differ from the route's preference bits.
pub(super) const ROAD: u32 = 1;
pub(super) const SIDEWALK: u32 = 2;
pub(super) const ENTRANCE: u32 = 4;
pub(super) const SUBSTITUTE: u32 = 8;
pub(super) const SHORT: u32 = 0x20;
pub(super) const FAR: u32 = 0x80;

const SECTION: &str = "Routing : Lot Transition Tuning";

fn toggle(key: &str, default: bool) -> Result<bool, Unsupported> {
    settings::boolean(SECTION, key, default)
}

pub(super) fn check_footprints() -> Result<bool, Unsupported> {
    toggle("Lot Edge Footprints Invalid GoalPoints", true)
}

pub(super) fn crossings() -> Result<bool, Unsupported> {
    toggle("Use Street Crossing Code", false)
}

fn side_options(choices: [[bool; 3]; 2], edge: f32) -> ([u32; 2], f32) {
    let [start, goal] = choices.map(|[entrance, road, sidewalk]| {
        u32::from(entrance) | (u32::from(road) << 1) | (u32::from(sidewalk) << 8)
    });
    ([0x10 | start, 8 | goal], edge * edge + edge)
}

pub(super) fn options() -> Result<([u32; 2], f32), Unsupported> {
    Ok(side_options(
        [
            [
                toggle("StartLot Prefer Entrance", true)?,
                toggle("StartLot Prefer Roads", true)?,
                toggle("StartLot Prefer SW", true)?,
            ],
            [
                toggle("GoalLot Prefer Entrance", true)?,
                toggle("GoalLot Prefer Roads", true)?,
                toggle("GoalLot Prefer SW", true)?,
            ],
        ],
        settings::number(SECTION, "Near Lot Edge", 2.)?,
    ))
}

pub(super) struct Tuning {
    pub(super) short_distance: f32,
    ignore_short: u32,
    ignore_short_far: u32,
    ignore_long_far: bool,
    pub(super) reverse: bool,
    road_first: bool,
    entrance_first: bool,
    pub(super) use_boundary: bool,
}

impl Tuning {
    pub(super) fn load() -> Result<Self, Unsupported> {
        let mask = |road, sidewalk, entrance| {
            (u32::from(road) * ROAD)
                | (u32::from(sidewalk) * SIDEWALK)
                | (u32::from(entrance) * ENTRANCE)
        };
        Ok(Self {
            short_distance: settings::number(SECTION, "ShortPath Distance Threshold", 25.)?,
            ignore_short: mask(
                toggle("ShortPath Always Ignore Roads", false)?,
                toggle("ShortPath Always Ignore SW", true)?,
                toggle("ShortPath Always Ignore Entrance", false)?,
            ),
            ignore_short_far: mask(
                toggle("ShortPath Ignore Road Far From Entrance", false)?,
                toggle("ShortPath Ignore SW Far From Entrance", true)?,
                toggle("ShortPath Ignore Entrance Far From Entrance", true)?,
            ),
            ignore_long_far: toggle("LongPath Ignore Entrance Far From Entrance", true)?,
            reverse: toggle("ShortPath Reverse Initial Choices", true)?,
            road_first: toggle("Prefer SW Only If No Road", true)?,
            entrance_first: toggle("Entrance Preferred Over Road", true)?,
            use_boundary: toggle("Use New ShortPath Calculation", false)?,
        })
    }

    /// A missed preference adds one penalty regardless of how many tests failed.
    pub(super) fn prefers(&self, flags: u32, options: u32, force: bool, exit: &LotExit) -> bool {
        if force && !exit.main {
            return false;
        }
        let short = flags & SHORT != 0;
        let far = flags & FAR != 0;
        let ignored = |bits| {
            short
                && (self.ignore_short & bits == bits || far && self.ignore_short_far & bits == bits)
        };
        let matches = options & 2 != 0 && exit.road || options & 0x100 != 0 && exit.sidewalk;
        let streets = flags & (ROAD | SIDEWALK);
        if streets != 0 && !(self.entrance_first && exit.main) {
            let street_ok = if self.road_first && streets & ROAD != 0 {
                exit.road || ignored(ROAD)
            } else {
                matches
                    || streets == ROAD && options & 2 == 0
                    || streets == SIDEWALK && options & 0x100 == 0
                    || ignored(streets)
            };
            if !street_ok {
                return false;
            }
        }
        let entrances = flags & (ENTRANCE | SUBSTITUTE);
        if entrances == 0 || exit.main || options & 1 == 0 || !self.entrance_first && streets != 0 {
            return true;
        }
        if short {
            ignored(ENTRANCE) || entrances == SUBSTITUTE && matches
        } else {
            far && self.ignore_long_far
        }
    }
}

#[cfg(test)]
pub(super) const TUNING: Tuning = Tuning {
    short_distance: 9.,
    ignore_short: 0,
    ignore_short_far: 0,
    ignore_long_far: false,
    reverse: false,
    road_first: false,
    entrance_first: false,
    use_boundary: false,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_options_keep_distinct_direction_bits_and_include_the_edge_term() {
        assert_eq!(
            side_options([[false, true, true], [true, false, false]], 1.5),
            ([0x112, 9], 3.75),
        );
    }

    #[test]
    fn either_street_matches_until_roads_have_priority() {
        let walk = LotExit {
            sidewalk: true,
            ..Default::default()
        };
        let flags = ROAD | SIDEWALK;
        assert!(TUNING.prefers(flags, 0x102, false, &walk));
        assert!(!TUNING.prefers(flags, 2, false, &walk));
        let tune = Tuning {
            road_first: true,
            ignore_short_far: ROAD,
            ..TUNING
        };
        assert!(!tune.prefers(flags, 0x102, false, &walk));
        assert!(!tune.prefers(flags | SHORT, 0x102, false, &walk));
        assert!(tune.prefers(flags | SHORT | FAR, 0x102, false, &walk));
    }

    #[test]
    fn both_ignores_must_come_from_the_same_rule() {
        let plain = LotExit::default();
        let flags = ROAD | SIDEWALK | SHORT | FAR;
        let mixed = Tuning {
            ignore_short: ROAD,
            ignore_short_far: SIDEWALK,
            ..TUNING
        };
        assert!(!mixed.prefers(flags, 0x102, false, &plain));
        let together = Tuning {
            ignore_short_far: ROAD | SIDEWALK,
            ..mixed
        };
        assert!(together.prefers(flags, 0x102, false, &plain));
    }

    #[test]
    fn entrance_priority_force_and_substitute_are_separate() {
        let road = LotExit {
            road: true,
            ..Default::default()
        };
        let main = LotExit {
            main: true,
            ..Default::default()
        };
        let flags = ROAD | ENTRANCE;
        assert!(TUNING.prefers(flags, 3, false, &road));
        assert!(!TUNING.prefers(flags, 3, true, &road));
        assert!(!TUNING.prefers(flags, 3, false, &main));
        let tune = Tuning {
            entrance_first: true,
            ignore_long_far: true,
            ..TUNING
        };
        assert!(tune.prefers(flags, 3, false, &main));
        assert!(!tune.prefers(flags, 3, false, &road));
        assert!(tune.prefers(flags | FAR, 3, false, &road));
        assert!(!tune.prefers(flags | FAR | SHORT, 3, false, &road));
        assert!(tune.prefers(ROAD | SUBSTITUTE | SHORT, 3, false, &road));
        assert!(!tune.prefers(flags | SUBSTITUTE | SHORT, 3, false, &road));
    }
}
