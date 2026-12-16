//! Plans, movement transitions and final route geometry.
//! See docs/scriptcore/RoutePath.md for the compatibility contract.

use std::collections::BTreeSet;

use crate::route_plan::Unsupported;

use super::job::{
    GoalRecord, PlanAnswer, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord,
};
use super::{streets::Components, world_grid::WorldGrid};

pub(crate) mod advance;
mod approach;
mod assemble;
mod connect;
mod endpoints;
mod links;
mod network;
mod ray;
mod retry;
mod surface;
mod water_wall;
pub(crate) use links::waypoint_lot;
pub(crate) use ray::{clear_ray, corridor_blocked, crossing, intersect, lot_ray, LotCrossing, Ray};
pub(crate) use water_wall::water_wall;
pub(crate) mod segments;
pub(crate) mod split;

#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
pub(crate) mod test_world;

#[cfg(test)]
mod subpath_tests;

/// One job may retry with different movement options and private endpoints.
pub(crate) fn plan_path(
    world: &impl PathWorld,
    call: &PlanCall<'_>,
    start_index: &mut usize,
    goal_index: &mut usize,
    output: PlanOutput,
) -> Result<PlanAnswer<PathPlan>, Unsupported> {
    let mut chosen = approach::Selection {
        start: *start_index,
        goal: *goal_index,
    };
    let result = retry::run(world, *call, output, |request, pass, update| {
        let mut private = approach::Selection::default();
        let selected = if update { &mut chosen } else { &mut private };
        match approach::attempt(world, &request, pass, selected)? {
            approach::Attempt::Done(answer) => Ok(answer),
            approach::Attempt::World(ends) => {
                let route = endpoints::Route::new(request, ends, *selected, pass)?;
                route.finish(world, selected)
            }
        }
    })?;
    *start_index = chosen.start;
    *goal_index = chosen.goal;
    Ok(result)
}

impl endpoints::Route<'_> {
    fn finish(
        mut self,
        world: &impl PathWorld,
        selected: &mut approach::Selection,
    ) -> Result<PlanAnswer<PathPlan>, Unsupported> {
        let mut plan = PathPlan::default();
        let connection = self.connect(world, super::streets::reselect)?;
        let mut status = match &connection {
            connect::Connection::Failure(code) => *code,
            connect::Connection::Direct => {
                if self.pass.wants_plan() {
                    let [start, goal] = self.ends.points;
                    let [from, to] = self.ends.heights;
                    plan.append_straight(
                        PlanPoint { level: 0, ..start },
                        from,
                        PlanPoint { level: 0, ..goal },
                        to,
                    );
                }
                0
            }
            connect::Connection::Chain(keys) => self.assemble(world, keys, &mut plan)?,
        };
        if status == 0 {
            self.selected.goal =
                approach::match_goal(self.call.goals, self.ends.points[1], self.selected.goal);
            *selected = self.selected;
            if matches!(connection, connect::Connection::Chain(_)) {
                world.analyze_streets(
                    &mut plan,
                    self.call.flags,
                    self.call.mode,
                    self.call.params,
                )?;
                if !selected.postprocess(world, &self.call, &mut plan, true)? {
                    status = 7;
                }
            } else if self.pass.wants_plan() {
                selected.postprocess(world, &self.call, &mut plan, true)?;
            }
        }
        Ok(PlanAnswer {
            status,
            plan: (status == 0 && self.pass.wants_plan()).then_some(plan),
            obstacles: self.obstacles,
        })
    }
}

/// Lot attributes consulted during route selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lot {
    pub(crate) id: u64,
    pub(crate) special: bool,
    pub(crate) submerged: bool,
    pub(crate) houseboat: bool,
}

/// Height sampling mode for preparing endpoints and recovering a water start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Height {
    /// The floor of level zero on special lots.
    Ground,
    /// Routing surface, with lot subdivisions, at the given level.
    Surface,
    /// Routing surface without the level check.
    OffLevel,
}

/// The world cell map and its half-open XZ bounds.
pub(crate) struct Grid<'a> {
    pub(crate) bounds: [f32; 4],
    pub(crate) cells: &'a WorldGrid,
}

fn start_point(start: StartRecord) -> PlanPoint {
    PlanPoint {
        x: start.x,
        z: start.z,
        level: start.level,
    }
}

