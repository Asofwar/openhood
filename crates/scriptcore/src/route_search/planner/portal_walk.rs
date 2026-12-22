//! Lot-local routes through one or more connected areas.
//! See docs/scriptcore/RoutePortals.md.

mod passages;
pub(crate) use passages::internal_passages;

use std::collections::BTreeSet;

use super::{
    components::{self, ComponentWorld, Outcome, Query},
    connectivity::{refresh_area, ConnectivityWorld, LotConnectivity, PortalGoal},
    job::{PlanAnswer, PlanCall, PlanOutput, PlanPoint},
    path::{PathObstacle, PathPlan, PlanNode},
    portal_cost::{PortalObject, PortalTable},
    portal_graph::SearchGraph,
    portal_search::{NodePoint, PortalRequest, GOAL_PORTAL, START_PORTAL},
    portal_state::{PlanParams, PortalCheckCache, PORTAL_SEARCH},
    quadtree::Cell,
};
use crate::route_plan::Unsupported;

const APPROACH: f32 = 0.125;

pub(crate) struct Bounds {
    pub(crate) size: [f32; 2],
    pub(crate) margin: f32,
}

/// The step that ended an attempt to cross one lot. Diagnostics only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FailedStep {
    /// The cells of the only area.
    Area,
    /// The start or goal area has no connected portals.
    Isolated,
    /// The chain of portals between the areas.
    Portals,
    /// The cells up to the portal entered by this crossing.
    Leg { crossing: usize, owner: u64 },
    /// The cells from the last portal to the goals.
    Goal,
}

impl std::fmt::Display for FailedStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Area => f.write_str("area"),
            Self::Isolated => f.write_str("isolated"),
            Self::Portals => f.write_str("portals"),
            Self::Leg { crossing, owner } => write!(f, "leg:{crossing}:{owner:016X}"),
            Self::Goal => f.write_str("goal"),
        }
    }
}

/// Geometry operations in the local coordinates of one lot.
pub(crate) trait WalkWorld: ComponentWorld + ConnectivityWorld {
    /// Diagnostics: an attempt between two local points ended at `step`.
    fn trace_failed(&self, _: FailedStep, _from: NodePoint, _to: NodePoint, _areas: [u16; 2]) {}
    fn bounds(&self) -> Result<Bounds, Unsupported>;
    fn cost_key(&self) -> u64;
    fn wet(&self, point: NodePoint) -> Result<bool, Unsupported>;
    fn floor_present(&self, point: NodePoint) -> Result<bool, Unsupported>;
    fn start_open(&self, cache: &PortalCheckCache, point: NodePoint) -> Result<bool, Unsupported>;
    fn segment_blocked(
        &self,
        cache: &PortalCheckCache,
        from: NodePoint,
        to: NodePoint,
    ) -> Result<bool, Unsupported>;
    fn obstacles(
        &self,
        cache: &PortalCheckCache,
        cell: Cell,
        point: NodePoint,
        out: &mut Vec<PathObstacle>,
    ) -> Result<(), Unsupported>;
}

#[derive(Debug)]
pub(crate) struct WalkResult {
    pub(crate) answer: PlanAnswer<PathPlan>,
    pub(crate) start_index: usize,
    pub(crate) goal_index: usize,
    pub(crate) used_portals: bool,
}

impl WalkResult {
    fn failed(status: u32, used_portals: bool) -> Self {
        Self {
            answer: PlanAnswer {
                status,
                plan: None,
                obstacles: None,
            },
            start_index: 0,
            goal_index: 0,
            used_portals,
        }
    }

    pub(crate) fn unavailable(call: &PlanCall<'_>) -> Self {
        let status = if call.goals.is_empty() {
            3
        } else if call.starts.is_empty() {
            2
        } else {
            1
        };
        Self::failed(status, false)
    }
}

/// Transform a point in the plane, keeping the single precision order of
/// operations. Direction vectors use the same rotation without translation.
fn transform(m: &[[f32; 4]; 4], [x, z]: [f32; 2]) -> [f32; 2] {
    [0, 2].map(|i| (0.0 * m[1][i] + x * m[0][i]) + z * m[2][i] + m[3][i])
}

impl LotConnectivity {
    pub(crate) fn local(&self, p: PlanPoint) -> NodePoint {
        let [x, z] = transform(&self.matrices[0], [p.x, p.z]);
        NodePoint {
            x,
            z,
            level: p.level,
        }
    }

