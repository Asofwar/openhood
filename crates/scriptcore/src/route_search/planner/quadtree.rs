//! Cell graph of a lot floor. See `docs/scriptcore/RouteQuadtree.md`.

mod cost;

use std::collections::BTreeSet;

use super::connectivity::PortalGoal;
use super::open_list::{OpenEntry, OpenList};
use super::path::PlanNode;
use super::point_check::open_class;
use super::portal_search::NodePoint;
use super::portal_state::PortalCheckCache;
use crate::route_plan::Unsupported;
use cost::Step;

/// A classified square in lot coordinates, with the full side length.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cell {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) size: f32,
    pub(crate) level: i32,
    pub(crate) class: i8,
    pub(crate) cost: f32,
    /// A tunnel footprint overlaps this square.
    pub(crate) tunnel: bool,
    /// A lock footprint overlaps this square.
    pub(crate) lock: bool,
}

/// The route origin and the point used to find its supporting cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CellStart {
    pub(crate) point: NodePoint,
    pub(crate) probe: NodePoint,
}

/// Quadtree lookups on one lot, with the current plan's geometry filters.
pub(crate) trait CellWorld {
    /// Cells at route endpoints are clipped to the floor bounds.
    fn cell(&self, point: NodePoint, cache: &PortalCheckCache)
        -> Result<Option<Cell>, Unsupported>;

    /// Minimum X, minimum Z and side length of the root square.
    fn root(&self, level: i32) -> Option<[f32; 3]>;

    /// Neighbor traversal uses the complete square, including empty quadrants.
    fn tree_cell(
        &self,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported>;
}

/// The squares of one search, numbered in the order in which it meets them.
/// The same square has the same number all along, and its answer stays.
pub(crate) trait SearchCells {
    /// The square at a start or a goal, clipped to the floor bounds.
    fn find(&mut self, point: NodePoint) -> Result<Option<u32>, Unsupported>;

    fn cell(&self, number: u32) -> Cell;

    /// The squares around one in the order of [`sides`].
    fn neighbors(&mut self, number: u32, out: &mut Vec<u32>) -> Result<(), Unsupported>;
}

impl Cell {
    fn min(self) -> [f32; 2] {
        [self.x - self.size * 0.5, self.z - self.size * 0.5]
    }

