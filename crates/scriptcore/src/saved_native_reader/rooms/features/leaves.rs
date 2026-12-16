//! Ground leaf amounts share the ordinary floor feature cells. A script
//! can clear a leaf patch without disturbing puddles or scorch marks.
use super::{mounted, query, Grid, LEAVES};
use crate::{
    rain_puddles::Part,
    route_search::world_lot::LotView,
    saved_native_reader::{lot_roster, snow},
};
use anyhow::Context;
use std::collections::BTreeMap;

/// The ground mask is sampled by whole tiles. Clip each row before
/// walking it so a corrupt scale cannot produce an unbounded iteration.
fn canopy(
    [cx, cz]: [i32; 2],
    radius: i32,
    [width, depth]: [u32; 2],
    mut emit: impl FnMut([i32; 2]),
) {
    let r = if radius < 2 { 0 } else { i64::from(radius) };
    let (cx, cz) = (i64::from(cx), i64::from(cz));
    let max_x = i64::from(width.min(64)) - 1;
    let max_z = i64::from(depth.min(64)) - 1;
    for z in (cz - r).max(0)..=(cz + r).min(max_z) {
        let half = (((r * r - (z - cz).pow(2)) as f64).sqrt() + 0.5) as i64;
        for x in (cx - half).max(0)..=(cx + half).min(max_x) {
            emit([x as i32, z as i32]);
        }
    }
}

impl Grid {
    fn add_leaves(&mut self, [x, z]: [i32; 2], count: u8, amount: f32) {
        let point = [x, z, 0];
        self.set(point, LEAVES, true, u16::MAX);
        if let Some(cell) = self.cells.as_mut().and_then(|cells| cells.get_mut(&point)) {
            let increment = (amount * 255.) as u8;
            cell.leaves = cell.leaves.saturating_add(increment.saturating_mul(count));
        }
    }

    fn decay_leaves(&mut self, amount: f32) {
        let decrement = (amount * 255.) as u8;
        let Some(cells) = self.cells.as_mut().filter(|_| decrement != 0) else {
            return;
        };
        cells.retain(|_, cell| {
            if cell.leaves != 0 {
                cell.leaves = cell.leaves.saturating_sub(decrement);
                if cell.leaves == 0 {
                    cell.flags &= !LEAVES;
                }
            }
            cell.flags != 0
        });
        if cells.is_empty() {
            self.cells = None;
        }
    }

    /// Only cells with some visual cover enter the renderer's mask.
    pub(crate) fn leaf_cells(&self) -> impl Iterator<Item = ([u8; 2], u8)> + '_ {
        self.cells
            .iter()
            .flat_map(|cells| cells.iter())
            .filter_map(|(&[x, z, _], cell)| {
                (cell.leaves != 0).then_some(([x as u8, z as u8], cell.leaves))
            })
    }
}

pub(crate) fn drop_from_trees(lot: u64, amount: f32) {
    query("World_DropLeavesFromTreesImpl", lot, |reader, package| {
        let view = LotView::read(package, lot).context("missing tree lot")?;
        let [width, depth, _] = view
            .grid_dimensions()
            .ok()
            .context("missing tree lot dimensions")?;
        let mut hits = BTreeMap::<[i32; 2], u8>::new();
        for owner in lot_roster::contents(reader, lot) {
            if let Some(group) = reader.tree_bounds.get(&owner) {
                group.leaf_centres(&reader.world, owner, |world, radius| {
                    let point = view.local(world);
                    canopy(
                        [point.x as i32, point.z as i32],
                        radius,
                        [width, depth],
                        |cell| {
                            let entry = hits.entry(cell).or_default();
                            *entry = entry.saturating_add(1);
                        },
                    );
                });
            }
        }
        if hits.is_empty() {
            return Ok(());
        }
        let Some(surface) = crate::save_handles::puddle_lot(package.clone(), lot, None)? else {
            return Ok(());
        };
        let greenhouse = snow::greenhouse_center(reader, lot).map(|position| view.local(position));
        let grid = mounted(reader, package, lot)?;
        for (tile, count) in hits {
            let [x, z] = tile.map(|n| n as f32);
            let sheltered = greenhouse.is_some_and(|p| {
                (x - p.x).powi(2) + (z - p.z).powi(2) < snow::GREENHOUSE_RADIUS.powi(2)
            });
            if !sheltered && surface.uncovered_for_leaves(Part::at([x, z], 0)) {
                grid.add_leaves(tile, count, amount);
            }
        }
        Ok(())
    });
}

pub(crate) fn decay(lot: u64, amount: f32) {
    query("World_DecayLeavesImpl", lot, |reader, package| {
        mounted(reader, package, lot)?.decay_leaves(amount);
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discs_round_rows_and_clip_both_axes() {
        let mut cells = Vec::new();
        canopy([0, 0], 2, [3, 3], |cell| cells.push(cell));
        assert_eq!(
            cells,
            [[0, 0], [1, 0], [2, 0], [0, 1], [1, 1], [2, 1], [0, 2]]
        );
        cells.clear();
        canopy([1, 1], 1, [3, 3], |cell| cells.push(cell));
        assert_eq!(cells, [[1, 1]]);
        canopy([i32::MIN; 2], i32::MAX, [64, 64], |_| panic!("outside"));
    }

    #[test]
    fn amount_saturates_and_decay_only_clears_leaf_bits() {
        let mut grid = Grid {
            size: [2, 2],
            levels: [0, 1],
            cells: None,
            burns: Default::default(),
        };
        grid.set([0; 3], 1, true, 0x80);
        grid.add_leaves([0; 2], 2, 0.5);
        assert_eq!(grid.leaf_cells().next(), Some(([0; 2], 254)));
        grid.add_leaves([0; 2], 1, 0.5);
        grid.decay_leaves(0.5);
        assert_eq!(grid.leaf_cells().next(), Some(([0; 2], 128)));
        grid.decay_leaves(1.);
        assert!(!grid.has([0; 3], 8, u16::MAX));
        assert!(grid.has([0; 3], 1, 0x80));
        grid.add_leaves([1; 2], 1, 1.);
        grid.set([1, 1, 0], 8, false, 0);
        assert_eq!(grid.leaf_cells().next(), None);
    }
}