    pub(crate) fn ground_level(&self) -> i32 {
        i32::from(self.shared_area) - 4
    }

    fn local_goals(&self, call: &PlanCall<'_>) -> Vec<PortalGoal> {
        let m = &self.matrices[0];
        call.goals
            .iter()
            .map(|record| {
                let [x, z] = record.facing;
                let [weight, extra] = [0, 2].map(|i| z * m[2][i] + x * m[0][i] + 0.0);
                PortalGoal {
                    point: self.local(PlanPoint {
                        x: record.x,
                        z: record.z,
                        level: record.level,
                    }),
                    weight,
                    extra,
                    index: record.index,
                    size: record.weight,
                }
            })
            .collect()
    }

    fn world_nodes(&self, bounds: Bounds, nodes: &mut [PlanNode]) {
        let m = &self.matrices[1];
        let [width, depth] = bounds.size;
        for n in nodes {
            let [x, y, z] = n.position;
            if i32::from(n.level) == self.ground_level() && !matches!(n.kind, 2 | 3) {
                let outside =
                    |margin| x < margin || x > width - margin || z < margin || z > depth - margin;
                n.flags |= if outside(0.0) {
                    16
                } else if outside(1.0) {
                    8
                } else if outside(bounds.margin) {
                    4
                } else {
                    0
                };
            }
            let [x, z] = [0, 2].map(|i| (x * m[0][i] + m[3][i]) + y * m[1][i] + z * m[2][i]);
            n.position = [x, -100.0, z];
        }
    }
}

struct Route {
    nodes: Vec<PlanNode>,
    obstacles: Option<Vec<PathObstacle>>,
    shift: Option<[f32; 2]>,
}

impl Route {
    fn approach(&mut self) {
        if let (Some([dx, dz]), Some(last)) = (self.shift, self.nodes.last_mut()) {
            let mut actual = *last;
            last.kind = 0;
            actual.position[0] += dx * APPROACH;
            actual.position[2] += dz * APPROACH;
            self.nodes.push(actual);
        }
    }

    fn collect<W: WalkWorld>(
        &mut self,
        world: &W,
        cache: &PortalCheckCache,
        part: &Outcome,
    ) -> Result<(), Unsupported> {
        let Some(obstacles) = &mut self.obstacles else {
            return Ok(());
        };
        if part.cells.len() != part.nodes.len().saturating_sub(2) {
            return Err(Unsupported);
        }
        let mut previous = None;
        for (&cell, node) in part.cells.iter().zip(part.nodes.iter().skip(1)) {
            let key = (cell.x, cell.z, cell.size, cell.level);
            if previous.replace(key) == Some(key) {
                continue;
            }
            world.obstacles(
                cache,
                cell,
                NodePoint {
                    x: node.position[0],
                    z: node.position[2],
                    level: i32::from(node.level),
                },
                obstacles,
            )?;
        }
        Ok(())
    }

    fn append<W: WalkWorld>(
        &mut self,
        world: &W,
        cache: &PortalCheckCache,
        mut part: Outcome,
        exit: Option<&PortalObject>,
        entry: Option<&PortalObject>,
    ) -> Result<(), Unsupported> {
        self.collect(world, cache, &part)?;
        // A portal leg shifts the previously accumulated path, unlike a
        // direct route where the shift is applied after the final leg.
        self.approach();
        if let Some(door) = exit {
            if entry.is_some() && part.nodes.len() == 1 {
                part.nodes.push(part.nodes[0]);
            }
            let first = part.nodes.first_mut().ok_or(Unsupported)?;
            mark(first, door, 3);
            first.cost = door.cost;
        }
        if let Some(door) = entry {
            mark(part.nodes.last_mut().ok_or(Unsupported)?, door, 2);
        }
        self.nodes.extend(part.nodes);
        Ok(())
    }

    fn finish<W: WalkWorld>(
        mut self,
        world: &W,
        lot: &LotConnectivity,
        cache: &PortalCheckCache,
        goal_index: usize,
        used_portals: bool,
    ) -> Result<WalkResult, Unsupported> {
        internal_passages(world, lot, cache, &mut self.nodes, false)?;
        lot.world_nodes(world.bounds()?, &mut self.nodes);
        for obstacle in self.obstacles.iter_mut().flatten() {
            if obstacle.other == lot.lot_id {
                [obstacle.x, obstacle.z] = transform(&lot.matrices[1], [obstacle.x, obstacle.z]);
            }
        }
        Ok(WalkResult {
            answer: PlanAnswer {
                status: 0,
                plan: Some(PathPlan { nodes: self.nodes }),
                obstacles: self.obstacles,
            },
            start_index: 0,
            goal_index,
            used_portals,
        })
    }
}