    fn max(self) -> [f32; 2] {
        [self.x + self.size * 0.5, self.z + self.size * 0.5]
    }
}

// The workspace MSRV predates f32::next_down. All bounds are finite.
fn before(bound: f32) -> f32 {
    if bound == 0.0 {
        -f32::from_bits(1)
    } else if bound < 0.0 {
        f32::from_bits(bound.to_bits() + 1)
    } else {
        f32::from_bits(bound.to_bits() - 1)
    }
}

/// Visit whole sides in tree order, far half before near half on a split.
/// `visit` answers with the square at the point it gets.
pub(crate) fn sides(
    [x, z, size]: [f32; 3],
    cell: Cell,
    mut visit: impl FnMut(NodePoint) -> Result<Cell, Unsupported>,
) -> Result<(), Unsupported> {
    if !size.is_finite() || !(0.0..=size).contains(&cell.size) || cell.size == 0.0 {
        return Err(Unsupported);
    }
    if cell.size == size {
        return Ok(());
    }
    let lo = cell.min();
    let hi = cell.max();
    let root = [x, z];
    for (normal, positive) in [(1, false), (0, true), (1, true), (0, false)] {
        let along = 1 - normal;
        let mut probe = root;
        let end = root[normal] + size;
        // Mirroring all quadrants on a root edge reaches the opposite edge.
        probe[normal] = match positive {
            true if hi[normal] == end => root[normal],
            true => hi[normal],
            false if lo[normal] == root[normal] => before(end),
            false => before(lo[normal]),
        };
        let mut edge = hi[along];
        while edge > lo[along] {
            probe[along] = before(edge);
            let point = NodePoint {
                x: probe[0],
                z: probe[1],
                level: cell.level,
            };
            let next = visit(point)?.min()[along];
            if !next.is_finite() || next >= edge {
                return Err(Unsupported);
            }
            edge = next;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Start,
    Cell,
    Goal(u32),
}

/// No node, as a parent or as the node of a square.
const NONE: u32 = u32::MAX;
/// The way to the square is settled.
const CLOSED: u32 = u32::MAX - 1;

#[derive(Clone, Copy)]
struct Node {
    kind: Kind,
    /// The number of its square.
    cell: u32,
    point: [f32; 2],
    parent: u32,
    travelled: f32,
    estimate: f32,
    bucket: i32,
}

impl OpenEntry for Node {
    fn cost(&self) -> f32 {
        self.estimate
    }

    fn bucket(&self) -> i32 {
        self.bucket
    }

    fn set_bucket(&mut self, bucket: i32) {
        self.bucket = bucket;
    }
}

struct Frontier {
    focus: Option<[f32; 2]>,
    open: OpenList,
    nodes: Vec<Node>,
    /// The node of each square by its number.
    cells: Vec<u32>,
}

impl Frontier {
    fn new(focus: Option<[f32; 2]>) -> Self {
        Self {
            focus,
            open: OpenList::new(),
            nodes: Vec::new(),
            cells: Vec::new(),
        }
    }

    fn heuristic(&self, point: [f32; 2]) -> f64 {
        self.focus.map_or(0.0, |focus| cost::distance(point, focus))
    }

    fn closed(&self, cell: u32) -> bool {
        self.cells.get(cell as usize) == Some(&CLOSED)
    }

    fn close(&mut self, handle: usize) {
        let node = &mut self.nodes[handle];
        node.bucket = -1;
        if node.kind == Kind::Cell {
            self.cells[node.cell as usize] = CLOSED;
        }
    }

    fn visit(&mut self, kind: Kind, cell: u32, parent: Option<usize>, step: Step) {
        let blocked = f64::from(cost::BLOCKED);
        if step.cost >= blocked {
            return;
        }
        let parent_handle = parent.map_or(NONE, |i| i as u32);
        let sum = step.cost + parent.map_or(0.0, |i| f64::from(self.nodes[i].travelled));
        if kind == Kind::Cell {
            let handle = self.cells.get(cell as usize).copied().unwrap_or(NONE);
            if handle == CLOSED {
                return;
            }
            if handle != NONE {
                let handle = handle as usize;
                let old = self.nodes[handle];
                // Repricing uses the previous entry point and an unrounded sum.
                let estimate = sum + self.heuristic(old.point);
                if f64::from(old.estimate) > estimate {
                    self.nodes[handle] = Node {
                        point: step.point,
                        parent: parent_handle,
                        travelled: sum as f32,
                        estimate: estimate as f32,
                        ..old
                    };
                    self.open.update(&mut self.nodes, handle);
                }
                return;
            }
        }
        let travelled = sum as f32;
        let estimate = f64::from(travelled) + self.heuristic(step.point);
        if sum >= blocked || estimate > blocked {
            return;
        }
        let handle = self.nodes.len();
        if kind == Kind::Cell {
            let number = cell as usize;
            if number >= self.cells.len() {
                self.cells.resize(number + 1, NONE);
            }
            self.cells[number] = handle as u32;
        }
        self.nodes.push(Node {
            kind,
            cell,
            point: step.point,
            parent: parent_handle,
            travelled,
            estimate: estimate as f32,
            bucket: -1,
        });
        self.open.insert(&mut self.nodes, handle);
    }

    fn path<W: SearchCells>(
        &self,
        world: &W,
        goal: usize,
        mut cells: Option<&mut Vec<Cell>>,
    ) -> Vec<PlanNode> {
        let mut result = Vec::new();
        let mut cursor = goal as u32;
        while cursor != NONE {
            let node = self.nodes[cursor as usize];
            let cell = world.cell(node.cell);
            result.push(PlanNode {
                position: [node.point[0], -100.0, node.point[1]],
                level: (cell.level.wrapping_add(4) & 15) as i16 - 4,
                cost: node.travelled,
                kind: match node.kind {
                    Kind::Start => 6,
                    Kind::Cell => {
                        if let Some(out) = cells.as_mut() {
                            out.push(cell);
                        }
                        0
                    }
                    Kind::Goal(_) => 7,
                },
                ..PlanNode::default()
            });
            cursor = node.parent;
        }
        result.reverse();
        if let Some(out) = cells {
            out.reverse();
        }
        result
    }
}

struct Outcome {
    path: Option<(usize, Vec<PlanNode>)>,
    reached: BTreeSet<u32>,
}

fn run<W: SearchCells>(
    world: &mut W,
    cache: &PortalCheckCache,
    starts: &[CellStart],
    goals: &[PortalGoal],
    aim: Option<(NodePoint, f32)>,
    cells: Option<&mut Vec<Cell>>,
) -> Result<Option<Outcome>, Unsupported> {
    let mut frontier = Frontier::new(aim.map(|(point, _)| [point.x, point.z]));
    for start in starts {
        if let Some(cell) = world.find(start.probe)? {
            if aim.is_some() || open_class(world.cell(cell).class) {
                let point = [start.point.x, start.point.z];
                frontier.visit(Kind::Start, cell, None, Step { point, cost: 0.0 });
            }
        }
    }
    if !frontier.open.has_nodes() {
        return Ok(None);
    }
    // The goals of each square, in their order.
    let mut attached: Vec<(u32, u32)> = Vec::new();
    let mut has_open_goal = false;
    for (index, goal) in goals.iter().enumerate() {
        if let Some(cell) = world.find(goal.point)? {
            let open = open_class(world.cell(cell).class);
            has_open_goal |= open;
            if aim.is_none() || open {
                attached.push((cell, index as u32));
            }
        }
    }
    if !has_open_goal {
        return Ok(None);
    }
    let last_attached = attached.iter().map(|&(cell, _)| cell).max();
    let limit = if cache.flags & 0x10_0000 != 0 {
        262_146
    } else {
        64_000
    };
    let mut reached = BTreeSet::new();
    let mut best: Option<(usize, usize)> = None;
    let mut adjacent = Vec::new();
    while let Some(handle) = frontier.open.peek() {
        frontier.open.pop_head();
        frontier.close(handle);
        let node = frontier.nodes[handle];
        if let Kind::Goal(goal) = node.kind {
            let index = goal as usize;
            if let Some((_, requested)) = aim {
                let weight = goals[index].size;
                if best.map_or(true, |(other, _)| weight > goals[other].size) {
                    best = Some((index, handle));
                    if (weight - requested).abs() <= 1.0 / 65536.0 {
                        break;
                    }
                }
            } else {
                reached.insert(goal);
                if reached.len() == goals.len() {
                    break;
                }
            }
        }
        if frontier.nodes.len() >= limit {
            break;
        }
        let parent = Some(handle);
        match node.kind {
            Kind::Goal(_) => {}
            Kind::Start => {
                let step = cost::enter(node.point, world.cell(node.cell));
                frontier.visit(Kind::Cell, node.cell, parent, step);
            }
            Kind::Cell => {
                let source = world.cell(node.cell);
                world.neighbors(node.cell, &mut adjacent)?;
                let focus = frontier.focus.unwrap_or_default();
                for &cell in &adjacent {
                    // No step changes a settled square.
                    if frontier.closed(cell) {
                        continue;
                    }
                    let target = world.cell(cell);
                    if let Some(step) = cost::cross(node.point, source, target, focus, cache.flags)
                    {
                        frontier.visit(Kind::Cell, cell, parent, step);
                    }
                }
                if last_attached >= Some(node.cell) {
                    for &(_, goal) in attached.iter().filter(|&&(cell, _)| cell == node.cell) {
                        let end = goals[goal as usize].point;
                        let step = cost::endpoint(node.point, [end.x, end.z], source.cost);
                        frontier.visit(Kind::Goal(goal), node.cell, parent, step);
                    }
                }
            }
        }
    }
    Ok(Some(Outcome {
        path: best.map(|(index, handle)| (index, frontier.path(world, handle, cells))),
        reached,
    }))
}

/// Select a goal by its original ordinal and reconstruct the local plan.
/// If requested, also return the traversed leaves for obstacle collection.
pub(crate) fn search<W: SearchCells>(
    world: &mut W,
    cache: &PortalCheckCache,
    starts: &[CellStart],
    focus: NodePoint,
    focus_weight: f32,
    goals: &[PortalGoal],
    mut cells: Option<&mut Vec<Cell>>,
) -> Result<Option<(usize, Vec<PlanNode>)>, Unsupported> {
    if let Some(out) = cells.as_mut() {
        out.clear();
    }
    Ok(run(
        world,
        cache,
        starts,
        goals,
        Some((focus, focus_weight)),
        cells,
    )?
    .and_then(|out| out.path))
}

/// Collect every reachable record in a connectivity query without a heuristic.
pub(crate) fn flood<W: SearchCells>(
    world: &mut W,
    cache: &PortalCheckCache,
    starts: &[CellStart],
    goals: &[PortalGoal],
) -> Result<Option<BTreeSet<u32>>, Unsupported> {
    Ok(run(world, cache, starts, goals, None, None)?.map(|out| out.reached))
}

/// The search over any [`CellWorld`], asking it for every square anew.
#[cfg(test)]
pub(crate) mod plain;
#[cfg(test)]
mod tests;
