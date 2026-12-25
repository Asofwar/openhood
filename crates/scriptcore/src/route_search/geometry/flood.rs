//! The cells of a lot for one flood, whose filters stay the same all along.

use std::{cell::RefCell, collections::HashMap, sync::Arc};

use super::{
    quadtree::{cell_key, CellMap},
    Cell, CellWorld, Level, LotGeometry, NodePoint, PortalCheckCache, Unsupported,
};

/// A flood meets every square from each of its neighbours. What the square is
/// depends on the square alone, so it is classified the first time only.
pub(super) struct FloodCells<'a> {
    geometry: &'a LotGeometry,
    cache: &'a PortalCheckCache,
    levels: RefCell<HashMap<i32, Option<Arc<Level>>>>,
    cells: RefCell<CellMap<Cell>>,
}

impl<'a> FloodCells<'a> {
    pub(super) fn new(geometry: &'a LotGeometry, cache: &'a PortalCheckCache) -> Self {
        Self {
            geometry,
            cache,
            levels: RefCell::default(),
            cells: RefCell::default(),
        }
    }

    /// The number of squares classified so far.
    #[cfg(test)]
    pub(super) fn classified(&self) -> usize {
        self.cells.borrow().len()
    }

    fn level(&self, floor: i32) -> Result<Option<Arc<Level>>, Unsupported> {
        if let Some(level) = self.levels.borrow().get(&floor) {
            return Ok(level.clone());
        }
        let level = self.geometry.active_level(floor, self.cache)?;
        self.levels.borrow_mut().insert(floor, level.clone());
        Ok(level)
    }

    fn lookup(&self, point: NodePoint, clip: bool) -> Result<Option<Cell>, Unsupported> {
        let Some(level) = self.level(point.level)? else {
            return Ok(None);
        };
        let Some(sample) = self.geometry.sample(&level, point, clip) else {
            return Ok(None);
        };
        let square = sample.square;
        let key = cell_key(point.level, [square.x, square.z, square.size]);
        if let Some(&cell) = self.cells.borrow().get(&key) {
            return Ok(Some(cell));
        }
        let cell = self
            .geometry
            .classify(sample, self.cache, self.cache.flags)?;
        self.cells.borrow_mut().insert(key, cell);
        Ok(Some(cell))
    }
}

/// The filters are those of [`FloodCells::new`].
impl CellWorld for FloodCells<'_> {
    fn root(&self, level: i32) -> Option<[f32; 3]> {
        self.geometry.root(level)
    }

    fn cell(&self, point: NodePoint, _: &PortalCheckCache) -> Result<Option<Cell>, Unsupported> {
        self.lookup(point, true)
    }

    fn tree_cell(
        &self,
        point: NodePoint,
        _: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported> {
        self.lookup(point, false)
    }
}
