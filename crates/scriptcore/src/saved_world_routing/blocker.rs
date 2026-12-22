use std::collections::HashSet;

use oh_formats::lot_routing::{LotPlacement, ObjectShape};

use super::SavedWorldRouting;
use crate::route_search::planner::world_blockers::within;

impl SavedWorldRouting {
    // The saved geometry can rule out an obstruction. Proving a hit also
    // requires the quadtree cell filters and all the collision priorities.
    pub(crate) fn blocker_clear(
        &self,
        segment: [[f32; 2]; 2],
        floor: i32,
        ignored: [u64; 2],
    ) -> bool {
        if !segment.iter().flatten().all(|value| value.is_finite()) {
            return false;
        }
        let [start, end] = segment;
        // An owner that left its saved place may stand here on any floor.
        if self.misplaced().any(|(owner, reach)| {
            !ignored.contains(&owner)
                && reach.map_or(true, |reach| within(reach.center, start, end, reach.lot))
        }) {
            return false;
        }
        let mut lots = self
            .lots
            .iter()
            .filter(|lot| lot.contains_world_xz([start[0], 0.0, start[1]]));
        let Some(lot) = lots.next() else {
            return false;
        };
        if lots.next().is_some() {
            return false;
        }
        let Some(segment) = local_segment(lot, segment) else {
            return false;
        };
        let Some(spaces) = self.shape_spaces.get(&lot.id()) else {
            return false;
        };
        let Some(level) = spaces.levels.iter().find(|level| level.floor == floor) else {
            return false;
        };
        let mut candidates: HashSet<_> = level
            .candidates
            .iter()
            .copied()
            .filter(|&index| {
                !spaces.geometry.owner(index).is_some_and(|owner| {
                    owner != 0
                        && (ignored.contains(&owner)
                            || self.owner_removed(owner)
                            || self.misplaced.contains_key(&owner)
                            || self.moved_levels.contains_key(&owner))
                })
            })
            .collect();
        // An owner registered on another level is on that one instead, and
        // the saved tree does not name a shape that has moved into the lot.
        let shifts = self.floor_shifts(lot.id());
        for space in &spaces.levels {
            for index in space.entries.iter().map(|entry| entry.geometry_id) {
                let Some(shape) = spaces.geometry.shape(index) else {
                    continue;
                };
                let owner = shape.owner;
                let moved = self.outlines.contains_key(&(lot.id(), shape.index));
                let shift = shifts.get(&owner).copied().or(moved.then_some(0));
                if !ignored.contains(&owner)
                    && !self.owner_removed(owner)
                    && !self.misplaced.contains_key(&owner)
                    && shift.is_some_and(|by| space.floor.checked_add(by) == Some(floor))
                {
                    candidates.insert(shape.index);
                }
            }
        }
        // A changed footprint invalidates the saved contours of its owner.
        if candidates.iter().any(|&index| {
            spaces
                .geometry
                .owner(index)
                .is_some_and(|owner| self.stale_shapes.contains(&owner))
        }) {
            return false;
        }
        if candidates.is_empty() {
            return true;
        }
        spaces
            .geometry
            .object_shapes()
            .filter(|shape| candidates.remove(&shape.index))
            .all(|shape| match self.outlines.get(&(lot.id(), shape.index)) {
                Some(outline) => misses_outline(segment, shape, outline),
                None => misses_cached_shape(segment, shape),
            })
            && candidates.is_empty()
    }
}

fn local_segment(lot: &LotPlacement, segment: [[f32; 2]; 2]) -> Option<[[f32; 2]; 2]> {
    let [min_x, min_z, max_x, max_z] = lot.local_bounds();
    let width = max_x - 0.5;
    let depth = max_z - 0.5;
    if min_x != -0.5 || min_z != -0.5 || width.fract() != 0.0 || depth.fract() != 0.0 {
        return None;
    }
    let local = segment.map(|[x, z]| {
        let [x, _, z] = lot.world_to_local([x, 0.0, z]);
        [x, z]
    });
    local
        .iter()
        .all(|&[x, z]| 0.0 < x && x < width && 0.0 < z && z < depth)
        .then_some(local)
}

/// Tests a footprint-rebuilt outline, widened by the rebuild tolerance.
fn misses_outline(segment: [[f32; 2]; 2], shape: &ObjectShape, outline: &[Vec<[f32; 2]>]) -> bool {
    let mut points = outline.iter().flatten();
    let Some(&[x, z]) = points.next() else {
        return true;
    };
    let pad = super::OUTLINE_TOLERANCE;
    let mut bounds = [x - pad, z - pad, x + pad, z + pad];
    for &[x, z] in points {
        bounds = [
            bounds[0].min(x - pad),
            bounds[1].min(z - pad),
            bounds[2].max(x + pad),
            bounds[3].max(z + pad),
        ];
    }
    misses_bounds(segment, shape, bounds, outline)
}

fn misses_cached_shape(segment: [[f32; 2]; 2], shape: &ObjectShape) -> bool {
    let Some(group) = shape.groups.first().filter(|group| group.cached) else {
        return false;
    };
    if group.contours.iter().all(Vec::is_empty) {
        return true;
    }
    misses_bounds(segment, shape, group.bounds, &group.contours)
}

