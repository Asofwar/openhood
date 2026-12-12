//! Portal-level searches of the TS3W lot planner.
//!
//! * `0x63E340` — A* between two portal-graph nodes; returns the portal
//!   transitions of the path and the node closest to the goal;
//! * `0x63EC40` — flood (uniform cost) from one node collecting the reachable
//!   members of a target set;
//! * `0x6274D0` — the A* heuristic, `0x626540` — node positions.
//!
//! A node id is `(area << 16) | portal`: the high half indexes the area table
//! of the planner world (`+0x90`, 0x44-byte records), the low half a portal
//! of that area. The low halves `0xFFFE` and `0xFFFF` are the search start
//! and goal points held in the search context.
//!
//! Neighbors (`0x63DF60`) and edge costs (`0x634500`) come from
//! [`PortalGraph`]; [`AreaGraph`] answers them with the ports in
//! `portal_neighbors` and `portal_cost`.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::open_list::{OpenEntry, OpenList};
use super::portal_cost::{self, PortalCostWorld};
use super::portal_neighbors::{self, PortalAreas};

/// Low half of the start point node.
pub(crate) const START_PORTAL: u16 = 0xFFFE;
/// Low half of the goal point node.
pub(crate) const GOAL_PORTAL: u16 = 0xFFFF;
/// `0xFEB5B0`: an edge cost at or above this blocks the edge.
const BLOCKED_COST: f64 = 1.0e6;
/// `0xFBBFF0`: weight of the squared level difference in the heuristic.
const LEVEL_WEIGHT: f64 = 9.0;

/// Position of a graph node as `0x626540` returns it: two coordinates and
/// the level (`+0x00`, `+0x04`, `+0x08`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct NodePoint {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) level: i32,
}

/// The search object `this` of `0x63E340`/`0x63EC40`, read and updated by
/// the neighbor function `0x63DF60`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalContext {
    /// `+0x04`: portal linked to the start point, resolved lazily by
    /// `0x633FA0` while it holds `0xFFFE`; `0xFFFF` means none.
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
    /// `0x626540` for an ordinary node: the portal `node & 0xFFFF` of the
    /// area record `node >> 16` (table `+0x90`), position from
    /// `0x64E910(portal, job, side, 0)` where `side` is set when the portal's
    /// area `+0x48` equals the node's area or bit 1 of `+0x58` is set.
    /// `None` (no such area or portal) reads the zero point `0x11CF004`.
    fn portal_point(&self, node: u32) -> Option<NodePoint>;
    /// `0x63DF60(context, cache, world, node, out, check)`: appends the
    /// neighbors of `node` to `out` in native order.
    fn neighbors(&self, context: &mut PortalContext, node: u32, check: bool, out: &mut Vec<u32>);
    /// `0x634500(context, cache, world, from, to, key)`: the x87 edge cost.
    fn edge_cost(&self, context: &PortalContext, from: u32, to: u32, key: u64) -> f64;
}

/// `0x626540`: position of any node of a search.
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

/// `0x6274D0`: `sqrt(dx² + dz² + 9·dlevel²)` on the x87 stack (53-bit
/// precision, which `f64` reproduces for these operations).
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

/// Inputs of `0x63E340` that are not graph data.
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
    /// `0x81C920(0x8294E0(world, job))`: the 64-bit value at `+0x78` of the
    /// job's object, zero without one; passed to every edge cost.
    pub(crate) cost_key: u64,
}

/// Outputs of `0x63E340`.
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

/// `0x63E340`: A* from `start` to `goal` over the portal graph.
///
/// On success the area changes of the path are appended to `transitions`
/// (argument 7) as `(exit, entry)` pairs walking back from the goal, and
/// then the whole vector is reversed, as the native code does.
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

/// The reconstruction of `0x63E340`: from the goal back to the start, a
/// change of the high half between a node and its parent appends the node
/// and then the parent. A missing parent reads as 0 (`0xB34440` inserts a
/// zero entry).
///
/// TS3W would loop forever on a parent chain that never reaches the start;
/// OpenHood stops after as many steps as there are parents.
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

/// `0x63EC40`: uniform-cost flood from `start` (argument 3) that inserts
/// every popped member of `targets` (argument 4) into `found` (argument 5).
///
/// Returns the size of `found` when it is not empty; otherwise `-1` when
/// some edge was blocked (cost at least `1e6`), else 0. The context gets
/// `start_link = start & 0xFFFF`, `goal_link = 0xFFFF`, both points at the
/// start node and `goal_area = 0xFFFF`.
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

/// The portal graph of a planner world with every graph query ported:
/// node positions (`0x626540`), neighbors (`0x63DF60`) and edge costs
/// (`0x634500`).
pub(crate) struct AreaGraph<'w, W>(pub(crate) &'w W);

impl<W: PortalAreas + PortalCostWorld> PortalGraph for AreaGraph<'_, W> {
    /// `0x626540` for an ordinary node: the portal's end on the node's side
    /// (its first side is the node's area, or the portal shares its ends)
    /// for the job's path type (`0x64E910(job, side, 0)`).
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
