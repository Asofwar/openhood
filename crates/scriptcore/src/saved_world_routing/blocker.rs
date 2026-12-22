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
                            || self.settled.contains_key(&owner))
                })
            })
            .collect();
        // The saved tree does not name a shape that has moved into the lot.
        for &(_, index) in self.outlines.keys().filter(|&&(id, _)| id == lot.id()) {
            let owner = spaces.geometry.owner(index).unwrap_or_default();
            if !ignored.contains(&owner)
                && !self.owner_removed(owner)
                && level.entries.iter().any(|entry| entry.geometry_id == index)
            {
                candidates.insert(index);
            }
        }
        for (owner, settled) in self.settled.iter() {
            if settled.lot == lot.id()
                && settled.on_floor(floor)
                && !ignored.contains(owner)
                && !self.owner_removed(*owner)
                && !settled
                    .shape()
                    .is_some_and(|s| misses_cached_shape(segment, s))
            {
                return false;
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
