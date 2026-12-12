//! Portal A* and uniform-cost flood for a lot.
//!
//! A* returns portal transitions and the closest node to the goal. Flood
//! collects reachable target nodes. Both searches encode nodes as
//! `(area << 16) | portal`. The high half indexes 0x44-byte area records at
//! `+0x90`. The low half selects a local portal or the context's start
//! (`0xFFFE`) or goal (`0xFFFF`).
//!
//! [`PortalGraph`] supplies positions, neighbors and edge costs. [`AreaGraph`]
//! uses `portal_neighbors` and `portal_cost` for these queries.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::open_list::{OpenEntry, OpenList};
use super::portal_cost::{self, PortalCostWorld};
use super::portal_neighbors::{self, PortalAreas};

/// Low half of the start point node.
pub(crate) const START_PORTAL: u16 = 0xFFFE;
/// Low half of the goal point node.
pub(crate) const GOAL_PORTAL: u16 = 0xFFFF;
/// An edge at or above this cost is blocked.
const BLOCKED_COST: f64 = 1.0e6;
/// Weight of the squared level difference in the heuristic.
const LEVEL_WEIGHT: f64 = 9.0;

/// Graph node coordinates and level (`+0x00`, `+0x04`, `+0x08`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct NodePoint {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) level: i32,
}

/// Search state shared with neighbor enumeration during A* and flood.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalContext {
    /// Start portal (`+0x04`). Resolve on demand while `0xFFFE`, with `0xFFFF`
    /// indicating no link.
    pub(crate) start_link: u16,
    /// `+0x06`: the same for the goal point.
    pub(crate) goal_link: u16,
    /// `+0x08..+0x10`
    pub(crate) start: NodePoint,
    /// `+0x14..+0x1C`
    pub(crate) goal: NodePoint,
    /// `+0x20`: area of the goal node (`0xFFFF` in the flood).
    pub(crate) goal_area: u16,
}

/// The portal graph the searches walk. Implemented by the planner world.
pub(crate) trait PortalGraph {
    /// Look up portal `node & 0xFFFF` of area `node >> 16` in table `+0x90`.
    /// Select its end for the job with second-end flag 0. Use side one if
    /// `+0x48` equals this area or bit 1 of `+0x58` is set. A missing area or
    /// portal gives `None`, interpreted as the zero point.
    fn portal_point(&self, node: u32) -> Option<NodePoint>;
    /// Append neighbors of `node` to `out` in native order.
    fn neighbors(&self, context: &mut PortalContext, node: u32, check: bool, out: &mut Vec<u32>);
    /// Edge cost for the search context and key in x87 precision.
    fn edge_cost(&self, context: &PortalContext, from: u32, to: u32, key: u64) -> f64;
}

/// Resolve a portal position or one of the search endpoints.
pub(crate) fn node_point<G: PortalGraph>(
    graph: &G,
    context: &PortalContext,
    node: u32,
) -> NodePoint {
    let portal = (node & 0xFFFF) as u16;
    if portal & 0xFFF0 != 0xFFF0 {
        if let Some(point) = graph.portal_point(node) {
            return point;
        }
    }
    match portal {
        START_PORTAL => context.start,
        GOAL_PORTAL => context.goal,
        _ => NodePoint::default(),
    }
}

/// Estimate `sqrt(dx² + dz² + 9·dlevel²)` with the 53-bit precision of the x87
/// operations, represented here by `f64`.
pub(crate) fn heuristic<G: PortalGraph>(
    graph: &G,
    context: &PortalContext,
    node: u32,
    goal: u32,
) -> f64 {
    let a = node_point(graph, context, node);
    let b = node_point(graph, context, goal);
    let level = f64::from(a.level.wrapping_sub(b.level));
    let dz = f64::from(a.z) - f64::from(b.z);
    let dx = f64::from(a.x) - f64::from(b.x);
    (dx * dx + dz * dz + level * level * LEVEL_WEIGHT).sqrt()
}

/// A node of the open-node hash ("Routing/opennodes"): `+0x00` id,
/// `+0x04` cost so far, `+0x08` estimate, `+0x14` bucket (`-1` when closed).
#[derive(Clone, Copy, Debug)]
struct SearchNode {
    g: f32,
    f: f32,
    bucket: i32,
}

impl OpenEntry for SearchNode {
    fn cost(&self) -> f32 {
        self.f
    }
    fn bucket(&self) -> i32 {
        self.bucket
    }
    fn set_bucket(&mut self, bucket: i32) {
        self.bucket = bucket;
    }
}

/// Nodes, their arena handles, the open list, the closed set and the parent
/// map shared by both searches.
struct Search {
    arena: Vec<SearchNode>,
    handles: HashMap<u32, usize>,
    ids: Vec<u32>,
    open: OpenList,
    closed: HashSet<u32>,
    came_from: HashMap<u32, u32>,
}

