//! World water routes and their links to the land graph. See
//! `docs/scriptcore/WorldGrid.md`.

use std::collections::BTreeMap;

use super::local::{LotGrid, CLASS_MASKS};

mod blocked;
mod costs;
mod polygons;
#[cfg(native_stubs)]
mod setup;
mod shore;
#[cfg(native_stubs)]
pub(crate) use polygons::inside as point_inside;
pub(crate) use polygons::{bounds, overlap};
#[cfg(test)]
mod tests;
mod water;

const NONE: u32 = u32::MAX;
const SHORE: u8 = 127;

/// One association of a land vertex with a water region.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shore {
    pub(crate) key: u32,
    pub(crate) region: u8,
    pub(crate) shallow: u32,
    pub(crate) deep: u32,
}

/// Four-metre cells in X-major order, including the final separator column.
#[derive(Clone, Debug, Default)]
pub(crate) struct WorldGrid {
    pub(crate) origin: [f32; 2],
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) cells: Vec<[u8; 2]>,
    pub(crate) sizes: Vec<u32>,
    pub(crate) layers: [Vec<u8>; 5],
    pub(crate) classes: [Vec<u8>; CLASS_MASKS.len() + 1],
    pub(crate) marks: BTreeMap<(u64, u64), Vec<usize>>,
    pub(crate) shores: Vec<Shore>,
    #[cfg(native_stubs)]
    pub(crate) lot_shores: Option<BTreeMap<u64, Vec<(u32, u32)>>>,
    pub(crate) blocked: blocked::BlockedCells,
}

// The coordinate conversion truncates to i64 and uses only its low word.
fn axis(metres: f64) -> u32 {
    if metres >= -(i64::MIN as f64) {
        return 0;
    }
    (metres as i64 as u32) >> 2
}

impl WorldGrid {
    /// Compute a flat address. Only the consumers check its range.
    pub(crate) fn cell(&self, position: [f32; 2]) -> u32 {
        let [x, z] = [0, 1].map(|i| axis(f64::from(position[i]) - f64::from(self.origin[i])));
        z.wrapping_mul(self.width).wrapping_add(x)
    }

    /// World X and Z at the centre of a cell.
    pub(crate) fn center(&self, cell: u32) -> [f32; 2] {
        if self.width == 0 {
            return [f32::NAN; 2];
        }
        let position = [cell % self.width, cell / self.width];
        [0, 1].map(|i| {
            (f64::from(self.origin[i]) + f64::from(position[i].wrapping_mul(4)) + 2.) as f32
        })
    }

    fn record(&self, cell: u32) -> [u8; 2] {
        if cell >= self.width.saturating_mul(self.height) {
            return [0; 2];
        }
        self.cells.get(cell as usize).copied().unwrap_or_default()
    }

    /// The stored region, including the shoreline marker.
    pub(crate) fn region(&self, cell: u32) -> u8 {
        self.record(cell)[0]
    }

    /// The script asks for equal region bytes, including zero and the
    /// shore marker. An absent grid cannot answer a comparison.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn same_water_body(&self, [x, _, z]: [f32; 3], [u, _, v]: [f32; 3]) -> bool {
        !self.cells.is_empty() && self.region(self.cell([x, z])) == self.region(self.cell([u, v]))
    }

    /// Number of cells visited when the region was filled.
    pub(crate) fn region_size(&self, region: u8) -> u32 {
        self.sizes.get(region as usize).copied().unwrap_or_default()
    }

    /// Lot and depth restrictions on this cell.
    pub(crate) fn flags(&self, cell: u32) -> u8 {
        self.record(cell)[1]
    }

    /// Whether a point belongs to the world's water routing grid.
    pub(crate) fn contains(&self, position: [f32; 2]) -> bool {
        !matches!(self.region(self.cell(position)), 0 | SHORE)
    }

    fn prepare_layers(&mut self) {
        for class in &mut self.classes {
            class.resize(self.cells.len(), 0);
        }
        for (level, layer) in self.layers.iter_mut().enumerate() {
            layer.clear();
            let restrictions = (2 << level) - 2;
            layer.extend(self.cells.iter().map(|&[region, flags]| {
                u8::from(!matches!(region, 0 | SHORE) && flags & restrictions == 0)
            }));
        }
    }

    /// Borrow the cell records and cost maps without copying them for a search.
    pub(crate) fn lot_grid(&self) -> LotGrid<'_> {
        LotGrid {
            cell_width: self.width,
            cell_count: self.width * self.height,
            regions: self.cells.as_flattened(),
            width: self.width,
            height: self.height,
            layers: &self.layers,
            classes: &self.classes,
        }
    }

    pub(crate) fn shores(&self, key: u32) -> impl Iterator<Item = &Shore> {
        let first = self.shores.partition_point(|shore| shore.key < key);
        self.shores[first..]
            .iter()
            .take_while(move |shore| shore.key == key)
    }

    /// Region of the first matching vertex record, if it has the requested target.
    pub(crate) fn shore_region(&self, key: u32, secondary: bool) -> u8 {
        self.shores(key)
            .next()
            .filter(|shore| {
                if secondary {
                    shore.deep != NONE
                } else {
                    shore.shallow != NONE
                }
            })
            .map_or(0, |shore| shore.region)
    }

    /// All targets in a water region, preserving vertex and direction order.
    pub(crate) fn region_shores(&self, region: u8) -> impl Iterator<Item = &Shore> {
        self.shores
            .iter()
            .filter(move |shore| shore.region == region)
    }

    /// First acceptable shoreline cell in direction order. An unrestricted
    /// lookup prefers the deep target within each record.
    pub(crate) fn link(
        &self,
        key: u32,
        region: u8,
        secondary: bool,
        any_region: bool,
        allow_blocked: bool,
    ) -> u32 {
        self.shores(key)
            .filter(|shore| any_region || shore.region == region)
            .map(|shore| {
                if secondary && !any_region || any_region && shore.deep != NONE {
                    shore.deep
                } else {
                    shore.shallow
                }
            })
            .find(|&cell| {
                cell != NONE && (any_region || allow_blocked || !self.blocked.contains(&cell))
            })
            .unwrap_or(NONE)
    }
}