fn goal_point(goal: GoalRecord) -> PlanPoint {
    PlanPoint {
        x: goal.x,
        z: goal.z,
        level: goal.level,
    }
}

/// Result of the portal search, including a request to try the world graph.
#[derive(Debug)]
pub(crate) struct PortalPlan {
    pub(crate) answer: PlanAnswer<PathPlan>,
    pub(crate) start_index: usize,
    pub(crate) goal_index: usize,
    pub(crate) used_portals: bool,
}

/// Data supplied by the saved world to the path planner.
pub(crate) trait PathWorld {
    fn lot(&self, point: PlanPoint) -> Result<Option<Lot>, Unsupported>;
    fn height(&self, point: PlanPoint, kind: Height) -> Result<f32, Unsupported>;
    fn water_at(&self, point: PlanPoint) -> Result<bool, Unsupported>;
    fn water_wall(&self, lot: u64, at: PlanPoint) -> Result<bool, Unsupported>;
    fn sea_level(&self) -> f32;
    fn grid(&self) -> Result<Option<Grid<'_>>, Unsupported>;
    fn world_enabled(&self) -> bool;
    fn graph(&self) -> Result<&oh_formats::world_routing::Graph, Unsupported>;
    fn components(&self) -> Result<&Components, Unsupported>;
    fn waypoint_allowed(&self, point: [f32; 2]) -> Result<bool, Unsupported>;
    fn waypoint_blocked(&self, key: Waypoint) -> Result<bool, Unsupported>;
    fn point_rejection(&self, point: [f32; 2], radius: f32) -> Result<u32, Unsupported>;
    fn exit_root(&self, key: Waypoint) -> Result<u32, Unsupported>;
    fn exit_point(
        &self,
        lot: u64,
        key: Waypoint,
        world_space: bool,
    ) -> Result<Option<[f32; 2]>, Unsupported>;
    fn goal_clear(
        &self,
        lot: u64,
        world_point: PlanPoint,
        params: &PlanParams,
    ) -> Result<bool, Unsupported>;
    fn postprocess(
        &self,
        plan: &mut PathPlan,
        start: &StartRecord,
        goal: &GoalRecord,
        flags: u32,
        adjust: bool,
        params: &PlanParams,
    ) -> Result<bool, Unsupported>;
    fn portal_path(
        &self,
        lot: u64,
        call: &PlanCall<'_>,
        output: PlanOutput,
    ) -> Result<PortalPlan, Unsupported>;
    fn reached_exits(
        &self,
        lot: u64,
        params: &PlanParams,
        point: PlanPoint,
        strict: bool,
    ) -> Result<BTreeSet<u32>, Unsupported>;
    fn internal_passages(
        &self,
        lot: u64,
        params: &PlanParams,
        plan: &mut PathPlan,
    ) -> Result<(), Unsupported>;
    /// The owner's build categories and whether it is the ocean portal owner.
    fn portal_object(&self, object: u64) -> Result<Option<(u32, bool)>, Unsupported>;
    fn segment_blocked(
        &self,
        from: [f32; 2],
        to: [f32; 2],
        params: &PlanParams,
        water: bool,
    ) -> Result<bool, Unsupported>;
    fn crossing(&self, from: [f32; 2], to: [f32; 2]) -> Result<Option<LotCrossing>, Unsupported>;
    fn lot_ray(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        params: &PlanParams,
        permit_obstacles: bool,
    ) -> Result<bool, Unsupported>;
    fn corridor_blocked(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        radius: f32,
        params: &PlanParams,
    ) -> Result<bool, Unsupported>;
    fn world_ray(
        &self,
        mask: u32,
        from: [f32; 2],
        to: [f32; 2],
        step: f32,
        radius: f32,
        params: &PlanParams,
    ) -> Result<bool, Unsupported>;
    fn append_lot(
        &self,
        call: &PlanCall<'_>,
        cells: &[u32],
        endpoints: [[f32; 2]; 2],
        plan: &mut PathPlan,
        obstacles: Option<&mut Vec<PathObstacle>>,
    ) -> Result<bool, Unsupported>;
    fn lot_exits(
        &self,
        lot: Option<u64>,
        from: PlanPoint,
        to: PlanPoint,
        reachable: &BTreeSet<u32>,
        params: &PlanParams,
        options: u32,
    ) -> Result<LotExits, Unsupported>;
    fn closest_wps(
        &self,
        sides: &mut [LotExits; 2],
        points: [PlanPoint; 2],
        params: &PlanParams,
        options: [u32; 2],
        flags: u32,
        side: usize,
    ) -> Result<Option<Waypoint>, Unsupported>;
    fn same_component(&self, points: [PlanPoint; 2]) -> Result<bool, Unsupported>;
    fn lot_waypoint(&self, lot: u64) -> Result<Option<Waypoint>, Unsupported>;
    #[allow(clippy::too_many_arguments)]
    fn waypoints(
        &self,
        from: [f32; 2],
        to: [f32; 2],
        lot: Option<u64>,
        ignore_lot: bool,
        flags: u32,
        params: &PlanParams,
        skip_ray: bool,
        limit: usize,
    ) -> Result<Vec<Waypoint>, Unsupported>;
    fn analyze_streets(
        &self,
        data: &mut PathPlan,
        flags: u32,
        mode: u32,
        params: &PlanParams,
    ) -> Result<(), Unsupported>;
}

