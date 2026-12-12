//! Boundary contacts, entrance substitution and the cost of lot exits.

use super::{
    super::path::{LotExit, LotExits, Waypoint},
    add, distance, dot,
    preferences::{Tuning, ENTRANCE, FAR, SHORT, SUBSTITUTE},
    ray::Segment,
    scale, sub, Point,
};
use crate::{
    road_network::{normalized, quick_sort},
    route_plan::Unsupported,
};

const PREPARED: u32 = 0x10;
const CHOOSE_OWN: u32 = 0x40;
pub(super) const LOOK_OTHER: u32 = 0x100;
pub(super) const LOOK_OWN: u32 = 0x200;
const PENALTY: f32 = 100_000.;

pub(super) struct Ranking {
    pub(super) tuning: Tuning,
    /// Own end first, even when ranking the goal's exits.
    pub(super) points: [Point; 2],
    pub(super) options: [u32; 2],
}

fn squared(a: Point, b: Point) -> f32 {
    let v = sub(a, b);
    dot(v, v)
}

fn length(v: Point) -> f64 {
    distance(v, [0.; 2])
}

fn position(side: &LotExits, index: Option<u16>) -> Option<Point> {
    let index = index?;
    side.exits
        .iter()
        .find(|exit| exit.portal == index)
        .map(|exit| exit.point)
}

/// The first intersected edge in corner order supplies the reference point.
/// Return the earliest portal at the minimum squared distance.
fn boundary(
    side: &LotExits,
    ray: Segment,
    corners: [Point; 4],
    options: u32,
    clear: &impl Fn(Point, Point, i32) -> Result<bool, Unsupported>,
) -> Result<Option<u16>, Unsupported> {
    let Some(hit) =
        (0..4).find_map(|i| ray.intersection(Segment(corners[i], corners[(i + 1) % 4])))
    else {
        return Ok(None);
    };
    Ok(nearest(side, hit, options, 0., clear)?.map(|exit| exit.portal))
}

/// The boundary pass requires an exact match when the distance bit is set.
/// A local route can instead provide its configured squared-distance limit.
pub(super) fn nearest(
    side: &LotExits,
    hit: Point,
    options: u32,
    limit: f32,
    clear: impl Fn(Point, Point, i32) -> Result<bool, Unsupported>,
) -> Result<Option<LotExit>, Unsupported> {
    let mut selected = None;
    let mut best = f32::MAX;
    for exit in &side.exits {
        if exit.cost >= PENALTY {
            continue;
        }
        let d = squared(exit.point, hit);
        if options & 0x40 != 0 && d > limit
            || options & 4 != 0 && !clear(exit.point, hit, side.level)?
        {
            continue;
        }
        if d < best {
            best = d;
            selected = Some(*exit);
        }
    }
    Ok(selected)
}

impl Ranking {
    pub(super) fn boundaries(
        &self,
        here: &mut LotExits,
        there: &mut LotExits,
        corners: impl Fn(u64) -> Result<[Point; 4], Unsupported>,
        clear: impl Fn(Point, Point, i32) -> Result<bool, Unsupported>,
    ) -> Result<(), Unsupported> {
        if here.flags & PREPARED != 0 {
            return Ok(());
        }
        let [a, b] = self.points;
        if let Some(lot) = here.lot {
            here.boundary = boundary(here, Segment(a, b), corners(lot)?, self.options[0], &clear)?;
        }
        if let Some(lot) = there.lot {
            there.boundary =
                boundary(there, Segment(b, a), corners(lot)?, self.options[1], &clear)?;
        }
        match (
            position(here, here.boundary),
            position(there, there.boundary),
        ) {
            (Some(x), Some(y)) => {
                let d = length(sub(x, y)) as f32;
                here.min_other = d;
                there.min_other = d;
            }
            (Some(x), None) => here.min_other = distance(x, b) as f32,
            (None, Some(y)) => there.min_other = length(sub(y, a)) as f32,
            _ => {}
        }
        let d = if self.tuning.use_boundary {
            here.min_other
        } else {
            distance(a, b) as f32
        };
        let flags = if d < self.tuning.short_distance {
            PREPARED | SHORT
        } else {
            PREPARED
        };
        here.flags = (here.flags & !SHORT) | flags;
        there.flags = (there.flags & !SHORT) | flags;
        Ok(())
    }

