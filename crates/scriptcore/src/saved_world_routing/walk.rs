//! Diagnostic search for exterior paths through the installed walking mesh.

use std::{cmp::Reverse, collections::BinaryHeap, f32::consts::TAU};

use oh_formats::{
    save_native::route::{DestinationShape, RouteGoal},
    world_routing::Node,
};

use super::SavedWorldRouting;

const WALKING_MESH: u8 = 7;
const MAX_CONNECTOR_DISTANCE: f32 = 8.0;
const MAX_START_HEIGHT_DELTA: f32 = 0.125;
const TERRAIN_SAMPLE_STEP: f32 = 0.25;

#[derive(Debug)]
pub(crate) struct WalkPlan {
    /// World-space terrain samples from the persisted start to the candidate endpoint.
    pub(crate) path: Vec<[f32; 3]>,
    /// Tag of the destination whose disk contains the endpoint.
    pub(crate) tag: u32,
    /// Total length of the sampled three-dimensional path.
    pub(crate) distance: f32,
    /// Number of radial endpoint candidates generated during search.
    pub(crate) sample_count: u32,
    /// Number of generated candidates with an unobstructed endpoint connector.
    pub(crate) accepted_count: u32,
    /// Number of generated candidates whose endpoint connector was rejected.
    pub(crate) rejected_count: u32,
}

struct RadialGoal {
    center: [f32; 2],
    radius: f32,
    tag: u32,
}

struct Connection {
    vertex: usize,
    end: [f32; 2],
    distance: f32,
    tag: u32,
}

pub(super) fn plan(
    world: &SavedWorldRouting,
    start: [f32; 3],
    goal: &RouteGoal,
) -> Option<WalkPlan> {
    let goals: Vec<_> = goal
        .destinations
        .iter()
        .map(|destination| match &destination.shape {
            DestinationShape::Radial {
                center_point,
                target_id: 0,
                facing_preference: 0,
                cone_angle_radians,
                min_radius,
                max_radius,
                preferred_radius,
                preferred_spacing,
                vertical_raycast_offset,
                ..
            } if *cone_angle_radians == TAU
                && *min_radius == 0.0
                && *preferred_radius == -1.0
                && *vertical_raycast_offset == 0.0
                && max_radius.is_finite()
                && *max_radius > 0.0
                && preferred_spacing.is_finite()
                && *preferred_spacing > 0.0
                && center_point.iter().all(|value| value.is_finite()) =>
            {
                Some(RadialGoal {
                    center: [center_point[0], center_point[2]],
                    radius: *max_radius,
                    tag: destination.tag,
                })
            }
            _ => None,
        })
        .collect::<Option<_>>()?;
    if goals.is_empty() || !start.iter().all(|value| value.is_finite()) {
        return None;
    }
    let source = [start[0], start[2]];
    let ground = world.heightmap.sample_height(start[0], start[2])?;
    if (ground - start[1]).abs() > MAX_START_HEIGHT_DELTA {
        return None;
    }

    let points: Vec<_> = world.graph.nodes.iter().map(world_point).collect();
    let mut distance = vec![f32::INFINITY; points.len()];
    let mut previous = vec![None; points.len()];
    // The bits of finite, nonnegative f32 values sort in numeric order.
    let mut queue = BinaryHeap::new();
    for (index, (node, &point)) in world.graph.nodes.iter().zip(&points).enumerate() {
        let length = horizontal_distance(source, point);
        if length <= MAX_CONNECTOR_DISTANCE
            && node.edges.iter().any(|edge| edge.kind == WALKING_MESH)
            && clear_segment(world, source, point)
        {
            distance[index] = length;
            queue.push(Reverse((length.to_bits(), index)));
        }
    }

    let mut best: Option<Connection> = None;
    let mut sample_count = 0_u32;
    let mut accepted_count = 0_u32;
    while let Some(Reverse((bits, index))) = queue.pop() {
        let length = f32::from_bits(bits);
        if length > distance[index] {
            continue;
        }
        if best.as_ref().is_some_and(|best| length >= best.distance) {
            break;
        }
        let point = points[index];
        for goal in &goals {
            let Some(end) = goal.connect_from(point) else {
                continue;
            };
            sample_count = sample_count.saturating_add(1);
            if !clear_segment(world, point, end) {
                continue;
            }
            accepted_count = accepted_count.saturating_add(1);
            let total = length + horizontal_distance(point, end);
            if best.as_ref().map_or(true, |best| total < best.distance) {
                best = Some(Connection {
                    vertex: index,
                    end,
                    distance: total,
                    tag: goal.tag,
                });
            }
        }

        for edge in &world.graph.nodes[index].edges {
            if edge.kind != WALKING_MESH {
                continue;
            }
            let next = points[edge.target];
            let total = length + horizontal_distance(point, next);
            if total < distance[edge.target] && clear_segment(world, point, next) {
                distance[edge.target] = total;
                previous[edge.target] = Some(index);
                queue.push(Reverse((total.to_bits(), edge.target)));
            }
        }
    }

    let best = best?;
    let mut waypoints = vec![best.end];
    let mut vertex = Some(best.vertex);
    while let Some(index) = vertex {
        waypoints.push(points[index]);
        vertex = previous[index];
    }
    waypoints.push(source);
    waypoints.reverse();
    let path = ground_path(world, &waypoints, start)?;
    let distance = path
        .windows(2)
        .map(|pair| {
            horizontal_distance([pair[0][0], pair[0][2]], [pair[1][0], pair[1][2]])
                .hypot(pair[0][1] - pair[1][1])
        })
        .sum();
    Some(WalkPlan {
        path,
        tag: best.tag,
        distance,
        sample_count,
        accepted_count,
        rejected_count: sample_count - accepted_count,
    })
}

