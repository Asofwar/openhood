//! Find shore positions for an actor looking at a water point.
use super::{between, boundary, flooded, tile, LotPoint, SavedSearchWorld, Unsupported, Water};
use crate::{
    road_network::RoadPlace,
    route_search::planner::{
        job::{GoalRecord, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord},
        path::{segments::orientation, PathWorld},
    },
};

type Point = [f32; 2];

fn polar([x, z]: Point, index: i32) -> Point {
    let steps = (index + 1) / 2 * if index % 2 == 0 { 1 } else { -1 };
    let (s, c) = (f64::from(steps) * f64::from(std::f32::consts::FRAC_PI_6)).sin_cos();
    [
        (f64::from(x) * c - f64::from(z) * s) as f32,
        (f64::from(x) * s + f64::from(z) * c) as f32,
    ]
}

fn along([x, z]: Point, [u, v]: Point, t: f32) -> Point {
    [x + u * t, z + v * t]
}

fn ring(seed: u32, r: i32) -> impl Iterator<Item = [i32; 2]> {
    // Starts at one of the eight compass bearings. Diagonal starts
    // change radii at the matching corner, axial starts on the next row.
    (0..8 * r).map(move |i| {
        let step = (i + if seed & 1 == 0 { 1 } else { 0 }) % (8 * r);
        let u = step % (2 * r);
        let p = match step / (2 * r) {
            0 => [r, r - u],
            1 => [r - u, -r],
            2 => [-r, u - r],
            _ => [u - r, r],
        };
        let [mut x, mut z] = p;
        for _ in 0..(seed.div_ceil(2) % 4) {
            [x, z] = [z, -x]
        }
        [x, z]
    })
}

fn place([x, z]: Point, y: f32, [dx, dz]: Point) -> Result<RoadPlace, Unsupported> {
    Ok(RoadPlace {
        position: [x, y, z],
        rotation: orientation([dx, 0., dz, 0.]).ok_or(Unsupported)?,
    })
}