/// A point of a plan, before the job splits it into subpaths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlanNode {
    /// World X, Y and Z.
    pub(crate) position: [f32; 3],
    pub(crate) level: i16,
    pub(crate) flags: u16,
    pub(crate) cost: f32,
    pub(crate) height: f32,
    pub(crate) weight: f32,
    pub(crate) kind: u32,
    pub(crate) object: u64,
    pub(crate) extra: u32,
    pub(crate) tag: u32,
    pub(crate) indices: [u16; 3],
    pub(crate) data: u32,
}

impl Default for PlanNode {
    fn default() -> Self {
        Self {
            position: [0.0, -100.0, 0.0],
            level: 0,
            flags: 0,
            cost: 0.0,
            height: -999.0,
            weight: 1.0,
            kind: 0,
            object: 0,
            extra: 0,
            tag: 0xB828,
            indices: [0; 3],
            data: 0,
        }
    }
}

/// Intermediate result shared by the lot and world searches.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PathPlan {
    pub(crate) nodes: Vec<PlanNode>,
}

impl PathPlan {
    fn append_straight(&mut self, start: PlanPoint, start_y: f32, goal: PlanPoint, goal_y: f32) {
        for (point, y, kind) in [(start, start_y, 6), (goal, goal_y, 7)] {
            self.nodes.push(PlanNode {
                position: [point.x, y, point.z],
                level: point.level as i16,
                kind,
                ..PlanNode::default()
            });
        }
    }
}

/// Tile and local index of a vertex of the world routing graph.
pub(crate) type Waypoint = [u16; 2];

/// One reachable exit and its connection to the world path.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LotExit {
    pub(crate) portal: u16,
    pub(crate) waypoint: Waypoint,
    pub(crate) point: [f32; 2],
    pub(crate) own: f32,
    pub(crate) other: f32,
    pub(crate) cost: f32,
    pub(crate) road: bool,
    pub(crate) main: bool,
    pub(crate) sidewalk: bool,
}

/// The exits on one side of a world path and their distance ranges.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LotExits {
    pub(crate) lot: Option<u64>,
    pub(crate) flags: u32,
    pub(crate) exits: Vec<LotExit>,
    pub(crate) min_own: f32,
    pub(crate) max_own: f32,
    pub(crate) min_other: f32,
    pub(crate) max_other: f32,
    pub(crate) main: Option<u16>,
    pub(crate) boundary: Option<u16>,
    pub(crate) level: i32,
    pub(crate) area: u16,
}

impl Default for LotExits {
    fn default() -> Self {
        Self {
            lot: None,
            flags: 0,
            exits: Vec::new(),
            min_own: f32::MAX,
            max_own: f32::MIN_POSITIVE,
            min_other: f32::MAX,
            max_other: f32::MIN_POSITIVE,
            main: None,
            boundary: None,
            level: 0,
            area: 4,
        }
    }
}

/// A 48-byte path node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PathNode {
    /// `+0x00`: segment start.
    pub(crate) point: [f32; 4],
    /// `+0x10`: unit direction of the segment.
    pub(crate) direction: [f32; 4],
    /// `+0x20`: segment length; the end is `point + direction·length`.
    pub(crate) length: f32,
    /// `+0x24`: distance from the path start, written by [`RoutingPath::finalize`].
    pub(crate) start_distance: f32,
    /// `+0x28`: segment group, renumbered by [`RoutingPath::finalize`].
    pub(crate) segment: u32,
    /// Per-node movement and end-of-route flags.
    pub(crate) flags: u32,
}