impl RadialGoal {
    fn connect_from(&self, point: [f32; 2]) -> Option<[f32; 2]> {
        let distance = horizontal_distance(point, self.center);
        if distance <= self.radius {
            return Some(point);
        }
        if distance - self.radius > MAX_CONNECTOR_DISTANCE {
            return None;
        }
        // Leave room for f32 rounding when transforming a boundary point to world coordinates.
        let rounding = self.center[0].abs().max(self.center[1].abs()) * f32::EPSILON;
        let fraction = (self.radius - rounding).max(0.0) / distance;
        let end = interpolate(self.center, point, fraction);
        (horizontal_distance(end, self.center) <= self.radius
            && horizontal_distance(end, point) <= MAX_CONNECTOR_DISTANCE)
            .then_some(end)
    }
}

fn world_point(node: &Node) -> [f32; 2] {
    std::array::from_fn(|axis| node.tile[axis] as f32 * 32.0 + f32::from(node.point[axis]) / 8.0)
}

fn interpolate(start: [f32; 2], end: [f32; 2], fraction: f32) -> [f32; 2] {
    std::array::from_fn(|axis| start[axis] + (end[axis] - start[axis]) * fraction)
}

fn horizontal_distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn clear_segment(world: &SavedWorldRouting, start: [f32; 2], end: [f32; 2]) -> bool {
    if [start, end].into_iter().any(|[x, z]| {
        world.heightmap.sample_height(x, z).is_none()
            || !world.bounds.allows_walk([x as usize, z as usize])
    }) {
        return false;
    }
    let low = [start[0].min(end[0]) as usize, start[1].min(end[1]) as usize];
    let high = [start[0].max(end[0]) as usize, start[1].max(end[1]) as usize];
    for row in low[1]..=high[1] {
        for column in low[0]..=high[0] {
            if !world.bounds.allows_walk([column, row])
                && intersects_rectangle(
                    start,
                    end,
                    [
                        column as f32,
                        row as f32,
                        (column + 1) as f32,
                        (row + 1) as f32,
                    ],
                )
            {
                return false;
            }
        }
    }
    !world.lots.iter().any(|lot| {
        let [ax, _, az] = lot.world_to_local([start[0], 0.0, start[1]]);
        let [bx, _, bz] = lot.world_to_local([end[0], 0.0, end[1]]);
        intersects_rectangle([ax, az], [bx, bz], lot.local_bounds())
    })
}

