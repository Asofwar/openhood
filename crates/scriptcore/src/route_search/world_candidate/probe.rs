//! Tests shared by the lot footprint queries.

use crate::{
    route_plan::Unsupported,
    route_search::{
        geometry::{Level, LotGeometry, Node},
        planner::portal_state::PortalCheckCache,
    },
};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
struct Square {
    min: [f32; 2],
    side: f32,
}

impl Square {
    fn child(self, q: usize) -> Self {
        let side = self.side * 0.5;
        let [x, z] = self.min;
        Self {
            min: [x + (q & 1) as f32 * side, z + (q >> 1) as f32 * side],
            side,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Probe<'a> {
    /// Counterclockwise convex placement outline in lot coordinates.
    Convex(&'a [[f32; 2]]),
    Rect {
        min: [f32; 2],
        max: [f32; 2],
    },
    Circle {
        at: [f32; 2],
        radius: f32,
    },
    Segment {
        start: [f32; 2],
        half_delta: [f32; 2],
        radius: f32,
    },
}

impl Probe<'_> {
    pub(crate) fn rect(min: [f32; 2], max: [f32; 2]) -> Self {
        Self::Rect { min, max }
    }

    pub(crate) fn circle(at: [f32; 2], radius: f32) -> Self {
        Self::Circle { at, radius }
    }

    pub(crate) fn segment(start: [f32; 2], end: [f32; 2], radius: f32) -> Self {
        let half_delta = std::array::from_fn(|i| (end[i] - start[i]) * 0.5);
        Self::Segment {
            start,
            half_delta,
            radius,
        }
    }

    fn touches(self, square: Square) -> bool {
        let half = square.side * 0.5;
        let [x, z] = square.min.map(|v| f64::from(v) + f64::from(half));
        match self {
            Self::Convex(polygon) => {
                let Some([min_x, min_z, max_x, max_z]) =
                    crate::route_search::planner::world_grid::bounds(polygon)
                else {
                    return false;
                };
                if !Self::rect([min_x, min_z], [max_x, max_z]).touches(square) {
                    return false;
                }
                // In addition to the two box axes test the outward normal
                // of each edge. A shared corner still intersects the box.
                let half = f64::from(half);
                super::contours::edges(polygon).all(|([bx, bz], [ax, az])| {
                    let dx = f64::from(bx - ax);
                    let dz = f64::from(bz - az);
                    (x - f64::from(ax)) * dz - (z - f64::from(az)) * dx
                        <= half * (dx.abs() + dz.abs())
                })
            }
            Self::Rect { min, max } => {
                let [sx, sz] = square.min;
                max[0] >= sx
                    && sx + square.side >= min[0]
                    && max[1] >= sz
                    && f64::from(sz) + f64::from(square.side) >= f64::from(min[1])
            }
            Self::Circle { at, radius } => {
                let dx = (x - f64::from(at[0])).abs() as f32;
                let dz = (z - f64::from(at[1])).abs();
                if dx > half + radius || dz > f64::from(half + radius) {
                    return false;
                }
                let dz = dz as f32;
                if dx < half || dz < half {
                    return true;
                }
                let [ax, az] = [dx - half, dz - half];
                ax * ax + az * az < radius * radius
            }
            Self::Segment {
                start,
                half_delta,
                radius,
            } => {
                let [dx, dz] = half_delta.map(f64::from);
                let [ax, az] = [x - f64::from(start[0]) - dx, z - f64::from(start[1]) - dz];
                let extent = f64::from(half + radius);
                ax.abs() <= extent + dx.abs()
                    && az.abs() <= extent + dz.abs()
                    && (ax * dz - az * dx).abs() <= extent * (dx.abs() + dz.abs())
            }
        }
    }

    /// Three more quadtree subdivisions select the bits of one leaf.
    fn mask(self, square: Square) -> u64 {
        fn bits(probe: Probe, square: Square, stride: u32) -> u64 {
            let mut covered = 0;
            for q in 0..4 {
                let child = square.child(q);
                if probe.touches(child) {
                    let bit = ((q & 1) + 8 * (q >> 1)) as u32 * stride;
                    let mask = if stride == 1 {
                        1
                    } else {
                        bits(probe, child, stride / 2)
                    };
                    covered |= mask << bit;
                }
            }
            covered
        }
        bits(self, square, 4)
    }

    /// Absent children still carry their level's default class.
    fn visit_nodes(
        self,
        level: &Level,
        index: Option<usize>,
        square: Square,
        depth: u8,
        visit: &mut impl FnMut(Square, Option<&Node>) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if depth > 13 {
            return Err(Unsupported);
        }
        let node = match index {
            Some(index) => Some(level.nodes.get(index).ok_or(Unsupported)?),
            None => None,
        };
        if let Some(Node::Branch(children)) = node {
            for (q, &index) in children.iter().enumerate() {
                let child = square.child(q);
                let index = (index != 0).then_some(index as usize);
                if self.touches(child) && self.visit_nodes(level, index, child, depth + 1, visit)? {
                    return Ok(true);
                }
            }
            Ok(false)
        } else {
            visit(square, node)
        }
    }

    fn walk(
        self,
        geometry: &LotGeometry,
        level: &Level,
        mut visit: impl FnMut(Square, Option<&Node>) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let root = Square {
            min: geometry.min,
            side: geometry.side,
        };
        let index = (!level.nodes.is_empty()).then_some(0);
        if index.is_none() && !self.touches(root) {
            return Ok(false);
        }
        self.visit_nodes(level, index, root, 0, &mut visit)
    }

    /// Supplies an interior point of each touched cell, stopping on a match.
    pub(crate) fn try_visit(
        self,
        geometry: &LotGeometry,
        floor: i32,
        cache: &PortalCheckCache,
        mut visit: impl FnMut([f32; 2]) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let Some(level) = geometry.active_level(floor, cache)? else {
            return Ok(false);
        };
        self.walk(geometry, &level, |square, node| {
            let [x, z] = square.min;
            if node.is_none() {
                return visit([x + square.side * 0.5, z + square.side * 0.5]);
            }
            let size = square.side / 8.0;
            let mut mask = self.mask(square);
            while mask != 0 {
                let bit = mask.trailing_zeros();
                let center = [
                    x + (bit % 8) as f32 * size + size * 0.5,
                    z + (bit / 8) as f32 * size + size * 0.5,
                ];
                if visit(center)? {
                    return Ok(true);
                }
                mask &= mask - 1;
            }
            Ok(false)
        })
    }

    /// A level can carry extra masks for temporary tunnel shapes. Their
    /// indices need not refer to a saved entry in the level's register.
    pub(in crate::route_search) fn try_masks(
        self,
        geometry: &LotGeometry,
        level: &Level,
        mut visit: impl FnMut(u32) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        self.walk(geometry, level, |square, node| {
            let Some(Node::Leaf { range, .. }) = node else {
                return Ok(false);
            };
            let mask = self.mask(square);
            for item in level.masks.get(range.clone()).ok_or(Unsupported)? {
                if item.mask & mask != 0 && visit(item.level_index)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
}

pub(super) fn traversable(class: i8) -> bool {
    matches!(class, 0 | 1 | 13)
}

/// Keep saved results in register order. Temporary shapes have no register
/// slot and are distinguished by their selector and owner instead.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Hit {
    id: u32,
    selector: i8,
    owner: u64,
}

impl LotGeometry {
    /// Callers that need handles can only use the saved register.
    pub(crate) fn footprints_in(
        &self,
        floor: i32,
        probe: Probe,
        filtered: bool,
        cache: &PortalCheckCache,
    ) -> Result<Vec<u32>, Unsupported> {
        let Some(level) = self.level(floor) else {
            return self
                .refuse_unknown(floor, &probe, cache)
                .map(|()| Vec::new());
        };
        Ok(self
            .probe_hits(level, probe, filtered, cache)?
            .into_iter()
            .map(|hit| hit.id)
            .collect())
    }

    /// Route probes also need temporary tunnel, lock and exit contours.
    pub(in crate::route_search) fn active_footprints_in(
        &self,
        floor: i32,
        probe: Probe,
        filtered: bool,
        cache: &PortalCheckCache,
    ) -> Result<Vec<(i8, u64)>, Unsupported> {
        let Some(level) = self.active_level(floor, cache)? else {
            return self
                .refuse_unknown(floor, &probe, cache)
                .map(|()| Vec::new());
        };
        Ok(self
            .probe_hits(&level, probe, filtered, cache)?
            .into_iter()
            .map(|hit| (hit.selector, hit.owner))
            .collect())
    }

    /// Refuses near an owner whose shape on the floor is not established.
    fn refuse_unknown(
        &self,
        floor: i32,
        probe: &Probe,
        cache: &PortalCheckCache,
    ) -> Result<(), Unsupported> {
        // A bare point on the corner of a cell touches none of the masks.
        for (owner, [min_x, min_z, max_x, max_z]) in self.unknown_bounds(floor, cache) {
            let around = Square {
                min: [min_x, min_z],
                side: (max_x - min_x).max(max_z - min_z),
            };
            if probe.touches(around) {
                return Err(crate::route_search::unreadable::refuse(owner));
            }
        }
        Ok(())
    }

    /// A class-2 obstacle requires a selector 31 in the very same subcell.
    /// Work with whole bit sets so no shape is resolved 64 times per leaf.
    fn probe_hits(
        &self,
        level: &Level,
        probe: Probe,
        filtered: bool,
        cache: &PortalCheckCache,
    ) -> Result<BTreeSet<Hit>, Unsupported> {
        self.refuse_unknown(level.floor, &probe, cache)?;
        let mut found = BTreeSet::new();
        let mut conditional = Vec::new();
        probe.walk(self, level, |square, node| {
            let Some(Node::Leaf { range, .. }) = node else {
                return Ok(false);
            };
            let touched = probe.mask(square);
            let mut marked = 0u64;
            for item in level.masks.get(range.clone()).ok_or(Unsupported)? {
                let overlap = touched & item.mask;
                if overlap == 0 || self.excepts_stale(level, item.level_index, cache) {
                    continue;
                }
                let Some((entry, info)) = self.group_info(level, item.level_index, cache, false)?
                else {
                    continue;
                };
                if cache.ignored.contains(&info.owner)
                    || cache
                        .params
                        .is_some_and(|params| params.router == info.owner)
                    || ((item.level_index as usize) < level.entries.len()
                        && cache.removed_footprints.contains(&info.owner))
                {
                    continue;
                }
                let hit = Hit {
                    id: entry.geometry_id,
                    selector: info.selector,
                    owner: info.owner,
                };
                let class = match info.selector {
                    31 => {
                        marked |= overlap;
                        continue;
                    }
                    30 if cache.flags & 0x200_0000 != 0 => continue,
                    19 | 24 if cache.flags & 0x8_0000 != 0 && cache.params.is_some() => 12,
                    20 if !cache.options.is_some_and(|o| o.primary(0x1004)) => 1,
                    _ => info.class,
                };
                if filtered && class == 2 {
                    conditional.push((hit, overlap));
                } else if !filtered || !traversable(class) {
                    found.insert(hit);
                }
            }
            for (hit, mask) in conditional.drain(..) {
                if marked & mask != 0 {
                    found.insert(hit);
                }
            }
            Ok(false)
        })?;
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::geometry::tests::Fixture;

    #[test]
    fn conditional_obstacle_requires_a_marker_on_an_overlapping_bit() {
        let mut lot = Fixture::default();
        let conditional = lot.shape(3, 6, 2, 1.0, 0);
        let marker = lot.shape(3, 31, 0, 1.0, 0);
        let free = lot.shape(3, 9, 13, 1.0, 0);
        let solid = lot.shape(3, 5, 8, 1.0, 0);
        lot.leaf(
            0,
            &[
                (conditional, 0b101),
                (marker, 0b110),
                (free, 0b111),
                (solid, 0b111),
            ],
        );
        let g = lot.geometry();
        let mut cache = PortalCheckCache::default();
        let near = Probe::segment([-0.5, -0.5], [0.5, -0.5], 0.01);
        let far = Probe::segment([-0.5, -0.5], [1.5, -0.5], 0.01);
        let mut seen = Vec::new();
        assert_eq!(
            near.try_masks(&g, g.level(-1).unwrap(), |index| {
                seen.push(index);
                Ok(index == 1)
            }),
            Ok(true)
        );
        assert_eq!(seen, [0, 1]);
        assert_eq!(g.footprints_in(-1, near, true, &cache), Ok(vec![4]));
        assert_eq!(g.footprints_in(-1, near, false, &cache), Ok(vec![1, 3, 4]));
        assert_eq!(g.footprints_in(-1, far, true, &cache), Ok(vec![1, 4]));
        cache.ignored.push(102);
        assert_eq!(g.footprints_in(-1, far, true, &cache), Ok(vec![4]));
        assert_eq!(g.footprints_in(0, far, true, &cache), Ok(vec![]));
    }

    #[test]
    fn visits_cell_centers_and_stops_at_the_first_match() {
        let mut lot = Fixture::default();
        lot.leaf(0, &[]);
        let g = lot.geometry();
        let mut seen = vec![];
        let result = Probe::segment([-0.5, 0.5], [3.5, 0.5], 0.001).try_visit(
            &g,
            -1,
            &PortalCheckCache::default(),
            |at| {
                seen.push(at);
                Ok(at[0] >= 1.5)
            },
        );
        assert_eq!(result, Ok(true));
        assert_eq!(seen, [[-0.5, 0.5], [0.5, 0.5], [1.5, 0.5]]);
    }

    #[test]
    fn rectangle_counts_touching_edges_and_corners() {
        let tile = Square {
            min: [0.; 2],
            side: 8.,
        };
        assert!(Probe::rect([8., 8.], [9., 9.]).touches(tile));
        assert!(!Probe::rect([8.01, 8.], [9., 9.]).touches(tile));
        assert_eq!(Probe::rect([1., 2.], [1., 2.]).mask(tile), 0x30300);
        assert_eq!(Probe::rect([2.1, 4.1], [2.9, 4.9]).mask(tile), 1 << 34);
    }

    #[test]
    fn a_convex_placement_does_not_fill_the_corners_of_its_bounding_box() {
        let polygon = [[2.5, 1.6], [3.4, 2.5], [2.5, 3.4], [1.6, 2.5]];
        let tile = Square {
            min: [0.; 2],
            side: 8.,
        };
        let mask = Probe::Convex(&polygon).mask(tile);
        assert_eq!(mask, (1 << 10) | (7 << 17) | (1 << 26));
        let larger = [[2.5, 1.1], [3.9, 2.5], [2.5, 3.9], [1.1, 2.5]];
        assert_eq!(
            Probe::Convex(&larger).mask(tile),
            (7 << 9) | (7 << 17) | (7 << 25)
        );
    }

    #[test]
    fn circle_touches_a_side_but_excludes_a_corner_at_exact_radius() {
        let tile = Square {
            min: [0.0; 2],
            side: 8.0,
        };
        assert!(Probe::circle([9.0, 4.0], 1.0).touches(tile));
        assert!(!Probe::circle([11.0, 12.0], 5.0).touches(tile));
        assert!(Probe::circle([11.0, 12.0], 5.001).touches(tile));
        assert!(!Probe::circle([0.0, 0.0], 0.0).touches(tile));
        assert_eq!(Probe::circle([2.5, 4.5], 0.1).mask(tile), 1 << 34);
        assert_eq!(Probe::circle([1.0, 2.0], 0.1).mask(tile), 0x30300);
    }

    #[test]
    fn segment_uses_the_separating_axis_and_the_padded_box() {
        let tile = Square {
            min: [0.0; 2],
            side: 8.0,
        };
        assert!(!Probe::segment([7.0, 10.0], [10.0, 7.0], 0.49).touches(tile));
        assert!(Probe::segment([7.0, 10.0], [10.0, 7.0], 0.50).touches(tile));
        assert_eq!(
            Probe::segment([-1.0, 1.125], [8.5, 1.125], 0.0).mask(tile),
            0xff00
        );
        assert_eq!(
            Probe::segment([-1.0, 1.125], [8.5, 1.125], 0.125).mask(tile),
            0xffff
        );
        assert_eq!(
            Probe::segment([7.125, 7.125], [7.125, 7.125], 0.0).mask(tile),
            1 << 63
        );
    }
}
