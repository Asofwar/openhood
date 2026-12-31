//! Hypothetical two-object placement. Neither participant is moved, hidden,
//! or temporarily removed from the room or routing indices.
use super::super::{
    line_of_sight::{IndexItem, Shape},
    lot_queries, map_tag,
    placement::PlacementTest,
    sight, sim_shape, Reader, READERS,
};
use super::{instances, neighbours::scripted, FootprintState, ObjectFootprint};
use crate::{
    footprints,
    route_plan::Unsupported,
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_lot::LotView,
    },
};
use oh_formats::objd::Routing;
use oh_world::native_objects::{rotate_vector, NativeObjectState};
use std::borrow::Cow;

type Point = [f32; 2];

enum Decision {
    Clear,
    Block,
    Script([[f32; 4]; 4]),
}

pub(crate) fn state(
    reader: &Reader,
    id: u64,
) -> Result<Option<Cow<'_, FootprintState>>, Unsupported> {
    let read = match reader.footprints.get(&id) {
        None => return Ok(None),
        Some(ObjectFootprint::Unavailable) => return Err(Unsupported),
        Some(ObjectFootprint::Loaded(s)) => return Ok(Some(Cow::Borrowed(s))),
        Some(ObjectFootprint::Created(keys, _)) => footprints::load_created(*keys),
        Some(ObjectFootprint::Saved(s)) => footprints::load(s.clone()),
    };
    Ok(read.map_err(|_| Unsupported)?.map(Cow::Owned))
}

fn floor(c: &Routing) -> bool {
    c.object_flags & 0x10_0000 != 0 || c.build_categories & 0x4000_010a != 0
}

fn exempts(mask: u32, floor: bool, platform: bool) -> bool {
    mask & 4 != 0 || mask & 0x100 != 0 && floor || mask & 0x200 != 0 && platform
}

fn shifted(o: &NativeObjectState, c: &Routing) -> bool {
    c.object_flags & 0x400 != 0 || o.location.is_some_and(|p| p.flags & 0x20 != 0)
}

fn same_place(a: Point, b: Point, angle: f32, other: f32) -> bool {
    [a[0] - b[0], a[1] - b[1], angle - other]
        .into_iter()
        .all(|d| d.abs() <= 1. / 65536.)
}

fn wall_only(c: &Routing) -> bool {
    !floor(c) && c.build_categories & 8 == 0 && c.wall_placement & 0xc000 == 0xc000
}

fn separate_walls(a: &Routing, b: &Routing, angle: f32, facing: f32) -> bool {
    let (first, second) = (wall_only(a), wall_only(b));
    let direction = |r: f32| (r / std::f32::consts::FRAC_PI_4).round_ties_even() as i32 & 7;
    if first && second && a.build_categories & b.build_categories & 4 != 0 {
        return (direction(angle) - direction(facing)) & 3 != 0;
    }
    if floor(a)
        || floor(b)
        || (a.build_categories | b.build_categories) & 0x10000 != 0
        || a.build_categories & b.build_categories & 4 != 0
    {
        return false;
    }
    let free = |c: &Routing| c.wall_placement & 0x4000 == 0 && c.build_categories & 0xc0 == 0;
    (first && free(b)) || (second && free(a))
}

fn related(r: &Reader, first: u64, mut next: u64) -> bool {
    let mut seen = std::collections::HashSet::new();
    while seen.insert(next) {
        if first == next {
            return true;
        }
        let Some(parent) = r
            .world
            .handle_for_guid(next)
            .and_then(|h| r.world.get(h))
            .and_then(|v| v.transform?.parent)
        else {
            return false;
        };
        next = parent.guid;
    }
    true
}

fn body(
    r: &Reader,
    world: &SavedSearchWorld<'_>,
    id: u64,
    lot: &LotView,
    level: i32,
) -> Result<Vec<Point>, Unsupported> {
    let outline = body_outline(r, id, lot);
    if outline.is_empty() {
        return Ok(outline);
    }
    let pos = r.world.transform_pose(id).ok_or(Unsupported)?.position;
    if world.body_level(lot, pos)? != level {
        return Ok(vec![]);
    }
    Ok(outline)
}