fn intersects_rectangle(start: [f32; 2], end: [f32; 2], bounds: [f32; 4]) -> bool {
    let mut enter = 0.0_f64;
    let mut exit = 1.0_f64;
    for axis in 0..2 {
        let source = f64::from(start[axis]);
        let delta = f64::from(end[axis]) - source;
        let lower = f64::from(bounds[axis]);
        let upper = f64::from(bounds[axis + 2]);
        if delta == 0.0 {
            if !(lower..=upper).contains(&source) {
                return false;
            }
        } else {
            let first = (lower - source) / delta;
            let second = (upper - source) / delta;
            enter = enter.max(first.min(second));
            exit = exit.min(first.max(second));
        }
    }
    enter <= exit
}

fn ground_path(
    world: &SavedWorldRouting,
    waypoints: &[[f32; 2]],
    start: [f32; 3],
) -> Option<Vec<[f32; 3]>> {
    let mut path = vec![start];
    for pair in waypoints.windows(2) {
        let steps = (horizontal_distance(pair[0], pair[1]) / TERRAIN_SAMPLE_STEP).ceil() as usize;
        for step in 1..=steps {
            let [x, z] = if step == steps {
                pair[1]
            } else {
                interpolate(pair[0], pair[1], step as f32 / steps as f32)
            };
            path.push([x, world.heightmap.sample_height(x, z)?, z]);
        }
    }
    Some(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oh_formats::{
        save_native::route::Destination,
        world_bounds, world_heightmap,
        world_routing::{Edge, Graph},
    };

    pub(crate) fn fixture(kind: u8, blocked: bool) -> SavedWorldRouting {
        let mut mask = vec![0, 3, 0xff, 0xa5];
        for word in [16_u32, 16, 16, 16, 1, 4 + 1 + 3 + 256, 1] {
            mask.extend(word.to_le_bytes());
        }
        mask.extend([0, 0, 0, 0]);
        mask.extend([0; 256]);
        if blocked {
            mask[36 + 16 + 7] = 0xff;
        }
        let mut terrain = Vec::new();
        for word in [17_u32, 17, 0.25_f32.to_bits(), 1.0_f32.to_bits(), 1] {
            terrain.extend(word.to_le_bytes());
        }
        for _ in 0..17 {
            for column in 0..17_u16 {
                terrain.extend(column.to_le_bytes());
            }
        }
        let graph = Graph {
            dimensions: [1, 1],
            nodes: vec![
                Node {
                    tile: [0, 0],
                    point: [16, 8],
                    usage: 0,
                    edges: vec![Edge { target: 1, kind }],
                },
                Node {
                    tile: [0, 0],
                    point: [96, 8],
                    usage: 0,
                    edges: vec![Edge { target: 0, kind }],
                },
            ],
        };
        SavedWorldRouting {
            dirty_lots: Default::default(),
            built_lots: Default::default(),
            grid: Default::default(),
            components: super::super::Components::new(&graph),
            graph,
            bounds: world_bounds::parse(&mask).unwrap(),
            heightmap: world_heightmap::WorldHeightmap::parse(&terrain).unwrap(),
            terrain: Default::default(),
            extents: None,
            sea_level: None,
            ponds: Vec::new(),
            roads: None,
            rails: Default::default(),
            lots: Vec::new(),
            portals: Default::default(),
            portal_locks: Default::default(),
            stairs: Default::default(),
            shape_spaces: Default::default(),
            stale_shapes: Default::default(),
            misplaced: Default::default(),
            settled: Default::default(),
            grounds: Default::default(),
            footings: Default::default(),
            removed_owners: Default::default(),
            refused: Default::default(),
            #[cfg(native_stubs)]
            doors: Default::default(),
            #[cfg(native_stubs)]
            scripted: Default::default(),
            waiting: Default::default(),
            outlines: Default::default(),
            base_outlines: Default::default(),
            blockers: super::super::WorldBlockers::new([0., 0., 16., 16.]).unwrap(),
            world_shapes: Default::default(),
            #[cfg(native_stubs)]
            portal_fills: Default::default(),
        }
    }

    #[test]
    fn adds_a_portal_unless_a_saved_one_matches_by_direction_and_level() {
        use oh_formats::lot_routing::{PortalCost, PortalEndpoint};

        let point = |x, z, level| PortalEndpoint { x, z, level };
        let mut routing = fixture(0, false);
        routing.portals.insert(
            7,
            vec![PortalCost {
                owner: 9,
                cost: 2.0,
                start: point(3.0, 4.0, 0),
                end: point(3.0, 6.0, 1),
            }],
        );
        let (start, end) = (point(3.004, 3.996, 0), point(2.996, 6.004, 1));
        let mut add = |lot, owner, start, end| {
            routing.add_portal(
                lot,
                PortalCost {
                    owner,
                    cost: 2.0,
                    start,
                    end,
                },
            )
        };
        assert!(!add(7, 9, start, end));
        assert!(add(7, 9, end, start));
        assert!(add(7, 8, start, end));
        assert!(add(6, 9, start, end));
        assert!(add(7, 9, point(3.006, 4.0, 0), end));
        assert!(add(7, 9, start, point(3.0, 6.0, 2)));
        // The portal created by the first new call is found again.
        assert!(!add(7, 9, end, start));
        assert_eq!(routing.portals[&7].len(), 5);
    }

    #[test]
    fn world_extents_add_the_size_to_the_origin() {
        let mut bytes = 14_u16.to_le_bytes().to_vec();
        for value in [(-8.0_f32).to_bits(), 4.5_f32.to_bits(), 2048, 1024] {
            bytes.extend(value.to_le_bytes());
        }
        assert_eq!(
            super::super::world_extents(&bytes, 1.0),
            Some([-8.0, 4.5, 2040.0, 1028.5])
        );
        // Versions 2 to 12 carry one more word before the origin.
        let mut old = 12_u16.to_le_bytes().to_vec();
        old.extend([0; 4]);
        old.extend(&bytes[2..]);
        assert_eq!(
            super::super::world_extents(&old, 1.0),
            Some([-8.0, 4.5, 2040.0, 1028.5])
        );
        assert_eq!(super::super::world_extents(&bytes, 2.0), None);
        assert_eq!(super::super::world_extents(&bytes[..10], 1.0), None);
    }

    #[test]
    fn main_entrance_is_the_first_portal_of_the_indexed_boundary_owner() {
        use oh_formats::lot_routing::{PortalCost, PortalEndpoint};

        let portal = |owner, x, level| PortalCost {
            owner,
            cost: 1.0,
            start: PortalEndpoint { x, z: 2.0, level },
            end: PortalEndpoint::default(),
        };
        let portals = [
            portal(0x2_1205, 1.0, 0),
            portal(0x3_1205, 4.0, -1),
            portal(0x3_1205, 9.0, 0),
        ];
        let shift = |[x, y, z]: [f32; 3]| [x + 10.0, y, z + 20.0];
        assert_eq!(
            super::super::entrance_point(3, shift, &portals),
            Some(([14.0, 22.0], 0))
        );
        assert_eq!(super::super::entrance_point(5, shift, &portals), None);
        assert_eq!(super::super::entrance_point(-1, shift, &portals), None);
    }

    #[test]
    fn updates_every_matching_portal_in_the_owners_lot() {
        use oh_formats::lot_routing::PortalCost;
        let mut world = fixture(0, false);
        let portals = vec![
            PortalCost {
                owner: 7,
                cost: 1.0,
                ..Default::default()
            },
            PortalCost {
                owner: 8,
                cost: 2.0,
                ..Default::default()
            },
            PortalCost {
                owner: 7,
                cost: 3.0,
                ..Default::default()
            },
        ];
        world.portals.insert(10, portals.clone());
        world.portals.insert(11, portals.clone());
        assert!(world.set_portal_cost(10, 7, 5.0));
        assert!(world.set_portal_cost(10, 7, 5.0));
        assert!(!world.set_portal_cost(10, 9, 5.0));
        assert!(!world.set_portal_cost(12, 7, 5.0));
        assert_eq!(
            world.portals[&10]
                .iter()
                .map(|p| p.cost)
                .collect::<Vec<_>>(),
            [5.0, 2.0, 5.0]
        );
        assert_eq!(world.portals[&11], portals);
    }

    #[test]
    fn locks_the_portals_only_of_a_lot_with_a_routing_record() {
        let mut world = fixture(0, false);
        world.portal_locks.insert(10, false);
        assert!(world.set_portal_lock(10, true));
        assert!(world.portal_locks[&10]);
        assert!(world.set_portal_lock(10, false));
        assert!(world.set_portal_lock(10, false));
        assert!(!world.portal_locks[&10]);
        assert!(!world.set_portal_lock(11, true));
        assert!(!world.portal_locks.contains_key(&11));
    }

    #[test]
    fn removes_all_owner_portals_in_only_the_selected_lot() {
        use oh_formats::lot_routing::PortalCost;

        let portal = |owner| PortalCost {
            owner,
            ..Default::default()
        };
        let mut world = fixture(0, false);
        let owner = 0x880F_00E0_85F2_AC20;
        let near_match = owner ^ (1 << 32);
        let rows = vec![portal(owner), portal(8), portal(owner), portal(near_match)];
        world.portals.insert(10, rows.clone());
        world.portals.insert(11, rows.clone());

        assert!(!world.remove_portals(12, owner));
        assert!(world.remove_portals(10, owner));
        assert!(!world.remove_portals(10, owner));
        assert!(world.portals_for_owner(10, owner).next().is_none());
        assert!(!world.set_portal_cost(10, owner, 5.0));
        assert_eq!(world.portals[&10], [portal(near_match), portal(8)]);
        assert_eq!(world.portals[&11], rows);
    }

    #[test]
    fn manager_removal_drops_shapes_only_for_owners_without_portals() {
        use oh_formats::lot_routing::PortalCost;

        let mut world = fixture(0, false);
        let owner = 0x880F_00E0_9466_E200;
        assert!(!world.remove_owner_shapes(0));
        assert!(world.remove_owner_shapes(owner));
        assert!(world.owner_removed(owner) && !world.has_owner(owner));

        let gate = 0x880F_00E0_85F2_AC20;
        world.portals.insert(
            10,
            vec![PortalCost {
                owner: gate,
                ..Default::default()
            }],
        );
        assert!(!world.remove_owner_shapes(gate));
        assert!(!world.owner_removed(gate) && world.has_owner(gate));
    }

    fn radial_goal() -> RouteGoal {
        RouteGoal {
            destination_version: 4,
            destinations: vec![Destination {
                tag: 23,
                weight: 1.0,
                score_function_weights: Vec::new(),
                shape: DestinationShape::Radial {
                    cone_vector: [0.0, 0.0, 1.0],
                    center_point: [15.0, 3.75, 1.0],
                    target_id: 0,
                    facing_preference: 0,
                    cone_angle_radians: TAU,
                    min_radius: 0.0,
                    max_radius: 0.5,
                    preferred_radius: -1.0,
                    preferred_spacing: 1.6,
                    vertical_raycast_offset: 0.0,
                },
            }],
            trailing_word: 0,
            trailing_objects: [0; 2],
            trailing_values: Vec::new(),
        }
    }

    #[test]
    fn follows_walk_mesh_to_grounded_radial_endpoint() {
        let start = [1.0, 0.25, 1.0];
        let found = plan(&fixture(WALKING_MESH, false), start, &radial_goal()).unwrap();
        assert_eq!(found.tag, 23);
        assert_eq!(found.path[0], start);
        assert!(found.path.contains(&[12.0, 3.0, 1.0]));
        let end = *found.path.last().unwrap();
        assert!(end[0] >= 14.5 && end[0] < 14.501);
        assert_eq!(end[1], end[0] * 0.25);
        assert!((found.distance - 13.5_f32.hypot(3.375)).abs() < 0.001);
        assert_eq!(found.sample_count, 1);
        assert_eq!(found.accepted_count, 1);
        assert_eq!(found.rejected_count, 0);
    }

    #[test]
    fn refuses_unverified_edge_kinds_restricted_cells_and_airborne_starts() {
        let start = [1.0, 0.25, 1.0];
        assert!(plan(&fixture(5, false), start, &radial_goal()).is_none());
        assert!(plan(&fixture(WALKING_MESH, true), start, &radial_goal()).is_none());
        assert!(plan(
            &fixture(WALKING_MESH, false),
            [1.0, 2.0, 1.0],
            &radial_goal()
        )
        .is_none());
    }

    #[test]
    fn catches_crossings_even_when_both_segment_endpoints_are_outside() {
        let lot = [4.0, 4.0, 8.0, 6.0];
        assert!(intersects_rectangle([2.0, 3.0], [10.0, 7.0], lot));
        assert!(!intersects_rectangle([2.0, 3.0], [10.0, 3.0], lot));
        assert!(intersects_rectangle([2.0, 4.0], [4.0, 4.0], lot));
    }
}
