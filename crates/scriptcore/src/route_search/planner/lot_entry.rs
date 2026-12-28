//! Expand world grid runs through lots. See `docs/scriptcore/RouteLotEntry.md`.

use oh_formats::world_routing::{Graph, Node};

use super::{
    job::{GoalRecord, PlanAnswer, PlanCall, PlanOutput, PlanPoint, StartRecord},
    path::{PathObstacle, PathPlan, PlanNode, Waypoint},
};
use crate::{
    route_plan::Unsupported,
    route_search::{radial::normalize, world_lot::LotView},
};

const ENDPOINT_TOLERANCE: f32 = 1.0 / 65_536.0;
const LOT_MARGIN: f32 = 0.05;

/// The grid and lot services used while expanding an inter-lot plan.
pub(crate) trait LotEntryWorld {
    /// Center in world coordinates and the cell's flags byte.
    fn entry_cell(&self, cell: u32) -> Result<([f32; 2], u8), Unsupported>;
    /// Lot containing a world point, if any.
    fn entry_lot(&self, point: [f32; 2]) -> Result<Option<&LotView>, Unsupported>;
    /// World routing tiles and their vertices.
    fn entry_graph(&self) -> Result<&Graph, Unsupported>;
    /// Boundary portals in the order of the lot's own area.
    fn entry_keys(&self, lot: u64, path_type: u32) -> Result<Vec<Waypoint>, Unsupported>;
    /// Walk between two boundary points. The obstacle pass needs the plan too.
    fn entry_plan(
        &self,
        lot: u64,
        call: &PlanCall<'_>,
        output: PlanOutput,
    ) -> Result<PlanAnswer<PathPlan>, Unsupported>;
}

/// Resolve a tile and local vertex index in the graph's row-major node list.
pub(crate) fn waypoint(graph: &Graph, [tile, index]: Waypoint) -> Result<&Node, Unsupported> {
    let [columns, rows] = graph.dimensions;
    let tile = u32::from(tile);
    if columns == 0 || tile / columns >= rows {
        return Err(Unsupported);
    }
    let [x, z] = [tile % columns, tile / columns];
    let first = graph
        .nodes
        .partition_point(|node| [node.tile[1], node.tile[0]] < [z, x]);
    graph
        .nodes
        .get(first + usize::from(index))
        .filter(|node| node.tile == [x, z])
        .ok_or(Unsupported)
}

/// Quantized waypoint coordinates relative to the graph origin.
pub(crate) fn waypoint_xz(node: &Node) -> [f32; 2] {
    std::array::from_fn(|i| node.tile[i] as f32 * 32.0 + f32::from(node.point[i]) * 0.125)
}

/// Choose the first minimum, including the penalty for turning away from the run.
fn boundary(
    world: &impl LotEntryWorld,
    lot: u64,
    path_type: u32,
    from: [f32; 2],
    to: [f32; 2],
) -> Result<Option<[f32; 2]>, Unsupported> {
    let keys = world.entry_keys(lot, path_type)?;
    if keys.is_empty() {
        return Ok(None);
    }
    let graph = world.entry_graph()?;
    let forward = normalize([to[0] - from[0], 0.0, to[1] - from[1], 0.0]);
    let mut best = None;
    let mut minimum = f32::MAX;
    let mut eligible = false;
    for key in keys {
        // See the exits of a lot: the graph can lack the vertex.
        let Ok(node) = waypoint(graph, key) else {
            continue;
        };
        if node.usage & 0x9F != 21 {
            continue;
        }
        eligible = true;
        let point = waypoint_xz(node);
        let dx = point[0] - from[0];
        let dz = point[1] - from[1];
        let direction = normalize([dx, 0.0, dz, 0.0]);
        let cosine = forward[2] * direction[2] + forward[0] * direction[0];
        let cost = (dz * dz + dx * dx) + (1.0 - cosine) * 100.0;
        if cost < minimum {
            minimum = cost;
            best = Some(point);
        }
    }
    // With only undefined directions the original leaves its output unwritten.
    if eligible && best.is_none() {
        return Err(Unsupported);
    }
    Ok(best)
}