fn mark(node: &mut PlanNode, portal: &PortalObject, kind: u32) {
    node.kind = kind;
    node.object = portal.owner;
    node.extra = portal.extra;
    node.tag = u32::from(portal.tag);
}

fn components_of(lot: &LotConnectivity, area: u16) -> &[u16] {
    lot.areas
        .get(usize::from(area))
        .map_or(&[], |a| a.components.as_slice())
}

fn transitions<W: WalkWorld>(
    world: &W,
    lot: &LotConnectivity,
    cache: &mut PortalCheckCache,
    query: Query<'_>,
    [from, to]: [u16; 2],
    required: bool,
) -> Result<Option<Vec<u32>>, Unsupported> {
    let mut steps = Vec::new();
    let mut request = PortalRequest {
        start_point: query.start,
        goal_point: query.focus,
        start: (u32::from(from) << 16) | u32::from(START_PORTAL),
        goal: (u32::from(to) << 16) | u32::from(GOAL_PORTAL),
        check: true,
        start_link: START_PORTAL,
        goal_link: START_PORTAL,
        cost_key: world.cost_key(),
    };
    let mut path = SearchGraph::new(world, lot, cache).path(&request, &mut steps)?;
    if path.found && !steps.is_empty() {
        return Ok(Some(steps));
    }
    let roots = components_of(lot, to);
    if roots.len() > 1 {
        for &root in roots {
            let portal = lot.portal(to, root).ok_or(Unsupported)?;
            let end = portal.ends[usize::from(portal.sides[0] != to)];
            steps.clear();
            request.goal_point = end;
            path = SearchGraph::new(world, lot, cache).path(&request, &mut steps)?;
            if path.found
                && !steps.is_empty()
                && components::search(
                    world,
                    lot,
                    cache,
                    Query {
                        start: end,
                        ..query
                    },
                )?
                .status
                    == 0
            {
                return Ok(Some(steps));
            }
        }
    }
    if required {
        return Ok(None);
    }
    if path.closest != request.goal {
        request.goal = path.closest;
        request.goal_point = query.focus;
        SearchGraph::new(world, lot, cache).path(&request, &mut steps)?;
    }
    Ok(Some(steps))
}

fn follow<W: WalkWorld>(
    world: &W,
    lot: &LotConnectivity,
    cache: &mut PortalCheckCache,
    mut query: Query<'_>,
    areas: [u16; 2],
    steps: &[u32],
    mut route: Route,
) -> Result<WalkResult, Unsupported> {
    let path_type = cache.params.map(|p| p.path_type);
    let door = |key: u32, second| {
        let area = (key >> 16) as u16;
        let p = lot.portal(area, key as u16).ok_or(Unsupported)?;
        let end = p.end(path_type, p.sides[0] == area || p.shared_ends(), second);
        Ok::<_, Unsupported>((p, end))
    };
    if steps.len() % 2 != 0 {
        return Err(Unsupported);
    }
    let mut exit = None;
    for (index, crossing) in steps.chunks_exact(2).enumerate() {
        let (entry, end) = door(crossing[0], false)?;
        let part = components::leg(world, lot, cache, query.start, end)?;
        if part.status != 0 {
            let step = FailedStep::Leg {
                crossing: index,
                owner: entry.owner,
            };
            world.trace_failed(step, query.start, end, areas);
            return Ok(WalkResult::failed(part.status, true));
        }
        route.append(world, cache, part, exit, Some(entry))?;
        let (next, start) = door(crossing[1], true)?;
        query.start = start;
        exit = Some(next);
    }
    query.any_area = steps.is_empty() || route.obstacles.is_some();
    let part = components::search(world, lot, cache, query)?;
    if part.status != 0 {
        world.trace_failed(FailedStep::Goal, query.start, query.focus, areas);
        return Ok(WalkResult::failed(part.status, true));
    }
    let goal = part.index;
    route.append(world, cache, part, exit, None)?;
    route.finish(world, lot, cache, goal, true)
}

