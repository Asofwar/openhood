//! Spatial index of the lots eligible for a route point.

use std::collections::HashMap;

use super::super::{world::SavedSearchWorld, world_lot::LotView};

const SIDE: i32 = 16;

struct Bounds {
    lo: [i32; 2],
    hi: [i32; 2],
}

impl Bounds {
    fn of(lot: &LotView, origin: [f32; 2]) -> Self {
        let corners = lot.corners();
        let axis = |index: usize| {
            let values = corners.map(|corner| corner[index]);
            let min = values.into_iter().fold(f32::INFINITY, f32::min).floor();
            let max = values.into_iter().fold(f32::NEG_INFINITY, f32::max).ceil();
            [min, max].map(|limit| (limit as i32).wrapping_sub(origin[index] as i32) / SIDE)
        };
        let [x0, x1] = axis(0);
        let [z0, z1] = axis(1);
        Self {
            lo: [x0, z0],
            hi: [x1, z1],
        }
    }

    fn contains(&self, [x, z]: [i32; 2]) -> bool {
        self.lo[0] <= x && x <= self.hi[0] && self.lo[1] <= z && z <= self.hi[1]
    }
}

/// Both lookup modes retain the order of the hierarchy, including overlaps.
#[derive(Default)]
pub(crate) struct LotCells {
    origin: [f32; 2],
    cells: HashMap<i32, Vec<usize>>,
    scan: Vec<Bounds>,
}

fn key([x, z]: [i32; 2]) -> i32 {
    (z << 16) | x
}

impl LotCells {
    fn new(lots: &[LotView], origin: [f32; 2]) -> Self {
        let mut result = Self {
            origin,
            ..Self::default()
        };
        for (index, lot) in lots.iter().enumerate() {
            let Bounds {
                lo: [x0, z0],
                hi: [x1, z1],
            } = Bounds::of(lot, origin);
            // An untrusted LDES may declare huge dimensions. Above the usual
            // rotated 64 m lot, keep range tests instead of expanding cells.
            if x1 - x0 > 8 || z1 - z0 > 8 {
                return Self {
                    origin,
                    scan: lots.iter().map(|lot| Bounds::of(lot, origin)).collect(),
                    ..Self::default()
                };
            }
            for x in x0..=x1 {
                for z in z0..=z1 {
                    result.cells.entry(key([x, z])).or_default().push(index);
                }
            }
        }
        result
    }

    fn near(&self, point: [f32; 2]) -> impl Iterator<Item = usize> + '_ {
        // The probe keeps the fractional origin. Only the lot insertion above
        // truncates the origin to whole metres before dividing.
        let cell = [0, 1]
            .map(|i| ((f64::from(point[i]) - f64::from(self.origin[i])) / f64::from(SIDE)) as i32);
        let indexed = self.cells.get(&key(cell)).into_iter().flatten().copied();
        let scanned = self
            .scan
            .iter()
            .enumerate()
            .filter_map(move |(index, bounds)| bounds.contains(cell).then_some(index));
        indexed.chain(scanned)
    }
}

impl SavedSearchWorld<'_> {
    pub(in crate::route_search) fn lots_near(
        &self,
        x: f32,
        z: f32,
    ) -> impl Iterator<Item = &LotView> {
        let cells = self.cells.get_or_init(|| {
            let bounds = self.candidate.sources.extents;
            #[cfg(native_stubs)]
            let bounds = bounds.or_else(|| self.routing.and_then(|routing| routing.extents));
            let origin = bounds.map_or([0., 0.], |[x, z, _, _]| [x, z]);
            LotCells::new(&self.lots, origin)
        });
        cells.near([x, z]).map(|i| &self.lots[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;

    #[test]
    fn rotated_corners_and_large_lots_keep_input_order() {
        let package = lot_package(0., [0; 2]);
        let mut rotated = LotView::read(&package, 0x77).unwrap();
        rotated.origin = [16.1, 5., 16.1];
        rotated.sin = 1.;
        rotated.cos = 0.;
        let mut other = LotView::read(&package, 0x77).unwrap();
        other.origin = [16., 5., 16.];
        let mut lots = [rotated, other];
        for width in [2, 1_000_000] {
            lots[1].width = width;
            let cells = LotCells::new(&lots, [0.; 2]);
            let ids = |point| cells.near(point).collect::<Vec<_>>();
            assert_eq!(ids([16., 15.]), vec![0]);
            assert_eq!(ids([16., 16.]), vec![0, 1]);
            assert!(ids([15.5, 16.]).is_empty());
        }
    }
}
