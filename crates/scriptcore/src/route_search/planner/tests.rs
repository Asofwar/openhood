use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};

use super::path::RoutingPath;
use super::portal_search::{
    find_path, flood, heuristic, node_point, NodePoint, PortalContext, PortalGraph, PortalRequest,
};
use super::{plan, JobResult, PlannerWorld, RoutingJob};
use crate::route_plan::Unsupported;
use crate::route_search::point::RoutePoint;

const START: u32 = 0x0001_FFFE;
const GOAL: u32 = 0x0004_FFFF;

/// A hand-built portal graph: ordered adjacency, edge costs and points.
#[derive(Default)]
struct Graph {
    points: HashMap<u32, NodePoint>,
    edges: HashMap<u32, Vec<(u32, f64)>>,
    neighbor_calls: Cell<u32>,
}

impl Graph {
    fn edge(mut self, from: u32, to: u32, cost: f64) -> Self {
        self.edges.entry(from).or_default().push((to, cost));
        self
    }

    fn point(mut self, node: u32, x: f32, z: f32, level: i32) -> Self {
        self.points.insert(node, NodePoint { x, z, level });
        self
    }
}

impl PortalGraph for Graph {
    fn portal_point(&self, node: u32) -> Option<NodePoint> {
        self.points.get(&node).copied()
    }

    fn neighbors(&self, context: &mut PortalContext, node: u32, _: bool, out: &mut Vec<u32>) {
        self.neighbor_calls.set(self.neighbor_calls.get() + 1);
        // The native function resolves the start link lazily; record a call.
        if node == START {
            context.start_link = 7;
        }
        if let Some(edges) = self.edges.get(&node) {
            out.extend(edges.iter().map(|&(to, _)| to));
        }
    }

    fn edge_cost(&self, _: &PortalContext, from: u32, to: u32, _: u64) -> f64 {
        self.edges[&from]
            .iter()
            .find(|&&(node, _)| node == to)
            .map_or(f64::INFINITY, |&(_, cost)| cost)
    }
}

fn request(start: u32, goal: u32) -> PortalRequest {
    PortalRequest {
        start_point: NodePoint {
            x: 0.0,
            z: 0.0,
            level: 0,
        },
        goal_point: NodePoint {
            x: 10.0,
            z: 0.0,
            level: 0,
        },
        start,
        goal,
        check: false,
        start_link: 0xFFFF,
        goal_link: 0xFFFE,
        cost_key: 0,
    }
}

#[test]
fn heuristic_weights_levels_and_reads_special_nodes() {
    let graph = Graph::default().point(0x0002_0000, 3.0, 4.0, 2);
    let context = PortalContext {
        start: NodePoint {
            x: 0.0,
            z: 0.0,
            level: 0,
        },
        goal: NodePoint {
            x: 3.0,
            z: 4.0,
            level: 0,
        },
        ..PortalContext::default()
    };
    // sqrt(9 + 16 + 9·4)
    assert_eq!(
        heuristic(&graph, &context, 0x0002_0000, START),
        61f64.sqrt()
    );
    assert_eq!(heuristic(&graph, &context, START, 0x0009_FFFF), 5.0);
    // Unknown portals and the other reserved low halves read the zero point.
    assert_eq!(
        node_point(&graph, &context, 0x0002_FFF3),
        NodePoint::default()
    );
    assert_eq!(
        node_point(&graph, &context, 0x0005_0001),
        NodePoint::default()
    );
}

/// start(area 1) -> 1:0 / 1:1 -> 2:0 -> goal(area 2)
fn two_routes() -> Graph {
    Graph::default()
        .point(0x0001_0000, 1.0, 1.0, 0)
        .point(0x0001_0001, 1.0, -1.0, 0)
        .point(0x0002_0000, 9.0, 0.0, 0)
        .edge(START, 0x0001_0000, 1.0)
        .edge(START, 0x0001_0001, 1.0)
        .edge(0x0001_0000, 0x0002_0000, 9.0)
        .edge(0x0001_0001, 0x0002_0000, 8.5)
        .edge(0x0002_0000, 0x0002_FFFF, 1.0)
}