/// What happened to one neighbor.
enum Relaxed {
    Skipped,
    /// The neighbor was added or improved; the A* compares its estimate.
    Changed(usize),
}

impl Search {
    fn new(start: u32) -> Self {
        let mut search = Self {
            arena: Vec::new(),
            handles: HashMap::new(),
            ids: Vec::new(),
            open: OpenList::new(),
            closed: HashSet::new(),
            came_from: HashMap::new(),
        };
        // The start enters with zero cost and zero estimate.
        let handle = search.add(start, 0.0, 0.0);
        search.open.insert(&mut search.arena, handle);
        search
    }

    fn add(&mut self, id: u32, g: f32, f: f32) -> usize {
        let handle = self.arena.len();
        self.arena.push(SearchNode { g, f, bucket: -1 });
        self.ids.push(id);
        self.handles.insert(id, handle);
        handle
    }

    /// The head of the lowest bucket; `None` once the list is empty.
    fn current(&self) -> Option<usize> {
        if !self.open.has_nodes() {
            return None;
        }
        self.open.peek()
    }

    /// Pop the head, mark it closed (`+0x14 = -1`, closed set).
    fn close(&mut self, handle: usize) {
        self.open.pop_head();
        self.arena[handle].bucket = -1;
        self.closed.insert(self.ids[handle]);
    }

    /// The neighbor step both searches share. `estimate` gives the f-value
    /// of a node from its new g-value and is called only when it changes.
    fn relax(
        &mut self,
        current: usize,
        neighbor: u32,
        step: f32,
        estimate: &mut impl FnMut(u32, f32) -> f32,
    ) -> Relaxed {
        let g = self.arena[current].g + step;
        let parent = self.ids[current];
        match self.handles.get(&neighbor).copied() {
            None => {
                let handle = self.add(neighbor, g, 0.0);
                self.came_from.insert(neighbor, parent);
                self.arena[handle].f = estimate(neighbor, g);
                self.open.insert(&mut self.arena, handle);
                Relaxed::Changed(handle)
            }
            Some(handle) => {
                let node = self.arena[handle];
                // Only a strictly lower cost (no NaN) replaces the parent.
                if node.bucket < 0 || node.g.partial_cmp(&g) != Some(std::cmp::Ordering::Greater) {
                    return Relaxed::Skipped;
                }
                self.came_from.insert(neighbor, parent);
                self.arena[handle].g = g;
                self.arena[handle].f = estimate(neighbor, g);
                self.open.update(&mut self.arena, handle);
                Relaxed::Changed(handle)
            }
        }
    }
}

/// Inputs to portal A* apart from the graph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PortalRequest {
    /// Arguments 3 and 4: start and goal points (context `+0x08`, `+0x14`).
    pub(crate) start_point: NodePoint,
    pub(crate) goal_point: NodePoint,
    /// Arguments 5 and 6.
    pub(crate) start: u32,
    pub(crate) goal: u32,
    /// Argument 9, passed to every neighbor query.
    pub(crate) check: bool,
    /// Arguments 10 and 11 (context `+0x04`, `+0x06`).
    pub(crate) start_link: u16,
    pub(crate) goal_link: u16,
    /// 64-bit field `+0x78` of the job's filter object, or zero when absent.
    /// Every edge cost uses this key.
    pub(crate) cost_key: u64,
}

/// Portal transitions and closest node returned by A*.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PortalPath {
    /// Return value: the goal was popped from the open list.
    pub(crate) found: bool,
    /// Argument 8: the node with the smallest heuristic seen (the start
    /// until a neighbor beats it).
    pub(crate) closest: u32,
    /// The search context as the neighbor function left it.
    pub(crate) context: PortalContext,
}