fn cross_lot(
    world: &impl LotEntryWorld,
    call: &PlanCall<'_>,
    lot: &LotView,
    [from, to]: [[f32; 2]; 2],
    plan: &mut PathPlan,
    obstacles: Option<&mut Vec<PathObstacle>>,
) -> Result<bool, Unsupported> {
    let pick = |a, b| boundary(world, lot.id, call.params.path_type, a, b);
    let Some(entry) = pick(from, to)? else {
        return Ok(false);
    };
    let Some(exit) = pick(to, from)? else {
        return Ok(false);
    };
    if (0..2).all(|i| (entry[i] - exit[i]).abs() <= ENDPOINT_TOLERANCE) {
        return Ok(true);
    }

    let level = i32::from(lot.special);
    let [x, z] = lot.inset_world_xz(entry, LOT_MARGIN);
    let start = StartRecord {
        x,
        z,
        level,
        ..StartRecord::default()
    };
    let [x, z] = lot.inset_world_xz(exit, LOT_MARGIN);
    let goal = GoalRecord {
        x,
        z,
        level,
        weight: 1.0,
        ..GoalRecord::default()
    };
    let inner = PlanCall {
        starts: &[start],
        goals: &[goal],
        goal: PlanPoint { x, z, level },
        weight: 1.0,
        ..*call
    };
    let output = if obstacles.is_some() {
        PlanOutput::Obstacles
    } else {
        PlanOutput::Plan
    };
    let answer = world.entry_plan(lot.id, &inner, output)?;
    if let (Some(out), Some(found)) = (obstacles, answer.obstacles) {
        out.extend(found);
    }
    let Some(mut crossing) = answer.plan.filter(|_| answer.status == 0) else {
        return Ok(false);
    };
    let [first, .., last] = crossing.nodes.as_mut_slice() else {
        return Ok(false);
    };
    first.kind = 8;
    last.kind = 9;
    if lot.special {
        first.data = 20;
        last.data = 20;
    }
    plan.nodes.extend(crossing.nodes);
    Ok(true)
}

/// Append a world cell chain to the current plan. A failed crossing keeps
/// earlier nodes, the visited lot IDs and any obstacles already reported.
pub(crate) fn append(
    world: &impl LotEntryWorld,
    call: &PlanCall<'_>,
    cells: &[u32],
    endpoints: [[f32; 2]; 2],
    plan: &mut PathPlan,
    mut lots: Option<&mut Vec<u64>>,
    mut obstacles: Option<&mut Vec<PathObstacle>>,
) -> Result<bool, Unsupported> {
    let [start, goal] =
        endpoints.map(|p| (!p.iter().any(|v| v.abs() <= f32::EPSILON)).then_some(p));
    let with_goal = |index: usize, center| {
        if index + 1 == cells.len() {
            goal.unwrap_or(center)
        } else {
            center
        }
    };
    let mut index = 0;
    while let Some(&cell) = cells.get(index) {
        let (center, flags) = world.entry_cell(cell)?;
        let point = if index == 0 {
            start.unwrap_or_else(|| with_goal(index, center))
        } else {
            with_goal(index, center)
        };
        let lot = if flags & 1 != 0 {
            world.entry_lot(point)?
        } else {
            None
        };
        let Some(lot) = lot else {
            plan.nodes.push(PlanNode {
                position: [point[0], -100.0, point[1]],
                data: 20,
                ..PlanNode::default()
            });
            index += 1;
            continue;
        };

        let before = world.entry_cell(cells[index.saturating_sub(1)])?.0;
        if let Some(visited) = &mut lots {
            visited.push(lot.id);
        }
        // The run test uses the final override, never the initial one.
        while let Some(&cell) = cells.get(index) {
            let (center, flags) = world.entry_cell(cell)?;
            if flags & 1 == 0
                || world.entry_lot(with_goal(index, center))?.map(|l| l.id) != Some(lot.id)
            {
                break;
            }
            index += 1;
        }
        let after = world.entry_cell(cells[index.min(cells.len() - 1)])?.0;
        if !cross_lot(
            world,
            call,
            lot,
            [before, after],
            plan,
            obstacles.as_deref_mut(),
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
