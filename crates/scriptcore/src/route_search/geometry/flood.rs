//! The cells of a lot for one flood or route search, whose filters stay the same all along.

use std::sync::Arc;

use super::{
    classify::Group,
    layout::{self, Layout},
    quadtree::SearchCells,
    Cell, Level, LotGeometry, NodePoint, PortalCheckCache, Unsupported,
};

/// A floor of the search.
struct Floor {
    number: i32,
    level: Arc<Level>,
    layout: Layout,
    /// What each entry of the floor is to the filters, once asked.
    groups: Vec<Option<Option<Group>>>,
}

/// A search meets every square from each of its neighbours. What the square is
/// depends on the square alone, so it is classified the first time only. The
/// same holds for the footprint groups that cover many squares.
pub(super) struct FloodCells<'a> {
    geometry: &'a LotGeometry,
    cache: &'a PortalCheckCache,
    /// The floors asked for so far, nearly always one.
    floors: Vec<Floor>,
    cells: Vec<Cell>,
    /// The floor of each cell and its square in the layout.
    squares: Vec<(u32, u32)>,
}

impl<'a> FloodCells<'a> {
    pub(super) fn new(geometry: &'a LotGeometry, cache: &'a PortalCheckCache) -> Self {
        Self {
            geometry,
            cache,
            floors: Vec::new(),
            cells: Vec::new(),
            squares: Vec::new(),
        }
    }

    /// The number of squares classified so far.
    #[cfg(test)]
    pub(super) fn classified(&self) -> usize {
        self.cells.len()
    }

    fn floor(&mut self, number: i32) -> Result<Option<usize>, Unsupported> {
        if let Some(index) = self.floors.iter().position(|f| f.number == number) {
            return Ok(Some(index));
        }
        let Some(level) = self.geometry.active_level(number, self.cache)? else {
            return Ok(None);
        };
        self.floors.push(Floor {
            number,
            layout: layout::take(&level, self.geometry.root_square()),
            groups: vec![None; level.entries.len() + level.temporary.len()],
            level,
        });
        Ok(Some(self.floors.len() - 1))
    }

    pub(super) fn lookup(
        &mut self,
        point: NodePoint,
        clip: bool,
    ) -> Result<Option<u32>, Unsupported> {
        let Some(floor) = self.floor(point.level)? else {
            return Ok(None);
        };
        let Floor { level, layout, .. } = &mut self.floors[floor];
        let Some(leaf) = self.geometry.leaf(level, point, clip) else {
            return Ok(None);
        };
        let square = layout.square_at(leaf, point);
        self.number(floor, square).map(Some)
    }

    fn number(&mut self, index: usize, square: u32) -> Result<u32, Unsupported> {
        let floor = &mut self.floors[index];
        if let Some(number) = floor.layout.mark(square) {
            return Ok(number);
        }
        let (geometry, cache) = (self.geometry, self.cache);
        let (level, groups) = (&floor.level, &mut floor.groups);
        let sample = floor.layout.sample(level, square);
        let cell = geometry.classify(sample, cache, cache.flags, |index| {
            match groups.get_mut(index as usize) {
                Some(&mut Some(group)) => Ok(group),
                Some(slot) => {
                    let group = geometry.group(level, index, cache, cache.flags)?;
                    Ok(*slot.insert(group))
                }
                None => geometry.group(level, index, cache, cache.flags),
            }
        })?;
        let number = self.cells.len() as u32;
        self.cells.push(cell);
        self.squares.push((index as u32, square));
        floor.layout.set_mark(square, number);
        Ok(number)
    }
}

impl Drop for FloodCells<'_> {
    fn drop(&mut self) {
        for floor in self.floors.drain(..) {
            layout::keep(floor.layout);
        }
    }
}

/// The filters are those of [`FloodCells::new`].
impl SearchCells for FloodCells<'_> {
    fn find(&mut self, point: NodePoint) -> Result<Option<u32>, Unsupported> {
        self.lookup(point, true)
    }

    fn cell(&self, number: u32) -> Cell {
        self.cells[number as usize]
    }

    fn neighbors(&mut self, number: u32, out: &mut Vec<u32>) -> Result<(), Unsupported> {
        out.clear();
        let (floor, square) = self.squares[number as usize];
        let floor = floor as usize;
        let Floor { level, layout, .. } = &mut self.floors[floor];
        for index in layout.around(self.geometry, level, square)? {
            let next = self.floors[floor].layout.link(index);
            out.push(self.number(floor, next)?);
        }
        Ok(())
    }
}