/// Run A* from `start` to `goal`. On success trace area changes backwards, then
/// reverse all of `transitions` (argument 7) to obtain `(exit, entry)` pairs in
/// path order.
pub(crate) fn find_path<G: PortalGraph>(
    graph: &G,
    request: &PortalRequest,
    transitions: &mut Vec<u32>,
) -> PortalPath {
    let mut context = PortalContext {
        start_link: request.start_link,
        goal_link: request.goal_link,
        start: request.start_point,
        goal: request.goal_point,
        goal_area: (request.goal >> 16) as u16,
    };
    let mut search = Search::new(request.start);
    let mut closest = request.start;
    // `fstp` of the first estimate.
    let mut best = heuristic(graph, &context, request.start, request.goal) as f32;
    let mut neighbors = Vec::new();
    while let Some(handle) = search.current() {
        let id = search.ids[handle];
        if id == request.goal {
            trace_back(&search, request.start, request.goal, transitions);
            return PortalPath {
                found: true,
                closest,
                context,
            };
        }
        search.close(handle);
        neighbors.clear();
        graph.neighbors(&mut context, id, request.check, &mut neighbors);
        for &neighbor in &neighbors {
            if search.closed.contains(&neighbor) {
                continue;
            }
            let cost = graph.edge_cost(&context, id, neighbor, request.cost_key);
            if cost >= BLOCKED_COST {
                continue;
            }
            // `fst` of the estimate, then `fadd` of g to the unrounded value.
            let mut estimate_h = 0.0f32;
            let mut estimate = |node: u32, g: f32| {
                let h = heuristic(graph, &context, node, request.goal);
                estimate_h = h as f32;
                (h + f64::from(g)) as f32
            };
            if let Relaxed::Changed(_) = search.relax(handle, neighbor, cost as f32, &mut estimate)
            {
                if best > estimate_h {
                    best = estimate_h;
                    closest = neighbor;
                }
            }
        }
    }
    PortalPath {
        found: false,
        closest,
        context,
    }
}

/// Follow parents from the goal to the start. Whenever the high halves differ,
/// append the node and then its parent. A missing parent reads as 0. Bound
/// traversal by the parent count to stop cycles.
fn trace_back(search: &Search, start: u32, goal: u32, out: &mut Vec<u32>) {
    let mut node = goal;
    let mut steps = 0usize;
    while node != start && steps <= search.came_from.len() {
        let parent = search.came_from.get(&node).copied().unwrap_or(0);
        if (node ^ parent) & 0xFFFF_0000 != 0 {
            out.push(node);
            out.push(parent);
        }
        node = parent;
        steps += 1;
    }
    out.reverse();
}

/// Flood by uniform cost from `start` (argument 3). Insert popped members of
/// `targets` (4) into `found` (5). Return the size of `found` including prior
/// entries. If empty, return `-1` when any edge was blocked (cost at least
/// `1e6`), otherwise 0. Initialize `start_link = start & 0xFFFF`,
/// `goal_link = 0xFFFF`, both points at the start and `goal_area = 0xFFFF`.
pub(crate) fn flood<G: PortalGraph>(
    graph: &G,
    start: u32,
    targets: &BTreeSet<u32>,
    found: &mut BTreeSet<u32>,
    cost_key: u64,
) -> i32 {
    let mut context = PortalContext {
        start_link: (start & 0xFFFF) as u16,
        goal_link: GOAL_PORTAL,
        ..PortalContext::default()
    };
    let point = node_point(graph, &context, start);
    context.start = point;
    context.goal = point;
    context.goal_area = 0xFFFF;
    let mut search = Search::new(start);
    let mut blocked = false;
    let mut neighbors = Vec::new();
    while let Some(handle) = search.current() {
        let id = search.ids[handle];
        if targets.contains(&id) {
            found.insert(id);
        }
        search.close(handle);
        neighbors.clear();
        graph.neighbors(&mut context, id, false, &mut neighbors);
        for &neighbor in &neighbors {
            if search.closed.contains(&neighbor) {
                continue;
            }
            let cost = graph.edge_cost(&context, id, neighbor, cost_key);
            if cost >= BLOCKED_COST {
                blocked = true;
                continue;
            }
            search.relax(handle, neighbor, cost as f32, &mut |_, g| g);
        }
    }
    if !found.is_empty() {
        i32::try_from(found.len()).unwrap_or(i32::MAX)
    } else if blocked {
        -1
    } else {
        0
    }
}

/// Portal graph backed by the world's area table, neighbor walk and edge cost
/// queries.
pub(crate) struct AreaGraph<'w, W>(pub(crate) &'w W);

impl<W: PortalAreas + PortalCostWorld> PortalGraph for AreaGraph<'_, W> {
    /// Select the portal end for the job's path type with second-end flag 0.
    /// Use side one if it matches the node's area or the portal shares its
    /// ends.
    fn portal_point(&self, node: u32) -> Option<NodePoint> {
        let area = (node >> 16) as u16;
        let portal = self.0.portal(area, (node & 0xFFFF) as u16)?;
        let side = portal.sides[0] == area || portal.shared_ends();
        Some(portal.end(self.0.path_type(), side, false))
    }

    fn neighbors(&self, context: &mut PortalContext, node: u32, check: bool, out: &mut Vec<u32>) {
        portal_neighbors::neighbors(self.0, context, node, check, out);
    }

    fn edge_cost(&self, context: &PortalContext, from: u32, to: u32, key: u64) -> f64 {
        portal_cost::edge_cost(self.0, context, from, to, key)
    }
}