impl SavedSearchWorld<'_> {
    fn shore_routable(&self, [x, z]: Point) -> Result<bool, Unsupported> {
        if !self.inside_world(x, z, true)? {
            return Ok(false);
        }
        let routing = self.routing.ok_or(Unsupported)?;
        if x >= 0.
            && z >= 0.
            && routing
                .bounds
                .value([x.floor() as usize, z.floor() as usize])
                .is_some_and(|b| b >= 128)
        {
            return Ok(self.lot_containing(x, z)?.is_some());
        }
        Ok(true)
    }

    /// If the landing has no exterior component the origin must reach
    /// it by an internal route in this same lot.
    fn accessible(&self, lot: u64, from: Point, to: Point) -> Result<bool, Unsupported> {
        let params = PlanParams::default();
        let goal = PlanPoint {
            x: to[0],
            z: to[1],
            level: 0,
        };
        if !self.reached_exits(lot, &params, goal, true)?.is_empty() {
            return Ok(true);
        }
        let call = PlanCall {
            params: &params,
            starts: &[StartRecord {
                x: from[0],
                z: from[1],
                height: -999.,
                ..Default::default()
            }],
            goals: &[GoalRecord {
                x: goal.x,
                z: goal.z,
                ..Default::default()
            }],
            goal,
            weight: 0.,
            flags: 0,
            mode: 0,
        };
        Ok(self
            .portal_path(lot, &call, PlanOutput::Plan)?
            .answer
            .status
            == 0)
    }

    fn shore_crossing(
        &self,
        target: &Water<'_>,
        from: Point,
        origin: Point,
        delta: Point,
        length: f32,
        reach: f32,
    ) -> Result<Option<RoadPlace>, Unsupported> {
        let [dx, dz] = delta;
        if dx == 0. && dz == 0. {
            return Ok(None);
        }
        let unit =
            (1. / (f64::from(dx) * f64::from(dx) + f64::from(dz) * f64::from(dz)).sqrt()) as f32;
        let shift = |p| along(p, [dx * unit, dz * unit], reach);
        let step = if length > 0.01 {
            (1. / length).clamp(0.001, 1.)
        } else {
            1.
        };
        let mut t = step;
        let mut previous = origin;
        let mut submerged = true;
        for _ in 0..length.ceil() as usize {
            let mut p @ [x, z] = along(origin, delta, t);
            let wet = match *target {
                Water::Ocean(level) => self.ground_sample(p, 0, true, false, false)? < level,
                Water::Pond(id) => self.pond_at(x, z, true)?.is_some_and(|(i, _)| i == id),
                Water::Lot(lot) => {
                    let local = lot.local([x, 0., z]);
                    if !lot.contains(local) {
                        break;
                    }
                    flooded(lot, local)?
                        || self.ground_sample(p, 0, true, false, false)?
                            < self.sea_level.unwrap_or(-100.)
                }
                Water::Pool(lot, level) => {
                    lot.pool_covers_sector(tile(lot.local([x, 0., z])), level, 15)?
                }
            };
            if !submerged || wet {
                submerged = wet;
                previous = p;
            } else {
                let approved = match *target {
                    Water::Ocean(_) | Water::Pond(_) => self.shore_routable(previous)?,
                    Water::Lot(lot) | Water::Pool(lot, _) => {
                        if matches!(target, Water::Lot(_)) {
                            let prior = along(origin, delta, t - step);
                            if let Some(edge) = boundary(lot, p, prior)? {
                                p = between(p, prior, edge)
                            }
                        }
                        let candidate = shift(p);
                        if self.accessible(lot.id, from, candidate)? {
                            previous = candidate;
                            true
                        } else {
                            false
                        }
                    }
                };
                if approved {
                    let point = shift(previous);
                    let y = self.ground_sample(point, 0, true, false, false)?;
                    let [a, b] = if previous == origin {
                        [origin[0] - p[0], origin[1] - p[1]]
                    } else {
                        [previous[0] - origin[0], previous[1] - origin[1]]
                    };
                    return place(point, y, [-a, -b]).map(Some);
                }
            }
            t += step;
        }
        Ok(None)
    }

    /// For a pool or a flooded lot, look outward from the target in square
    /// rings. At most one point on each storey may be returned per ring.
    fn raised_shores(
        &self,
        target: Water<'_>,
        to: [f32; 3],
        count: usize,
        points: &mut Vec<RoadPlace>,
    ) -> Result<(), Unsupported> {
        let (lot, pool) = match target {
            Water::Lot(lot) => (lot, false),
            Water::Pool(lot, _) => (lot, true),
            _ => return Ok(()),
        };
        let here = lot.local(to);
        let draw = u64::from(crate::random::clock_seed()) * 0x41c6_4e6d + 0x3039;
        let seed = ((draw >> 16) as u32) >> 29;
        for r in 1..=6 {
            let mut found = 0_u8;
            for [i, j] in ring(seed, r) {
                let p = LotPoint {
                    x: here.x + i as f32,
                    z: here.z + j as f32,
                    ..here
                };
                if !lot.contains(p) {
                    continue;
                }
                let at = tile(p);
                let valid = if pool {
                    matches!(lot.foundation_kind(at, 0)?, Some(3 | 6))
                } else {
                    flooded(lot, p)?
                        || self.ground_sample([here.x, here.z], 0, true, false, false)?
                            < self.sea_level.unwrap_or(-100.)
                };
                if !valid {
                    continue;
                }
                for level in 1..=3 {
                    if lot.shore_floor(at, level)? {
                        break;
                    }
                    if found & (1 << level) != 0 {
                        continue;
                    }
                    for [u, v] in ring(seed, 1) {
                        let near = LotPoint {
                            x: p.x + u as f32,
                            z: p.z + v as f32,
                            ..p
                        };
                        let floor = tile(near);
                        if !lot.contains(near) || !lot.shore_floor(floor, level)? {
                            continue;
                        }
                        let point @ [x, z] = lot.world_xz(floor.map(|v| v as f32));
                        let y = self.ground_sample(point, level, true, false, false)?;
                        if [x, z] == [to[0], to[2]] {
                            continue;
                        }
                        points.push(place(point, y, [x - to[0], z - to[2]])?);
                        if points.len() == count {
                            return Ok(());
                        }
                        found |= 1 << level;
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn shore_places(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        count: u32,
        raised: bool,
        flags: u32,
    ) -> Result<Vec<RoadPlace>, Unsupported> {
        let mut points = Vec::new();
        if count == 0 || !from.into_iter().chain(to).all(f32::is_finite) {
            return Ok(points);
        }
        let Some(target) = self.selected_water(to, true)? else {
            return Ok(points);
        };
        let [dx, dy, dz] = [0, 1, 2].map(|i| from[i] - to[i]);
        let length = (dz * dz + dy * dy + dx * dx).sqrt();
        if !length.is_finite() {
            return Ok(points);
        }
        let reach = super::reach(flags)?;
        let count = count as usize;
        for index in 0..12 {
            let delta = polar([dx, dz], index);
            if let Some(hit) = self.shore_crossing(
                &target,
                [from[0], from[2]],
                [to[0], to[2]],
                delta,
                length,
                reach,
            )? {
                points.push(hit)
            }
            if raised && points.len() < count {
                self.raised_shores(target, to, count, &mut points)?;
            }
            if points.len() == count {
                break;
            }
        }
        Ok(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outward_bearings_alternate_sides_of_the_starting_ray() {
        assert_eq!(polar([2., 0.], 0), [2., 0.]);
        assert!((polar([2., 0.], 1)[1] + 1.).abs() < 0.00001);
        assert!((polar([2., 0.], 2)[1] - 1.).abs() < 0.00001);
        assert!((polar([2., 0.], 11)[0] + 2.).abs() < 0.00001);
    }
    #[test]
    fn every_ring_walks_the_perimeter_exactly_once() {
        for r in 1..=6 {
            for seed in 0..8 {
                let tiles = ring(seed, r).collect::<std::collections::BTreeSet<_>>();
                assert_eq!(tiles.len(), 8 * r as usize);
                assert!(tiles.iter().all(|[x, z]| x.abs().max(z.abs()) == r));
            }
        }
        assert_eq!(ring(0, 2).next(), Some([2, 1]));
        assert_eq!(ring(1, 2).next(), Some([2, -2]));
        assert_eq!(ring(2, 2).next(), Some([1, -2]));
    }
}
