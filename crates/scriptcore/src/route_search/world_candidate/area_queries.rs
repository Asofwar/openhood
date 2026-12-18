//! Lot queries of the own-area placement test that need the search world.
//!
//! See `docs/scriptcore/WorldPlacement.md`, section «Собственные области объекта».

use super::{SavedSearchWorld, Unsupported};
use crate::route_search::planner::world_grid::{bounds, point_inside};
use oh_dbpf::Tgi;
use oh_formats::{lot, types};

type Point = [f32; 2];

impl SavedSearchWorld<'_> {
    /// Room of one sector in definition `kind`. A sector outside the grid
    /// reads as no room.
    pub(crate) fn sector_room(
        &self,
        lot: u64,
        tile: [i32; 2],
        level: i32,
        sector: usize,
        kind: u32,
    ) -> Result<i16, Unsupported> {
        let grids = self.grids(lot)?;
        let grid = grids.room_grid(kind)?;
        let Ok(layer) = u32::try_from(i64::from(level) - i64::from(grids.lowest)) else {
            return Ok(0);
        };
        Ok(grid.room_in_sector(tile, layer, sector).unwrap_or(0))
    }

    /// Wall graph segments on `level` that end inside `polygon` or come
    /// within a millimetre of its edges. The margin makes the count a
    /// superset of the original crossing test, whose tolerance is unknown.
    pub(crate) fn area_wall_hits(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<usize, Unsupported> {
        let key = Tgi {
            type_id: types::LOT_WALL,
            group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
            instance: lot,
        };
        let entry = self
            .package
            .entries()
            .iter()
            .find(|e| e.tgi == key)
            .ok_or(Unsupported)?;
        let bytes = self.package.read(entry).map_err(|_| Unsupported)?;
        let graph = lot::parse_walls(&bytes).map_err(|_| Unsupported)?;
        let limits = bounds(polygon).ok_or(Unsupported)?;
        let mut hits = 0;
        for edge in &graph.edges {
            let [a, b] = edge.vertices.map(|v| graph.vertices.get(&v));
            let (Some(a), Some(b)) = (a, b) else {
                return Err(Unsupported);
            };
            if a.floor != level || b.floor != level {
                continue;
            }
            if touches(polygon, limits, [a.position, b.position]) {
                hits += 1;
            }
        }
        Ok(hits)
    }
}

fn distance([px, pz]: Point, [a, b]: [Point; 2]) -> f32 {
    let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
    let length = dx * dx + dz * dz;
    let t = if length > 0. {
        (((px - a[0]) * dx + (pz - a[1]) * dz) / length).clamp(0., 1.)
    } else {
        0.
    };
    let [x, z] = [a[0] + t * dx - px, a[1] + t * dz - pz];
    (x * x + z * z).sqrt()
}

fn segments_meet(p: [Point; 2], q: [Point; 2]) -> bool {
    let side = |[a, b]: [Point; 2], c: Point| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let [s1, s2] = [side(p, q[0]), side(p, q[1])];
    let [s3, s4] = [side(q, p[0]), side(q, p[1])];
    (s1 > 0.) != (s2 > 0.) && (s3 > 0.) != (s4 > 0.)
}

fn touches(polygon: &[Point], [left, top, right, bottom]: [f32; 4], segment: [Point; 2]) -> bool {
    const MARGIN: f32 = 0.001;
    let [a, b] = segment;
    if a[0].max(b[0]) < left - MARGIN
        || a[0].min(b[0]) > right + MARGIN
        || a[1].max(b[1]) < top - MARGIN
        || a[1].min(b[1]) > bottom + MARGIN
    {
        return false;
    }
    if point_inside(polygon, a) || point_inside(polygon, b) {
        return true;
    }
    polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .any(|(&p, &q)| {
            segments_meet([p, q], segment)
                || [
                    distance(p, segment),
                    distance(q, segment),
                    distance(a, [p, q]),
                    distance(b, [p, q]),
                ]
                .into_iter()
                .any(|d| d < MARGIN)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_segments_touch_when_crossing_inside_or_grazing_the_outline() {
        let square = [[0., 0.], [2., 0.], [2., 2.], [0., 2.]];
        let limits = bounds(&square).unwrap();
        assert!(touches(&square, limits, [[1., -1.], [1., 3.]]));
        assert!(touches(&square, limits, [[0.5, 0.5], [1.5, 0.5]]));
        assert!(touches(&square, limits, [[2., -1.], [2., 3.]]));
        assert!(!touches(&square, limits, [[2.01, -1.], [2.01, 3.]]));
        assert!(!touches(&square, limits, [[3., 3.], [4., 4.]]));
    }
}
