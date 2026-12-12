//! Rectangular exclusions for shoreline links, separate from contour costs.

use std::collections::BTreeMap;

use super::WorldGrid;

#[derive(Clone, Debug, Default)]
pub(crate) struct BlockedCells(BTreeMap<u32, i8>);

impl BlockedCells {
    // Lookups use key presence, even when overlapping registrations wrap.
    pub(crate) fn contains(&self, cell: &u32) -> bool {
        self.0.contains_key(cell)
    }

    pub(crate) fn insert(&mut self, cell: u32) {
        let count = self.0.entry(cell).or_default();
        *count = count.wrapping_add(1);
    }

    fn remove(&mut self, cell: u32) {
        if let Some(count) = self.0.get_mut(&cell) {
            *count = count.wrapping_sub(1);
            if *count <= 0 {
                self.0.remove(&cell);
            }
        }
    }
}

impl WorldGrid {
    pub(crate) fn block_bounds(&mut self, bounds: [f32; 4]) {
        self.update_bounds(bounds, BlockedCells::insert);
    }

    pub(crate) fn clear_bounds(&mut self, bounds: [f32; 4]) {
        self.update_bounds(bounds, BlockedCells::remove);
    }

    // WorldBlockers has already checked both corners against the world.
    // Unlike point addressing, these coordinates are scaled before truncation.
    fn update_bounds(&mut self, bounds: [f32; 4], update: fn(&mut BlockedCells, u32)) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let [x0, z0, x1, z1] = [0, 1, 2, 3].map(|i| {
            let delta = f64::from(bounds[i]) - f64::from(self.origin[i % 2]);
            (delta * 0.25) as i64 as u32
        });
        for z in z0..=z1 {
            for x in x0..=x1 {
                update(
                    &mut self.blocked,
                    z.wrapping_mul(self.width).wrapping_add(x),
                );
            }
        }
    }
}