fn attempt<W: WalkWorld>(
    world: &W,
    lot: &mut LotConnectivity,
    call: &PlanCall<'_>,
    output: PlanOutput,
) -> Result<WalkResult, Unsupported> {
    let collect = matches!(output, PlanOutput::Obstacles);
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: call.params.path_type,
        router: call.params.follower,
    }));
    cache.flags = call.flags | PORTAL_SEARCH | if collect { 15 } else { 0 };
    world.configure(&mut cache);
    lot.seed_geometry(&mut cache);
    let origin = call.starts[0];
    let mut start = lot.local(PlanPoint {
        x: origin.x,
        z: origin.z,
        level: origin.level,
    });
    let focus = lot.local(call.goal);
    let mut goals = lot.local_goals(call);
    let mut route = Route {
        nodes: Vec::new(),
        obstacles: collect.then(Vec::new),
        shift: None,
    };
    if world.wet(start)? != world.wet(focus)? {
        cache.flags |= 1 << 25;
    }
    if let [goal] = goals.as_mut_slice() {
        let [dx, dz] = [goal.weight, goal.extra];
        if dx != 0.0 || dz != 0.0 {
            let offset =
                |value, dir| (f64::from(value) - f64::from(dir) * f64::from(APPROACH)) as f32;
            let test = NodePoint {
                x: offset(goal.point.x, dx),
                z: offset(goal.point.z, dz),
                ..goal.point
            };
            if !world.segment_blocked(&cache, goal.point, test)? {
                route.shift = Some([dx, dz]);
                goal.point = test;
            }
        }
    }
    let open = world.start_open(&cache, start)?;
    if !open && start.level > lot.ground_level() {
        while start.level > 0 && !world.floor_present(start)? {
            start.level -= 1;
        }
    }
    let from = world.area(start)?;
    let to = world.area(focus)?;
    refresh_area(world, lot, from)?;
    if from != to {
        refresh_area(world, lot, to)?;
    }
    lot.seed_geometry(&mut cache);
    let query = Query {
        start,
        focus,
        weight: call.weight,
        goals: &goals,
        any_area: false,
        strict: false,
    };
    if from == to {
        let direct = components::search(world, lot, &mut cache, query)?;
        if direct.status == 0 {
            route.collect(world, &cache, &direct)?;
            route.nodes = direct.nodes;
            route.approach();
            return route.finish(world, lot, &cache, direct.index, false);
        }
        if components_of(lot, from).len() < 2 {
            world.trace_failed(FailedStep::Area, start, focus, [from, to]);
            return Ok(WalkResult::failed(direct.status, false));
        }
    }
    let required = open && !collect;
    if required && (components_of(lot, from).is_empty() || components_of(lot, to).is_empty()) {
        world.trace_failed(FailedStep::Isolated, start, focus, [from, to]);
        return Ok(WalkResult::failed(5, false));
    }
    let Some(steps) = transitions(world, lot, &mut cache, query, [from, to], required)? else {
        world.trace_failed(FailedStep::Portals, start, focus, [from, to]);
        return Ok(WalkResult::failed(5, true));
    };
    follow(world, lot, &mut cache, query, [from, to], &steps, route)
}

/// Retry an unreachable focus with the first goal of each remaining area.
pub(crate) fn walk<W: WalkWorld>(
    world: &W,
    lot: &mut LotConnectivity,
    call: &PlanCall<'_>,
    output: PlanOutput,
) -> Result<WalkResult, Unsupported> {
    if call.goals.is_empty() || call.starts.is_empty() {
        return Ok(WalkResult::unavailable(call));
    }
    let mut result = attempt(world, lot, call, output)?;
    if result.answer.status != 5 {
        return Ok(result);
    }
    let mut rooms = BTreeSet::from([world.area(lot.local(call.goal))?]);
    for g in call.goals {
        let goal = PlanPoint {
            x: g.x,
            z: g.z,
            level: g.level,
        };
        let room = world.area(lot.local(goal))?;
        if !rooms.insert(room) && (room > 16 || call.goals.len() != 2 || goal == call.goal) {
            continue;
        }
        let next = attempt(
            world,
            lot,
            &PlanCall {
                goal,
                weight: g.weight,
                ..*call
            },
            output,
        )?;
        if next.answer.status == 0 {
            return Ok(next);
        }
        result.used_portals = next.used_portals;
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