    /// An extra entrance can become preferred without clearing the original.
    pub(super) fn entrance(
        &self,
        side: &mut LotExits,
        [width, depth]: Point,
        require_main: bool,
        area: impl FnOnce() -> Result<u16, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let short = side.flags & SHORT != 0;
        let allow_switch = short && self.options[0] & 0x20 == 0;
        if allow_switch && self.tuning.reverse {
            side.flags &= !CHOOSE_OWN;
        }
        let force = require_main && side.flags & ENTRANCE != 0 && side.main.is_some();
        side.flags &= !(SUBSTITUTE | FAR);
        if !force && self.options[0] & 1 == 0 {
            return Ok(false);
        }
        let main = position(side, side.main).filter(|_| side.flags & ENTRANCE != 0);
        let half = width.max(depth) * 0.5;
        let threshold = if main.is_some() && !short && area()? != side.area {
            PENALTY
        } else {
            half * half
        };
        let nonzero = |p: &Point| p[0].abs() > f32::EPSILON || p[1].abs() > f32::EPSILON;
        let main = main.filter(nonzero);
        let candidate = position(side, side.boundary)
            .filter(|_| !force && allow_switch)
            .filter(nonzero);
        let [here, there] = self.points;
        let base = if side.flags & CHOOSE_OWN != 0 {
            here
        } else {
            there
        };
        let selected = if let Some(alt) = candidate.filter(|&alt| {
            main.map_or(true, |p| {
                squared(base, alt) < squared(base, p) && squared(alt, p) >= squared(alt, here)
            })
        }) {
            side.flags |= SUBSTITUTE;
            if let Some(exit) = side
                .exits
                .iter_mut()
                .find(|e| Some(e.portal) == side.boundary)
            {
                exit.main = true;
            }
            Some(alt)
        } else {
            main
        };
        if selected.is_some_and(|p| squared(here, p) > threshold) {
            side.flags |= FAR;
        }
        Ok(force)
    }
}

/// Water and connected-land criteria for one endpoint. The unknown component
/// sentinel is also used when the endpoint lies in a live water region.
#[derive(Clone, Copy)]
pub(super) struct Water {
    pub(super) region: u8,
    pub(super) component: u8,
}

pub(super) struct Access {
    pub(super) shore: bool,
    pub(super) wet: bool,
    pub(super) component: u8,
}

impl Water {
    fn accepts(self, flags: u32, hit: bool, exit: Access) -> bool {
        if exit.shore && self.component != u8::MAX {
            return flags & LOOK_OTHER != 0 && !hit && exit.wet;
        }
        (exit.wet || self.region == 0) && (exit.shore || exit.component == self.component)
    }
}

/// Perpendicular distance to the segment, with the two end projections
/// evaluated in the precision used for each branch of the route search.
fn detour(p: Point, [a, b]: [Point; 2]) -> f64 {
    let delta = sub(b, a);
    let rel = sub(p, a);
    let projection = dot(rel, delta);
    if projection <= 0. {
        return length(rel);
    }
    let norm = dot(delta, delta);
    if projection > norm {
        return distance(p, b);
    }
    length(sub(p, add(a, scale(delta, projection / norm))))
}

fn direction([x, z]: Point) -> Point {
    let [x, _, z] = normalized([x, 0., z]);
    [x, z]
}

/// Rotate local +Z, then discard its vertical component.
fn facing([x, y, z, w]: [f32; 4]) -> Point {
    direction([2. * (y * w + z * x), 1. - 2. * (x * x + y * y)])
}

impl Ranking {
    pub(super) fn score(
        &self,
        here: &mut LotExits,
        there: &mut LotExits,
        force: bool,
        rotation: Option<[f32; 4]>,
        water: Option<Water>,
        access: impl Fn(&LotExit) -> Result<Access, Unsupported>,
    ) -> Result<Waypoint, Unsupported> {
        let forward = rotation.map(facing);
        let mut accepted = false;
        for exit in &mut here.exits {
            let mut cost = if here.flags & CHOOSE_OWN != 0 {
                exit.own
            } else {
                exit.other
            };
            if let Some(forward) = forward {
                let toward = direction(sub(exit.point, self.points[0]));
                cost += (1. - dot(forward, toward)) * 100.;
            }
            cost = (f64::from(cost) + 2. * detour(exit.point, self.points)) as f32;
            if let Some(water) = water {
                if water.accepts(here.flags, accepted, access(exit)?) {
                    accepted = true;
                } else {
                    cost *= 2.;
                }
            }
            if !self
                .tuning
                .prefers(here.flags, self.options[0], force, exit)
            {
                cost += PENALTY;
            }
            exit.cost = cost;
        }
        if here.flags & LOOK_OTHER != 0 && accepted {
            there.flags |= LOOK_OWN;
        }
        let mut order: Vec<_> = (0..here.exits.len()).collect();
        let costs: Vec<_> = here.exits.iter().map(|exit| exit.cost).collect();
        quick_sort(&mut order, &costs);
        here.exits = order.into_iter().map(|i| here.exits[i]).collect();
        Ok(here.exits.first().ok_or(Unsupported)?.waypoint)
    }
}

#[cfg(test)]
#[path = "closest_tests.rs"]
mod tests;
