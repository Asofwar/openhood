//! Horizontal visibility across lot boundaries.

use super::{Lot, PathWorld, PlanParams, PlanPoint, Unsupported};
use crate::route_search::{
    geometry::LotGeometry,
    planner::{portal_search::NodePoint, portal_state::PortalCheckCache, quadtree::CellWorld},
    world_candidate::Probe,
    world_lot::LotView,
};

type Xz = [f32; 2];

const EPSILON: f32 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LotCrossing {
    pub(crate) lot: Lot,
    /// None when the start is already inside this lot.
    pub(crate) entry: Option<Xz>,
    /// None when the end is still inside this lot.
    pub(crate) exit: Option<Xz>,
}

fn difference(a: Xz, b: Xz) -> Xz {
    [a[0] - b[0], a[1] - b[1]]
}

pub(crate) fn intersect(from: Xz, to: Xz, a: Xz, b: Xz) -> Option<Xz> {
    let cross = |[x, z]: Xz, [u, v]: Xz| x * v - z * u;
    let delta = difference(to, from);
    let side = difference(a, b);
    let det = cross(delta, side);
    if det.abs() < EPSILON {
        return None;
    }
    let offset = difference(a, from);
    let inverse = 1.0 / det;
    let t = cross(offset, side) * inverse;
    let u = cross(delta, offset) * inverse;
    if !(0.0..=1.0).contains(&t) || !(0.0..=1.0).contains(&u) {
        return None;
    }
    Some([from[0] + delta[0] * t, from[1] + delta[1] * t])
}

fn advance(from: Xz, to: Xz) -> Xz {
    if from == to {
        return to;
    }
    let [dx, dz] = difference(to, from);
    let [x, z] = [dx, dz].map(f64::from);
    let scale = (f64::from(EPSILON) / (x * x + z * z).sqrt()) as f32;
    [from[0] + dx * scale, from[1] + dz * scale]
}

fn edges(lot: &LotView, from: Xz, to: Xz) -> impl Iterator<Item = Xz> {
    let corners = lot.corners();
    (0..4).filter_map(move |i| intersect(from, to, corners[i], corners[(i + 1) % 4]))
}