/// The outline of the Sim's body on the lot, at whatever height it stands.
pub(in crate::saved_native_reader) fn body_outline(
    r: &Reader,
    id: u64,
    lot: &LotView,
) -> Vec<Point> {
    let item = sim_shape(r, id).and_then(|shape| sight::sim_record(r, id, shape));
    item.map_or_else(Vec::new, |(item, _)| outline(&item, lot))
}

/// What a body covers of the lot seen from above, however it lies: the hull
/// of the corners of its box. A capsule counts with an eight-sided ring at
/// each end of its straight part and with both its tips.
pub(in crate::saved_native_reader) fn outline(item: &IndexItem, lot: &LotView) -> Vec<Point> {
    let mut points = Vec::with_capacity(18);
    match item.shape {
        Shape::Capsule {
            radius: r,
            half_height: h,
        } => {
            let q = r * std::f32::consts::FRAC_1_SQRT_2;
            let ring = [
                [r, 0.],
                [q, q],
                [0., r],
                [-q, q],
                [-r, 0.],
                [-q, -q],
                [0., -r],
                [q, -q],
            ];
            points.extend(ring.iter().flat_map(|&[x, z]| [[x, h, z], [x, -h, z]]));
            points.extend([[0., r + h, 0.], [0., -r - h, 0.]]);
        }
        Shape::Box { half: [x, y, z] } => {
            let sides = [[x, z], [-x, z], [-x, -z], [x, -z]];
            points.extend(sides.iter().flat_map(|&[x, z]| [[x, y, z], [x, -y, z]]));
        }
    }
    let points = points
        .into_iter()
        .map(|point| {
            let [dx, dy, dz] = rotate_vector(item.rotation, point);
            let [a, b, c] = item.center;
            let p = lot.local([a + dx, b + dy, c + dz]);
            [p.x, p.z]
        })
        .collect();
    hull(points)
}

/// The corners of the convex hull in turn; empty when the points lie on one
/// line.
fn hull(mut points: Vec<Point>) -> Vec<Point> {
    fn side<'a>(points: impl Iterator<Item = &'a Point>) -> Vec<Point> {
        let mut corners: Vec<Point> = Vec::new();
        for &p in points {
            while let [.., a, b] = corners[..] {
                if (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0. {
                    break;
                }
                corners.pop();
            }
            corners.push(p);
        }
        // The other side begins with the last point.
        corners.pop();
        corners
    }
    points.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
    let mut corners = side(points.iter());
    corners.extend(side(points.iter().rev()));
    if corners.len() < 3 {
        corners.clear();
    }
    corners
}

struct Pair<'a> {
    r: &'a Reader,
    lot: &'a LotView,
    a: &'a NativeObjectState,
    b: &'a NativeObjectState,
    source: Routing,
    target: Option<Routing>,
    test: PlacementTest<'a>,
    base: i32,
    heading: f32,
    y: f32,
}

