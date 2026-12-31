//! The cells of a lot for one flood or route search, whose filters stay the same all along.

use std::{
    cell::{Ref, RefCell},
    sync::Arc,
};

use super::{
    quadtree::{cell_key, CellMap},
    Cell, CellWorld, Level, LotGeometry, NodePoint, PortalCheckCache, Unsupported,
};

/// A search meets every square from each of its neighbours. What the square is
/// depends on the square alone, so it is classified the first time only.
pub(super) struct FloodCells<'a> {
    geometry: &'a LotGeometry,
    cache: &'a PortalCheckCache,
    /// The floors asked for so far, nearly always one.
    levels: RefCell<Vec<(i32, Option<Arc<Level>>)>>,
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

    fn level(&self, floor: i32) -> Result<Option<Ref<'_, Level>>, Unsupported> {
        let known = |levels: &[(i32, _)]| levels.iter().position(|&(f, _)| f == floor);
        let index = known(&self.levels.borrow());
        let index = match index {
            Some(index) => index,
            None => {
                let level = self.geometry.active_level(floor, self.cache)?;
                let mut levels = self.levels.borrow_mut();
                levels.push((floor, level));
                levels.len() - 1
            }
        };
        let level = Ref::filter_map(self.levels.borrow(), |levels| levels[index].1.as_deref());
        Ok(level.ok())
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