#[test]
fn astar_returns_area_transitions_in_path_order() {
    let graph = two_routes();
    let mut transitions = Vec::new();
    let result = find_path(&graph, &request(START, 0x0002_FFFF), &mut transitions);
    assert!(result.found);
    assert_eq!(transitions, [0x0001_0001, 0x0002_0000]);
    // The goal node is relaxed last, with estimate 0.
    assert_eq!(result.closest, 0x0002_FFFF);
    assert_eq!(result.context.start_link, 7);
    assert_eq!(result.context.goal_area, 2);
}

#[test]
fn astar_breaks_ties_last_in_first_out() {
    // Two equal routes through areas 2 and 3; equal estimates put the later
    // neighbor before the earlier one in the bucket.
    let graph = Graph::default()
        .point(0x0002_0000, 5.0, 1.0, 0)
        .point(0x0003_0000, 5.0, -1.0, 0)
        .edge(START, 0x0002_0000, 5.0)
        .edge(START, 0x0003_0000, 5.0)
        .edge(0x0002_0000, GOAL, 5.0)
        .edge(0x0003_0000, GOAL, 5.0);
    let mut transitions = Vec::new();
    let result = find_path(&graph, &request(START, GOAL), &mut transitions);
    assert!(result.found);
    assert_eq!(transitions, [START, 0x0003_0000, 0x0003_0000, GOAL]);
}

#[test]
fn astar_failure_reports_the_closest_node() {
    let graph = two_routes().edge(0x0001_0000, 0x0003_0000, 1.0e6);
    let mut transitions = vec![1, 2];
    let result = find_path(&graph, &request(START, 0x0005_FFFF), &mut transitions);
    assert!(!result.found);
    // Every `0xFFFF` node reads the goal point, so the goal node of area 2
    // has estimate 0 even though the search looks for area 5.
    assert_eq!(result.closest, 0x0002_FFFF);
    // A failed search leaves the output alone.
    assert_eq!(transitions, [1, 2]);
    // Every reachable node was expanded once.
    assert_eq!(graph.neighbor_calls.get(), 5);
}

#[test]
fn astar_from_the_goal_appends_nothing_but_reverses() {
    let graph = two_routes();
    let mut transitions = vec![1, 2, 3];
    let result = find_path(&graph, &request(START, START), &mut transitions);
    assert!(result.found);
    assert_eq!(transitions, [3, 2, 1]);
    assert_eq!(graph.neighbor_calls.get(), 0);
}

#[test]
fn flood_collects_targets_and_reports_blocked_edges() {
    let graph = two_routes().edge(0x0002_0000, 0x0003_0000, 2.0e6);
    let mut found = BTreeSet::new();
    let targets = BTreeSet::from([0x0002_0000, 0x0002_FFFF, 0x0003_0000]);
    assert_eq!(flood(&graph, START, &targets, &mut found, 0), 2);
    assert_eq!(found, BTreeSet::from([0x0002_0000, 0x0002_FFFF]));

    let mut found = BTreeSet::new();
    let unreachable = BTreeSet::from([0x0003_0000]);
    assert_eq!(flood(&graph, START, &unreachable, &mut found, 0), -1);
    assert_eq!(flood(&two_routes(), START, &unreachable, &mut found, 0), 0);

    // Entries already in the output count.
    let mut found = BTreeSet::from([0x0009_0000]);
    assert_eq!(flood(&two_routes(), START, &unreachable, &mut found, 0), 1);
}

struct World {
    suspended: bool,
    refreshed: Cell<u32>,
    status: Option<u32>,
}

impl PlannerWorld for World {
    fn planning_suspended(&self) -> bool {
        self.suspended
    }

    fn refresh_lots(&self) -> Result<(), Unsupported> {
        self.refreshed.set(self.refreshed.get() + 1);
        Ok(())
    }

    fn blocker_height(&self, _: f32, _: f32, _: i32, _: bool) -> Result<f32, Unsupported> {
        Err(Unsupported)
    }