impl Pair<'_> {
    fn broad_phase(&self, other: &Routing) -> bool {
        let (a, b) = (&self.source, other);
        let different = shifted(self.a, a) != shifted(self.b, b);
        if !different && (a.wall_placement | b.wall_placement) & 0x403f == 0 {
            return true;
        }
        let (Ok(first), Ok(second), Some(pose)) = (
            map_tag::local_bounds(self.r, self.a),
            map_tag::local_bounds(self.r, self.b),
            self.r.world.transform_pose(self.b.guid),
        ) else {
            return true;
        };
        let [x, z] = self.lot.world_xz(self.test.local);
        let (s, c) = (self.test.angle + self.heading).sin_cos();
        let [lo, hi] = map_tag::transformed(first, |[u, v, w]| {
            [x + c * u + s * w, self.y + v, z + c * w - s * u]
        });
        let [other_lo, other_hi] = map_tag::transformed(second, |p| pose.transform_point(p));
        if different && (hi[1] < other_lo[1] || other_hi[1] < lo[1]) {
            return false;
        }
        [0, 2]
            .into_iter()
            .all(|i| hi[i] > other_lo[i] && other_hi[i] > lo[i])
    }

    fn decision(&self, level: i32) -> Result<Decision, Unsupported> {
        if !self.b.spatial.sim && !(scripted(self.r, self.a.guid) && scripted(self.r, self.b.guid))
        {
            return Ok(Decision::Block);
        }
        let [x, z] = self.lot.world_xz(self.test.local);
        let (s, c) = (self.test.angle + self.heading).sin_cos();
        let y = self
            .lot
            .floor_at(self.lot.local([x, self.y, z]), level, false)?;
        Ok(Decision::Script([
            [c, 0., -s, 0.],
            [0., 1., 0., 0.],
            [s, 0., c, 0.],
            [x, y, z, 1.],
        ]))
    }

    fn contour(
        &self,
        world: &SavedSearchWorld<'_>,
        outline: &[Point],
        mask: u32,
        level: i32,
    ) -> Result<Decision, Unsupported> {
        let Some(limits) = bounds(outline) else {
            return Ok(Decision::Clear);
        };
        if mask & 4 != 0 || self.lot.layer(level).is_none() {
            return Ok(Decision::Clear);
        }
        let intersects =
            |other: &[Point]| bounds(other).is_some_and(|b| overlap(outline, limits, other, b));
        if self.b.spatial.sim {
            if !shifted(self.a, &self.source)
                && intersects(&body(self.r, world, self.b.guid, self.lot, level)?)
            {
                return self.decision(level);
            }
            return Ok(Decision::Clear);
        }
        let (Some(other), Some(p)) = (self.target.as_ref(), self.b.location) else {
            return Ok(Decision::Clear);
        };
        let platform = other.build_categories & 4 != 0;
        if exempts(mask, floor(other), platform) {
            return Ok(Decision::Clear);
        }
        let same = self.a.catalog.is_some() && self.a.catalog == self.b.catalog;
        let angle = if crate::saved_native_reader::keeps_angle(p) {
            state(self.r, self.b.guid)?
                .and_then(|s| s.angle)
                .unwrap_or_default()
        } else {
            world.placement_angle(self.b.guid, self.lot.id, self.heading)?
        };
        let aligned = same_place(self.test.local, [p.x, p.z], self.test.angle, angle);
        if mask & 0x80 != 0 && same {
            let flags = other.build_categories;
            return Ok(
                if flags & 0x20000 != 0 && !aligned
                    || flags & 0x40000 != 0 && (!aligned || p.level == self.base)
                {
                    Decision::Block
                } else {
                    Decision::Clear
                },
            );
        }
        if separate_walls(&self.source, other, self.test.angle, angle) || !self.broad_phase(other) {
            return Ok(Decision::Clear);
        }
        for (polygon, flags) in world.pair_outlines(self.b.guid, level)? {
            if exempts(flags, floor(&self.source), platform)
                || flags & 0x80 != 0
                    && same
                    && other.build_categories & 0x20000 != 0
                    && aligned
                    && self.test.angle == angle
            {
                continue;
            }
            if intersects(&polygon) {
                return self.decision(level);
            }
        }
        Ok(Decision::Clear)
    }

    fn query(&self, world: &SavedSearchWorld<'_>) -> Result<Decision, Unsupported> {
        let id = self.a.guid;
        let source = state(self.r, id)?;
        if self.a.spatial.sim && !source.as_ref().is_some_and(|s| s.has_placement_area()) {
            return self.contour(world, &self.test.outline(), 0, self.base);
        }
        let Some(s) = source else {
            return Ok(Decision::Clear);
        };
        for delta in s.placement_levels(5) {
            let level = self.base.wrapping_add(i32::from(delta));
            for (points, mask, _) in s.placement_outlines(i32::from(delta), 5) {
                for points in instances(self.r, id, points) {
                    let polygon = world.hypothetical_outline(
                        id,
                        &points,
                        self.test.local,
                        self.test.angle,
                        self.a.location.map_or(0, |p| p.flags),
                    )?;
                    let result = self.contour(world, &polygon, mask, level)?;
                    if !matches!(result, Decision::Clear) {
                        return Ok(result);
                    }
                }
            }
        }
        Ok(Decision::Clear)
    }
}