fn misses_bounds(
    segment: [[f32; 2]; 2],
    shape: &ObjectShape,
    bounds: [f32; 4],
    contours: &[Vec<[f32; 2]>],
) -> bool {
    let clearance = if shape.flags & 0x0200_0000 != 0 {
        shape.clearance
    } else {
        0.0
    };
    if !clearance.is_finite() || clearance < 0.0 {
        return false;
    }
    let [min_x, min_z, max_x, max_z] = bounds;
    if !bounds.iter().all(|value| value.is_finite())
        || !contours
            .iter()
            .flatten()
            .all(|[x, z]| (min_x..=max_x).contains(x) && (min_z..=max_z).contains(z))
    {
        return false;
    }
    let [[start_x, start_z], [end_x, end_z]] = segment;
    start_x.max(end_x) < min_x - clearance
        || start_x.min(end_x) > max_x + clearance
        || start_z.max(end_z) < min_z - clearance
        || start_z.min(end_z) > max_z + clearance
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot_routing::ShapeGroup;

    #[test]
    fn rules_out_separated_contours_and_keeps_possible_hits_unresolved() {
        let mut shape = ObjectShape {
            index: 1,
            lot: 2,
            owner: 3,
            flags: 0,
            clearance: 0.25,
            level_offset: 0,
            options: 0,
            groups: vec![ShapeGroup {
                contours: vec![vec![[2.0, 2.0], [3.0, 2.0], [3.0, 3.0], [2.0, 3.0]]],
                bounds: [2.0, 2.0, 3.0, 3.0],
                cached: true,
            }],
        };
        let near = [[1.0, 1.75], [4.0, 1.75]];
        assert!(misses_cached_shape(near, &shape));
        assert!(!misses_cached_shape([[1.0, 2.0], [4.0, 2.0]], &shape));
        shape.flags = 0x0200_0000;
        assert!(!misses_cached_shape(near, &shape));
        assert!(misses_cached_shape([[1.0, 1.5], [4.0, 1.5]], &shape));
        shape.groups[0].cached = false;
        assert!(!misses_cached_shape([[1.0, 1.5], [4.0, 1.5]], &shape));
    }

    #[test]
    fn widens_rebuilt_outlines_and_treats_an_empty_one_as_clear() {
        let shape = ObjectShape {
            index: 1,
            lot: 2,
            owner: 3,
            flags: 0,
            clearance: 0.0,
            level_offset: 0,
            options: 0,
            groups: Vec::new(),
        };
        let outline = vec![vec![[2.0, 2.0], [3.0, 2.0], [3.0, 3.0]]];
        assert!(misses_outline([[1.0, 1.95], [4.0, 1.95]], &shape, &outline));
        assert!(!misses_outline(
            [[1.0, 1.99], [4.0, 1.99]],
            &shape,
            &outline
        ));
        assert!(misses_outline([[2.5, 2.5], [2.6, 2.6]], &shape, &[]));
        assert!(!misses_cached_shape([[1.0, 1.95], [4.0, 1.95]], &shape));
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 save and installed world"]
    fn clears_a_saved_level_without_quadtree_candidates() -> anyhow::Result<()> {
        use crate::save_slot::IndexedSaveSlot;
        use crate::saved_native_reader::{routing_blocker_check_2d, SavedNativeReader};
        use oh_world::native_objects::NativeObjects;
        use std::{env, path::PathBuf};

        let path = PathBuf::from(
            env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD"),
        );
        let slot = IndexedSaveSlot::open(path.parent().expect("saved world directory"))?;
        let routing = SavedWorldRouting::open(&slot)?;
        let mut checked = 0;
        let mut example = None;
        for lot in &routing.lots {
            let Some(spaces) = routing.shape_spaces.get(&lot.id()) else {
                continue;
            };
            let [_, _, max_x, max_z] = lot.local_bounds();
            let [x, _, z] = lot.local_to_world([max_x * 0.5, 0.0, max_z * 0.5]);
            let segment = [[x, z], [x, z]];
            if routing
                .lots
                .iter()
                .filter(|other| other.contains_world_xz([x, 0.0, z]))
                .count()
                != 1
            {
                continue;
            }
            for level in spaces
                .levels
                .iter()
                .filter(|level| level.candidates.is_empty())
            {
                assert!(routing.blocker_clear(segment, level.floor, [0; 2]));
                example = Some(([x, z], level.floor));
                checked += 1;
            }
        }
        assert_eq!(checked, 41);
        let ([x, z], floor) = example.expect("a saved floor without candidates");
        let mut point = [0; 8];
        point[..4].copy_from_slice(&x.to_le_bytes());
        point[4..].copy_from_slice(&z.to_le_bytes());
        let world = NativeObjects::from_saved([])?;
        let reader = SavedNativeReader::mount(
            world,
            [],
            vec![],
            0,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        assert_eq!(
            routing_blocker_check_2d([point; 2], [floor; 2], [0; 2], [0; 2]),
            0
        );
        assert!(reader.unsupported_calls()?.is_empty());
        assert_eq!(
            routing_blocker_check_2d([point; 2], [floor; 2], [4, 0], [0; 2]),
            8
        );
        assert_eq!(
            routing_blocker_check_2d([point; 2], [floor, floor + 1], [0; 2], [0; 2]),
            8
        );
        assert_eq!(
            routing_blocker_check_2d([point; 2], [floor; 2], [0, 1], [0; 2]),
            8
        );
        let mut unknown_point = point;
        unknown_point[..4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert_eq!(
            routing_blocker_check_2d([point, unknown_point], [floor; 2], [0; 2], [0; 2]),
            8
        );
        assert_eq!(
            reader.unsupported_calls()?["RouteManager_RoutingBlockerCheck2d"],
            4
        );
        Ok(())
    }
}