    fn run_job(&self, _: &RoutingJob<'_>) -> Result<JobResult, Unsupported> {
        let status = self.status.ok_or(Unsupported)?;
        Ok(JobResult {
            subpaths: vec![RoutingPath {
                status,
                ..RoutingPath::default()
            }],
            start_index: 0,
            goal_index: 1,
        })
    }
}

#[test]
fn the_frame_checks_inputs_and_reads_the_first_status() {
    let points = [RoutePoint::default()];
    let job = RoutingJob {
        starts: &points,
        goals: &points,
        path_type: 0,
        options: [0; 2],
        follower: 0,
    };
    let mut world = World {
        suspended: false,
        refreshed: Cell::new(0),
        status: Some(2),
    };
    let output = plan(&world, &job, true).expect("planned");
    assert!(output.planned);
    assert_eq!(output.job.map(|job| job.goal_index), Some(1));

    world.status = Some(3);
    assert!(!plan(&world, &job, true).expect("planned").planned);
    assert_eq!(world.refreshed.get(), 2);

    // Without the run flag only the lots are refreshed.
    let output = plan(&world, &job, false).expect("refreshed");
    assert_eq!(output.job, None);
    assert_eq!(world.refreshed.get(), 3);

    // Suspended planning and empty inputs return before the lock.
    world.suspended = true;
    assert_eq!(plan(&world, &job, true), Ok(Default::default()));
    world.suspended = false;
    let empty = RoutingJob { goals: &[], ..job };
    assert_eq!(plan(&world, &empty, true), Ok(Default::default()));
    assert_eq!(world.refreshed.get(), 3);

    world.status = None;
    assert_eq!(plan(&world, &job, true), Err(Unsupported));
}

mod area_graph {
    use std::collections::HashMap;

    use super::super::portal_cost::{PortalCostWorld, PortalObject, PortalTable};
    use super::super::portal_neighbors::PortalAreas;
    use super::super::portal_search::{
        find_path, AreaGraph, NodePoint, PortalContext, PortalRequest,
    };

    /// One door (object 1) between areas 0 and 1.
    struct Lot {
        portals: HashMap<(u16, u16), PortalObject>,
    }

    impl PortalTable for Lot {
        fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
            self.portals.get(&(area, index))
        }
    }

    impl PortalAreas for Lot {
        fn refresh_area(&self, _: &PortalContext, _: u16) {}
        fn area_count(&self) -> usize {
            2
        }
        fn link_group_count(&self, _: u16) -> usize {
            1
        }
        fn links(&self, _: u16, _: u16) -> Vec<u16> {
            Vec::new()
        }
        fn portal_count(&self, _: u16) -> usize {
            1
        }
        fn find_link(&self, _: &PortalContext, _: u16, _: NodePoint) -> u16 {
            0
        }
    }

    impl PortalCostWorld for Lot {
        fn path_type(&self) -> Option<u32> {
            Some(0x800)
        }
        fn portal_state(&self, _: &PortalObject, _: bool) -> u32 {
            0
        }
        fn point_open(&self, _: &PortalContext, _: NodePoint) -> bool {
            true
        }
    }

    fn point(x: f32) -> NodePoint {
        NodePoint {
            x,
            z: 0.0,
            level: 0,
        }
    }

    #[test]
    fn a_door_between_two_areas() {
        let door = PortalObject {
            id: 1,
            ends: [point(4.0), point(6.0)],
            cost: 1.0,
            sides: [0, 1],
            ..PortalObject::default()
        };
        let lot = Lot {
            portals: HashMap::from([((0, 0), door.clone()), ((1, 0), door)]),
        };
        let request = PortalRequest {
            start_point: point(0.0),
            goal_point: point(10.0),
            start: 0x0000_FFFE,
            goal: 0x0001_FFFF,
            check: false,
            start_link: 0xFFFE,
            goal_link: 0xFFFE,
            cost_key: 0,
        };
        let mut transitions = Vec::new();
        let result = find_path(&AreaGraph(&lot), &request, &mut transitions);
        assert!(result.found);
        assert_eq!(transitions, [0x0000_0000, 0x0001_0000]);
        assert_eq!(result.context.start_link, 0);
        assert_eq!(result.context.goal_link, 0);
        assert_eq!(result.closest, 0x0001_FFFF);
    }
}