/// One 0x28-byte record copied from the obstacle pass into the subpath's vector
/// at `+0xD0`, read via vslot `0x164`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PathObstacle {
    /// `+0x00`: internal blocker kind of the planner.
    pub(crate) kind: u32,
    /// Blocking object (`+0x08`). Failure reporting skips the follower.
    pub(crate) object: u64,
    /// Second ID (`+0x10`), unused in the failure report.
    pub(crate) other: u64,
    /// `+0x18`, `+0x1C`: world X and Z.
    pub(crate) x: f32,
    pub(crate) z: f32,
    /// `+0x20`
    pub(crate) level: i32,
}

/// One path notification in traversal order. The event payload survives
/// segment splits and renumbering; its distance is local to the path.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct InterestPoint {
    pub(crate) kind: u32,
    pub(crate) location: [f32; 3],
    pub(crate) source: [f32; 3],
    pub(crate) direction: [f32; 3],
    pub(crate) object: u64,
    pub(crate) data: [u32; 2],
    pub(crate) segment: u32,
    pub(crate) distance: f32,
}

#[cfg(test)]
impl InterestPoint {
    pub(crate) fn on(segment: u32) -> Self {
        Self {
            segment,
            ..Self::default()
        }
    }
}

/// One subpath of the route list `+0xE0`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RoutingPath {
    pub(crate) nodes: Vec<PathNode>,
    /// Movement type and transition data emitted by the subpath split.
    pub(crate) hash: u32,
    pub(crate) fields: [u32; 2],
    pub(crate) vector: [f32; 4],
    /// The terminal horizontal orientation, as an XYZW quaternion.
    pub(crate) rotation: [f32; 4],
    /// `+0xD0`: obstacles of a failed plan.
    pub(crate) obstacles: Vec<PathObstacle>,
    pub(crate) interests: Vec<InterestPoint>,
    /// Owners already crossed when a script changed the traveller's profile.
    pub(crate) profile_obstacles: Vec<u64>,
    /// `+0x8C`
    pub(crate) length: f32,
    /// `+0x94`: planner status of the subpath.
    pub(crate) status: u32,
}

impl RoutingPath {
    /// Finish the subpath (vslot `0x44`) by numbering segment groups
    /// `0, 1, ...` in node order, accumulating distances from the start and
    /// storing the length. Start a new group when a node's group differs from
    /// the previous node's new number, or from 0 for the first node. Renumber
    /// interest points with their groups.
    pub(crate) fn finalize(&mut self) {
        let mut total = 0.0f32;
        let mut previous = 0u32;
        let mut number = 0u32;
        for index in 0..self.nodes.len() {
            let old = self.nodes[index].segment;
            if old != previous {
                if index > 0 {
                    number = number.wrapping_add(1);
                }
                if old != number {
                    for point in &mut self.interests {
                        if point.segment == old {
                            point.segment = number;
                        }
                    }
                }
            }
            let node = &mut self.nodes[index];
            node.start_distance = total;
            node.segment = number;
            total += node.length;
            previous = number;
        }
        self.length = total;
    }
}

impl RoutingPath {
    /// First world-space position of this subpath.
    pub(crate) fn start_point(&self) -> Option<[f32; 3]> {
        let [x, y, z, _] = self.nodes.first()?.point;
        Some([x, y, z])
    }

    /// End of the last segment in world space.
    pub(crate) fn end_point(&self) -> Option<[f32; 3]> {
        let last = self.nodes.last()?;
        Some(std::array::from_fn(|axis| {
            last.direction[axis] * last.length + last.point[axis]
        }))
    }