/// The saved world contains the footprints but not their spatial bucket order.
pub(crate) fn crossing(
    lots: &[LotView],
    from: Xz,
    to: Xz,
) -> Result<Option<LotCrossing>, Unsupported> {
    let inside = |lot: &LotView, [x, z]: Xz| lot.contains(lot.local([x, 0.0, z]));
    let mut containing = lots.iter().filter(|lot| inside(lot, from));
    let (lot, entry) = if let Some(lot) = containing.next() {
        if containing.next().is_some() {
            return Err(Unsupported);
        }
        (lot, None)
    } else {
        let mut closest = None;
        let mut distance = f32::MAX;
        let mut tied = false;
        for lot in lots {
            for at in edges(lot, from, to) {
                let [dx, dz] = difference(at, from);
                let square = dx * dx + dz * dz;
                if square < distance {
                    closest = Some((lot, Some(at)));
                    distance = square;
                    tied = false;
                } else if square == distance && closest.is_some_and(|(l, _)| l.id != lot.id) {
                    tied = true;
                }
            }
        }
        if tied {
            return Err(Unsupported);
        }
        let Some(hit) = closest else { return Ok(None) };
        hit
    };
    let exit = if inside(lot, to) {
        None
    } else {
        let start = entry.map_or(from, |at| advance(at, to));
        edges(lot, start, to).next().filter(|p| *p != to)
    };
    Ok(Some(LotCrossing {
        lot: Lot {
            id: lot.id,
            special: lot.special,
            houseboat: lot.houseboat,
            submerged: lot.submerged,
        },
        entry,
        exit,
    }))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ray {
    pub(crate) mask: u32,
    pub(crate) permit_obstacles: bool,
}

impl Ray {
    pub(crate) fn clear_lot(
        self,
        world: &impl PathWorld,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        if from.level != to.level {
            return Ok(false);
        }
        world.lot_ray(lot, from, to, params, self.permit_obstacles)
    }

    pub(crate) fn clear(
        self,
        world: &impl PathWorld,
        from: PlanPoint,
        to: PlanPoint,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        let goal = [to.x, to.z];
        let mut at = [from.x, from.z];
        let outside = |a, b| world.world_ray(self.mask, a, b, 0.25, 1.0, params);
        loop {
            let Some(hit) = world.crossing(at, goal)? else {
                return outside(at, goal);
            };
            let on_border = |[x, z]: Xz| PlanPoint {
                x,
                z,
                level: i32::from(hit.lot.special),
            };
            let start = if let Some(entry) = hit.entry {
                if !outside(at, entry)? {
                    return Ok(false);
                }
                on_border(entry)
            } else {
                PlanPoint {
                    x: at[0],
                    z: at[1],
                    level: from.level,
                }
            };
            let end = hit.exit.map_or(to, on_border);
            if !self.clear_lot(world, hit.lot.id, start, end, params)? {
                return Ok(false);
            }
            let Some(exit) = hit.exit.filter(|p| *p != goal) else {
                return Ok(true);
            };
            let next = advance(exit, goal);
            if next == at {
                return Err(Unsupported);
            }
            at = next;
        }
    }
}

pub(crate) fn clear_ray(
    world: &impl PathWorld,
    from: PlanPoint,
    to: PlanPoint,
    params: &PlanParams,
) -> Result<bool, Unsupported> {
    Ray {
        mask: 0x7d,
        permit_obstacles: false,
    }
    .clear(world, from, to, params)
}

pub(crate) fn corridor_blocked(
    geometry: &LotGeometry,
    cache: &PortalCheckCache,
    from: PlanPoint,
    to: PlanPoint,
    radius: f32,
) -> Result<bool, Unsupported> {
    if from.level != to.level {
        return Ok(true);
    }
    let level = from.level;
    let probe = Probe::segment([from.x, from.z], [to.x, to.z], radius);
    probe.try_visit(geometry, level, cache, |[x, z]| {
        let cell = geometry
            .tree_cell(NodePoint { x, z, level }, cache)?
            .ok_or(Unsupported)?;
        Ok(!matches!(cell.class, 0 | 1 | 13))
    })
}

/// The endpoints are local to the lot. The caller supplies catalog lookups
/// for the object selectors that require them in obstacle mode.
pub(crate) fn lot_ray(
    geometry: &LotGeometry,
    cache: &PortalCheckCache,
    from: PlanPoint,
    to: PlanPoint,
    permit_obstacles: bool,
    mut protected: impl FnMut(u64) -> Result<bool, Unsupported>,
) -> Result<bool, Unsupported> {
    if from.level != to.level {
        return Ok(false);
    }
    let level = from.level;
    let probe = Probe::segment([from.x, from.z], [to.x, to.z], 0.0001);
    if permit_obstacles {
        let mut clear = true;
        for (selector, owner) in geometry.active_footprints_in(level, probe, false, cache)? {
            clear &= match selector {
                1 => !protected(owner)?,
                3 | 9 | 10 | 12 | 13 | 20 | 22 | 23 | 31 => true,
                _ => false,
            };
        }
        return Ok(clear);
    }

    let cost = |p: PlanPoint| -> Result<f32, Unsupported> {
        let position = NodePoint {
            x: p.x,
            z: p.z,
            level,
        };
        Ok(geometry
            .cell(position, cache)?
            .map_or(f32::MAX, |cell| cell.cost))
    };
    let (start, end) = (cost(from)?, cost(to)?);
    if start == f32::MAX || end == f32::MAX {
        return Ok(false);
    }
    let mut peak = None::<f32>;
    probe.try_visit(geometry, level, cache, |[x, z]| {
        let cell = geometry
            .tree_cell(NodePoint { x, z, level }, cache)?
            .ok_or(Unsupported)?;
        let value = if cell.class > 1 { f32::MAX } else { cell.cost };
        peak = Some(peak.map_or(value, |max| max.max(value)));
        Ok(false)
    })?;
    Ok(peak.is_some_and(|value| start >= value || end >= value))
}

#[cfg(test)]
mod tests {
    use super::super::{
        clear_ray, crossing, lot_ray, test_world::World, PlanParams, PlanPoint, Ray, Unsupported,
    };
    use super::{LotView, PortalCheckCache};
    use crate::route_search::{geometry::tests::Fixture, world_lot::tests::lot_package};

    fn lot() -> LotView {
        LotView::read(&lot_package(0.0, [0; 2]), 0x77).unwrap()
    }

    fn point(x: f32, level: i32) -> PlanPoint {
        PlanPoint { x, z: 1.0, level }
    }

    #[test]
    fn near_parallel_segments_are_rejected_before_projection() {
        use super::super::intersect;
        let cross = |z: f32| intersect([0.0, 0.0], [1.0, 0.0], [0.5, -z], [0.5, z]);
        assert_eq!(cross(0.004_f32), None);
        assert_eq!(cross(0.005), Some([0.5, 0.0]));
    }

    #[test]
    fn an_exterior_ray_enters_then_leaves_the_same_lot() {
        let result = crossing(&[lot()], [-1.0, 1.0], [3.0, 1.0])
            .unwrap()
            .unwrap();
        assert_eq!(result.lot.id, 0x77);
        assert_eq!(result.entry, Some([0.0, 1.0]));
        assert_eq!(result.exit, Some([2.0, 1.0]));
        assert_eq!(crossing(&[lot()], [-1.0, 3.0], [3.0, 3.0]).unwrap(), None);
    }

    #[test]
    fn an_inside_endpoint_includes_the_border_and_keeps_its_floor() {
        let result = crossing(&[lot()], [0.0, 1.0], [2.0, 1.0]).unwrap().unwrap();
        assert_eq!(result.entry, None);
        assert_eq!(result.exit, None);
        let world = World {
            lots: vec![lot()],
            lot_clear: true,
            ..World::default()
        };
        let params = PlanParams::default();
        assert_eq!(
            clear_ray(&world, point(0.0, 0), point(2.0, 1), &params),
            Ok(false)
        );
        assert!(world.inside.borrow().is_empty());
        assert_eq!(
            clear_ray(&world, point(1.0, 2), point(2.0, 2), &params),
            Ok(true)
        );
        assert_eq!(
            *world.inside.borrow(),
            [(0x77, point(1.0, 2), point(2.0, 2), false)]
        );
        assert!(world.outside.borrow().is_empty());
    }

    #[test]
    fn special_lot_uses_floor_one_and_resumes_just_past_the_edge() {
        let mut view = lot();
        view.special = true;
        let world = World {
            lots: vec![view],
            world_clear: true,
            lot_clear: true,
            ..World::default()
        };
        let ray = Ray {
            mask: 0x59,
            permit_obstacles: true,
        };
        assert_eq!(
            ray.clear(
                &world,
                point(-1.0, 7),
                point(3.0, 8),
                &PlanParams::default()
            ),
            Ok(true)
        );
        assert_eq!(
            *world.inside.borrow(),
            [(0x77, point(0.0, 1), point(2.0, 1), true)]
        );
        assert_eq!(
            *world.outside.borrow(),
            [
                (0x59, [-1.0, 1.0], [0.0, 1.0], 0.25, 1.0),
                (0x59, [2.01, 1.0], [3.0, 1.0], 0.25, 1.0),
            ]
        );
    }

    #[test]
    fn a_blocked_world_section_short_circuits_local_queries() {
        let world = World {
            lots: vec![lot()],
            lot_clear: true,
            ..World::default()
        };
        assert_eq!(
            clear_ray(
                &world,
                point(-1.0, 0),
                point(1.0, 0),
                &PlanParams::default()
            ),
            Ok(false)
        );
        assert!(world.inside.borrow().is_empty());
        assert_eq!(world.outside.borrow()[0].0, 0x7d);
        assert_eq!(
            crossing(&[lot(), lot()], [1.0, 1.0], [3.0, 1.0]),
            Err(Unsupported)
        );
    }

    fn at(x: f32) -> PlanPoint {
        PlanPoint {
            x,
            z: -0.5,
            level: -1,
        }
    }

    #[test]
    fn an_interior_expensive_cell_blocks_only_the_cheaper_endpoints() {
        let mut f = Fixture::default();
        let expensive = f.shape(3, 1, 1, 6.0, 0);
        let floor = f.shape(7, 10, 0, 1.0, 0);
        f.leaf(0, &[(expensive, 2), (floor, u64::MAX)]);
        let g = f.geometry();
        let cache = PortalCheckCache::default();
        let cast = |x1, x2| {
            lot_ray(&g, &cache, at(x1), at(x2), false, |_| {
                panic!("no catalog check")
            })
        };
        assert_eq!(cast(-0.5, 1.5), Ok(false));
        assert_eq!(cast(-0.5, 0.5), Ok(true));
        assert_eq!(cast(0.5, 1.5), Ok(true));
        assert_eq!(cast(-0.5, -1.5), Ok(false));
    }

    #[test]
    fn corridor_applies_its_radius_to_classes_and_allows_thirteen() {
        let mut f = Fixture::default();
        let wall = f.shape(3, 1, 8, 1.0, 0);
        let open = f.shape(3, 13, 13, 1.0, 0);
        f.leaf(0, &[(wall, 2), (open, 1)]);
        let geometry = f.geometry();
        let cache = PortalCheckCache::default();
        let blocked =
            |radius| super::super::corridor_blocked(&geometry, &cache, at(-0.75), at(-0.2), radius);
        assert_eq!(blocked(0.125), Ok(false));
        assert_eq!(blocked(0.25), Ok(true));
    }

    #[test]
    fn an_open_tunnel_still_counts_as_a_footprint_in_obstacle_mode() {
        use crate::route_search::planner::tunnels::{TunnelFootprint, TUNNEL};
        let mut f = Fixture::default();
        let floor = f.shape(7, 10, 0, 1., 0);
        f.leaf(0x00ff_fff8, &[(floor, u64::MAX)]);
        let g = f.geometry();
        let mut cache = PortalCheckCache::default();
        let cast = |cache: &PortalCheckCache| {
            lot_ray(&g, cache, at(-0.5), at(0.5), true, |_| {
                panic!("no catalog check")
            })
        };
        assert_eq!(cast(&cache), Ok(true));
        cache.footprints.push(TunnelFootprint {
            id: 501,
            lot_id: 73,
            level: -1,
            kind: TUNNEL,
            polygon: [[0., -0.52], [0.04, -0.52], [0.04, -0.48], [0., -0.48]],
            cost: 2.,
            class: 0,
        });
        assert_eq!(cast(&cache), Ok(false));
        cache.ignored.push(501);
        assert_eq!(cast(&cache), Ok(true));
    }

    #[test]
    fn obstacle_mode_uses_owner_catalog_only_for_kind_one() {
        let mut f = Fixture::default();
        let item = f.shape(3, 1, 8, 1.0, 0);
        let alternate = f.shape(3, 13, 8, 1.0, 0);
        f.leaf(0, &[(item, 1), (alternate, 2)]);
        let g = f.geometry();
        let cache = PortalCheckCache::default();
        let mut seen = Vec::new();
        assert_eq!(
            lot_ray(&g, &cache, at(-0.5), at(0.5), true, |id| {
                seen.push(id);
                Ok(false)
            }),
            Ok(true)
        );
        assert_eq!(seen, [101]);
        assert_eq!(
            lot_ray(&g, &cache, at(-0.5), at(0.5), true, |_| Ok(true)),
            Ok(false)
        );
        assert_eq!(
            lot_ray(&g, &cache, at(-0.5), at(0.5), true, |_| Err(Unsupported)),
            Err(Unsupported)
        );
    }
}
