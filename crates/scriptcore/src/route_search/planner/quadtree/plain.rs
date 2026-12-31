use std::collections::HashMap;

use super::*;

struct Plain<'a, W> {
    world: &'a W,
    cache: &'a PortalCheckCache,
    numbers: HashMap<(i32, [u32; 3]), u32>,
    cells: Vec<Cell>,
}

impl<'a, W: CellWorld> Plain<'a, W> {
    fn new(world: &'a W, cache: &'a PortalCheckCache) -> Self {
        Self {
            world,
            cache,
            numbers: HashMap::new(),
            cells: Vec::new(),
        }
    }

    fn number(&mut self, cell: Cell) -> u32 {
        let key = (cell.level, [cell.x, cell.z, cell.size].map(f32::to_bits));
        *self.numbers.entry(key).or_insert_with(|| {
            self.cells.push(cell);
            self.cells.len() as u32 - 1
        })
    }
}

impl<W: CellWorld> SearchCells for Plain<'_, W> {
    fn find(&mut self, point: NodePoint) -> Result<Option<u32>, Unsupported> {
        let cell = self.world.cell(point, self.cache)?;
        Ok(cell.map(|cell| self.number(cell)))
    }

    fn cell(&self, number: u32) -> Cell {
        self.cells[number as usize]
    }

    fn neighbors(&mut self, number: u32, out: &mut Vec<u32>) -> Result<(), Unsupported> {
        let mut around = Vec::new();
        neighbors(self.world, self.cache, self.cell(number), &mut around)?;
        out.clear();
        out.extend(around.into_iter().map(|cell| self.number(cell)));
        Ok(())
    }
}

pub(crate) fn neighbors<W: CellWorld>(
    world: &W,
    cache: &PortalCheckCache,
    cell: Cell,
    out: &mut Vec<Cell>,
) -> Result<(), Unsupported> {
    out.clear();
    let root = world.root(cell.level).ok_or(Unsupported)?;
    sides(root, cell, |point| {
        let other = world.tree_cell(point, cache)?.ok_or(Unsupported)?;
        out.push(other);
        Ok(other)
    })
}

pub(crate) fn search<W: CellWorld>(
    world: &W,
    cache: &PortalCheckCache,
    starts: &[CellStart],
    focus: NodePoint,
    weight: f32,
    goals: &[PortalGoal],
    cells: Option<&mut Vec<Cell>>,
) -> Result<Option<(usize, Vec<PlanNode>)>, Unsupported> {
    let world = &mut Plain::new(world, cache);
    super::search(world, cache, starts, focus, weight, goals, cells)
}

pub(crate) fn flood<W: CellWorld>(
    world: &W,
    cache: &PortalCheckCache,
    starts: &[CellStart],
    goals: &[PortalGoal],
) -> Result<Option<BTreeSet<u32>>, Unsupported> {
    super::flood(&mut Plain::new(world, cache), cache, starts, goals)
}