    /// Point markers for tests of the route frame without a movement job.
    #[cfg(test)]
    pub(crate) fn from_points(points: &[[f32; 3]]) -> Self {
        Self {
            nodes: points
                .iter()
                .map(|&[x, y, z]| PathNode {
                    point: [x, y, z, 0.0],
                    ..PathNode::default()
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Collect the world-space positions for path inspection.
    pub(crate) fn points(&self) -> Vec<[f32; 3]> {
        let mut points: Vec<[f32; 3]> = self
            .nodes
            .iter()
            .map(|node| [node.point[0], node.point[1], node.point[2]])
            .collect();
        points.extend(self.end_point());
        points
    }
}

/// Sum subpath lengths (vslot `0x12C`) in list order, rounding to `f32` after
/// each addition, for route length `+0xA4`.
pub(crate) fn route_length(subpaths: &[RoutingPath]) -> f32 {
    subpaths.iter().fold(0.0f32, |sum, path| path.length + sum)
}

/// Planning succeeds if a first subpath exists with status below 3.
pub(crate) fn planned(subpaths: &[RoutingPath]) -> bool {
    subpaths.first().is_some_and(|path| path.status < 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_plan_preserves_levels_and_sets_endpoint_metadata() {
        let start = PlanPoint {
            x: 4.0,
            z: 7.0,
            level: -1,
        };
        let end = PlanPoint {
            x: 3.5,
            z: 0.0,
            level: 2,
        };
        let mut plan = PathPlan::default();
        plan.append_straight(start, 2.5, end, 10.0);
        let [first, last] = &plan.nodes[..] else {
            panic!("expected a single segment");
        };
        assert_eq!(first.position, [4.0, 2.5, 7.0]);
        assert_eq!(last.position, [3.5, 10.0, 0.0]);
        assert_eq!((first.level, last.level), (-1, 2));
        assert_eq!((first.kind, last.kind), (6, 7));
        assert_eq!(first.height, -999.0);
        assert_eq!(last.weight, 1.0);
        assert_eq!(last.tag, 0xB828);
    }

    fn node(length: f32, segment: u32) -> PathNode {
        PathNode {
            length,
            segment,
            ..PathNode::default()
        }
    }

    #[test]
    fn finalize_numbers_groups_and_accumulates() {
        let mut path = RoutingPath {
            nodes: vec![
                node(1.5, 0),
                node(2.0, 0),
                node(0.25, 7),
                node(1.0, 7),
                node(3.0, 2),
            ],
            interests: vec![
                InterestPoint::on(7),
                InterestPoint::on(2),
                InterestPoint::on(9),
            ],
            ..RoutingPath::default()
        };
        path.finalize();
        let segments: Vec<u32> = path.nodes.iter().map(|n| n.segment).collect();
        // Node 3 compares its old 7 with the new 1 of node 2 and opens group
        // 2; node 4 (old 2) then matches and stays in it.
        assert_eq!(segments, [0, 0, 1, 2, 2]);
        let starts: Vec<f32> = path.nodes.iter().map(|n| n.start_distance).collect();
        assert_eq!(starts, [0.0, 1.5, 3.5, 3.75, 4.75]);
        assert_eq!(path.length, 7.75);
        // Group 7 became 1 at node 2; nothing else was renamed.
        assert_eq!(path.interests, [1, 2, 9].map(InterestPoint::on));
    }

    #[test]
    fn a_first_node_outside_group_zero_keeps_number_zero() {
        let mut path = RoutingPath {
            nodes: vec![node(1.0, 4), node(1.0, 4), node(1.0, 0)],
            interests: vec![InterestPoint::on(4), InterestPoint::on(0)],
            ..RoutingPath::default()
        };
        path.finalize();
        let segments: Vec<u32> = path.nodes.iter().map(|n| n.segment).collect();
        // Node 0 renames 4 -> 0; node 1 compares its old 4 with the new 0 of
        // node 0 and opens group 1; node 2 (old 0) differs from 1 and opens
        // group 2, renaming every 0 — including the former 4 — to 2.
        assert_eq!(segments, [0, 1, 2]);
        assert_eq!(path.interests, [2, 2].map(InterestPoint::on));
    }

    #[test]
    fn route_length_sums_in_order_and_plan_reads_the_first_status() {
        let paths = [
            RoutingPath {
                length: 1.0e8,
                status: 2,
                ..RoutingPath::default()
            },
            RoutingPath {
                length: 3.0,
                status: 5,
                ..RoutingPath::default()
            },
        ];
        // 3 + 1e8 rounds back to 1e8 in f32.
        assert_eq!(route_length(&paths), 1.0e8);
        assert!(planned(&paths));
        assert!(!planned(&paths[1..]));
        assert!(!planned(&[]));
    }
}