/// Compare every active footprint of a proposed placement in the same lot
/// view. The live transform and the spatial indices remain untouched until
/// all native and scripted constraints accept the pose. The error names why
/// the walls refuse it.
pub(in crate::saved_native_reader) fn clear_at(
    id: u64,
    first: u64,
    pose: oh_world::native_objects::NativeTransform,
) -> Result<bool, &'static str> {
    use super::super::placement::{support_failure, wall_fit};
    const TAKEN: &str = "the place is not free";
    let Some(package) = crate::save_resource_scope::active_package().ok().flatten() else {
        return Ok(false);
    };
    let Ok((frame, _)) = crate::save_handles::lot_frame(&package, id) else {
        return Ok(false);
    };
    let Ok(readers) = READERS.lock() else {
        return Ok(false);
    };
    let Some(r) = readers.active.as_ref() else {
        return Ok(false);
    };
    let Some(a) = r.world.handle_for_guid(first).and_then(|h| r.world.get(h)) else {
        return Ok(false);
    };
    let handle = r.handle;
    let revision = r.query_revision;
    let Ok(callbacks) = lot_queries::with_world(r, Some(&package), |world| {
        let lot = world.lot(id).ok_or(Unsupported)?;
        let point = lot.local(pose.position);
        if !lot.contains(point) {
            return Ok(Err(TAKEN));
        }
        let own = wall_fit::WallObject::read(r, state(r, first)?.as_deref(), first)?;
        let on_wall = own.as_ref().is_some_and(|own| own.hangs());
        let foot = lot.local(wall_fit::foot(r, first, pose.position));
        // The tile in front of a wall does not need a floor.
        let base = lot.nearest_level(foot, !on_wall)?;
        if lot.layer(base).is_none() {
            return Ok(Err(TAKEN));
        }
        let [x, _, z] = rotate_vector(pose.rotation, [0., 0., 1.]);
        let angle = x.atan2(z) - frame.heading;
        let mut local = [point.x, point.z];
        if let Some(own) = &own {
            local = own.located(local, wall_fit::octant(angle));
            if let Some(why) = own.refusal(world, id, base, local, angle)? {
                return Ok(Err(why));
            }
        }
        let Some(areas) = state(r, first)? else {
            return Ok(Ok(Vec::new()));
        };
        let source = world.catalog(first)?.unwrap_or_default();
        let test = PlacementTest {
            lot: id,
            local,
            angle,
            options: 0,
            height: 0.,
            ignored: &[],
        };
        let (mut hits, bodies) = (Vec::new(), std::cell::OnceCell::new());
        for delta in areas.placement_levels(5) {
            let level = base.checked_add(i32::from(delta)).ok_or(Unsupported)?;
            for (points, mask, _) in areas.placement_outlines(i32::from(delta), 5) {
                for instance in instances(r, first, points) {
                    let polygon = world.hypothetical_outline(
                        first,
                        &instance,
                        test.local,
                        test.angle,
                        a.location.map_or(0, |p| p.flags),
                    )?;
                    if delta == 0
                        && !shifted(a, &source)
                        && !wall_only(&source)
                        && support_failure(lot, level, &polygon, first)?.is_some()
                    {
                        return Ok(Err(TAKEN));
                    }
                    if mask & 4 != 0 || lot.layer(level).is_none() {
                        continue;
                    }
                    if let Some(limits) = bounds(&polygon) {
                        super::neighbours::tile_sims(r, &bodies, lot, level, limits, &mut hits)?;
                        hits.extend(world.lot_placement_ids(id, &polygon, level)?);
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut callbacks = Vec::new();
        for second in hits {
            if !seen.insert(second)
                || related(r, first, second)
                || r.unmanaged.contains_key(&second)
            {
                continue;
            }
            let Some(b) = r.world.handle_for_guid(second).and_then(|h| r.world.get(h)) else {
                continue;
            };
            let target = if b.spatial.sim {
                None
            } else {
                world.catalog(second)?
            };
            let pair = Pair {
                r,
                lot,
                a,
                b,
                source,
                target,
                test,
                base,
                heading: frame.heading,
                y: pose.position[1],
            };
            match pair.query(world)? {
                Decision::Clear => {}
                Decision::Block => return Ok(Err(TAKEN)),
                Decision::Script(matrix) => callbacks.push((second, matrix)),
            }
        }
        Ok(Ok(callbacks))
    }) else {
        return Ok(false);
    };
    let callbacks = callbacks?;
    if callbacks.is_empty() {
        return Ok(true);
    }
    drop(readers);
    for (second, matrix) in callbacks {
        if !crate::script_events::allows_intersection(first, second, &matrix)
            || !READERS.lock().is_ok_and(|r| {
                r.active
                    .as_ref()
                    .is_some_and(|r| r.handle == handle && r.query_revision == revision)
            })
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn inspect(first: u64, second: u64, m: [f32; 16]) -> Option<Decision> {
    if !m.into_iter().all(f32::is_finite) {
        return None;
    }
    let package = crate::save_resource_scope::active_package().ok()??;
    let readers = READERS.lock().ok()?;
    let r = readers.active.as_ref()?;
    let a = r.world.get(r.world.handle_for_guid(first)?)?;
    let b = r.world.get(r.world.handle_for_guid(second)?)?;
    let group = r.locations.get(&second).map_or(b.group, |l| l.lot);
    let id = crate::display_levels::active()
        .filter(|&id| id != 0)
        .unwrap_or(group);
    let (frame, _) = crate::save_handles::lot_frame(&package, id).ok()?;
    lot_queries::with_world(r, Some(&package), |world| {
        let lot = world.lot(id).ok_or(Unsupported)?;
        let Some(source) = world.catalog(first)? else {
            return Ok(Decision::Clear);
        };
        let position = lot.local([m[12], m[13], m[14]]);
        if !lot.contains(position) {
            return Ok(Decision::Block);
        }
        let base = lot.nearest_level(position, true)?;
        if lot.layer(base).is_none() {
            return Ok(Decision::Block);
        }
        if related(r, first, second) || (!b.spatial.sim && group != id) {
            return Ok(Decision::Clear);
        }
        let test = PlacementTest {
            lot: id,
            local: [position.x, position.z],
            angle: m[8].atan2(m[10]) - frame.heading,
            options: 0,
            height: 0.,
            ignored: &[],
        };
        let target = if b.spatial.sim {
            None
        } else {
            world.catalog(second)?
        };
        Pair {
            r,
            lot,
            a,
            b,
            source,
            target,
            test,
            base,
            heading: frame.heading,
            y: m[13],
        }
        .query(world)
    })
    .ok()
}

pub(crate) fn test(first: u64, second: u64, matrix: Option<[f32; 16]>) -> i8 {
    // Managed exceptions may inspect or move the pair. Drop READERS before calling out.
    i8::from(match matrix.and_then(|m| inspect(first, second, m)) {
        Some(Decision::Block) => true,
        Some(Decision::Script(m)) => !crate::script_events::allows_intersection(first, second, &m),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_exemptions_are_specific_to_the_partner() {
        assert!(exempts(4, false, false));
        assert!(exempts(0x100, true, false));
        assert!(!exempts(0x100, false, true));
        assert!(exempts(0x200, false, true));
        assert!(!exempts(0x200, true, false));
    }
    #[test]
    fn all_three_pose_coordinates_must_match() {
        let d = 1. / 65536.;
        assert!(same_place([0., 0.], [d, -d], 0., d));
        assert!(!same_place([0., 0.], [d, -d], 0., d * 2.));
        assert!(!same_place([0., 0.], [d, d * 2.], 0., 0.));
        assert_eq!(test(0, 0, None), 0);
    }
}
