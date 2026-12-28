//! Lot exits connected to the world graph.

use std::{cell::RefCell, collections::BTreeSet, fmt::Write, sync::Arc};

use oh_formats::world_routing::Graph;

use super::{
    super::{
        connectivity::LotConnectivity,
        job::{PlanParams, PlanPoint},
        lot_entry::waypoint,
        path::{LotExit, LotExits},
        portal_cost::PortalObject,
        portal_state::{self, PortalCheckCache},
    },
    distance,
    preferences::{self, ENTRANCE, ROAD, SIDEWALK},
    sub, Point,
};
use crate::{
    route_plan::Unsupported,
    route_search::{
        candidate::is_water_path, filter::FilterWorld, point::RoutePoint, world::SavedSearchWorld,
        world_lot::LotPoint, world_lot_goals::lot_to_world, world_portals::LotPortalWorld,
    },
};

#[derive(Default)]
struct Rejected {
    missing: usize,
    interior: usize,
    disabled: usize,
    vertex: usize,
    blocked: usize,
    water: usize,
    degree: usize,
    closed: usize,
    unreachable: usize,
    occupied: usize,
}

fn side(options: u32) -> &'static str {
    if options & 0x10 != 0 {
        "start"
    } else {
        "goal"
    }
}

struct Gather<'a> {
    lot: u64,
    size: Point,
    points: [Point; 2],
    map: &'a LotConnectivity,
    options: u32,
    reachable: &'a BTreeSet<u32>,
    trace: Option<&'a RefCell<String>>,
}

impl Gather<'_> {
    fn collect(
        &self,
        graph: &Graph,
        portals: &[Option<Arc<PortalObject>>],
        water_open: impl Fn(&PortalObject) -> Result<bool, Unsupported>,
        root: impl Fn(u16) -> Result<u16, Unsupported>,
        vacant: impl Fn(&PortalObject) -> Result<bool, Unsupported>,
        failed: impl Fn(&'static str),
    ) -> Result<LotExits, Unsupported> {
        let mut found = LotExits {
            lot: Some(self.lot),
            ..Default::default()
        };
        // Count at the first failed check without repeating geometry or reachability queries.
        let mut rejected = Rejected::default();
        let mut open = BTreeSet::new();
        for (index, item) in portals.iter().enumerate() {
            let Some(portal) = item else {
                rejected.missing += 1;
                continue;
            };
            let packed = portal.waypoint;
            if !portal.shared_ends() {
                rejected.interior += 1;
                continue;
            }
            if packed & (1 << 29) != 0 {
                rejected.disabled += 1;
                continue;
            }
            let key = [(packed & 0x3fff) as u16, ((packed >> 14) & 0x3ff) as u16];
            // An installed town has exits to vertices that their tile lacks.
            // The original reads past the table there, so such an exit leads
            // nowhere.
            let Ok(node) = waypoint(graph, key) else {
                rejected.vertex += 1;
                continue;
            };
            let disabled = self
                .map
                .refreshed_exit(key[0], key[1])
                .map_or(node.usage & 0x80 != 0, |(_, blocked)| blocked);
            if disabled {
                rejected.blocked += 1;
                continue;
            }
            if !water_open(portal).inspect_err(|_| failed("path.exits.water"))? {
                rejected.water += 1;
                continue;
            }
            if node.usage & 0x1f == 2 {
                let end = portal.ends[0];
                let corner = (end.x < 0.5 || end.x > self.size[0] - 0.5)
                    && (end.z < 0.5 || end.z > self.size[1] - 0.5);
                if node.edges.len() <= 3 + usize::from(corner) {
                    rejected.degree += 1;
                    continue;
                }
            }
            let index = u16::try_from(index).map_err(|_| {
                failed("path.exits.index");
                Unsupported
            })?;
            let root = root(index).inspect_err(|_| failed("path.exits.root"))?;
            if root == u16::MAX {
                rejected.closed += 1;
                continue;
            }
            if self.trace.is_some() {
                open.insert(root);
            }
            if !self.reachable.contains(&u32::from(root)) {
                rejected.unreachable += 1;
                continue;
            }
            if !vacant(portal).inspect_err(|_| failed("path.exits.vacancy"))? {
                rejected.occupied += 1;
                continue;
            }

            let road = packed & (1 << 28) != 0;
            let sidewalk = packed & (1 << 30) != 0;
            let main = self.options & 1 != 0 && i32::from(index) == self.map.main_entrance;
            if road && self.options & 2 != 0 {
                found.flags |= ROAD;
            }
            if sidewalk && self.options & 0x100 != 0 {
                found.flags |= SIDEWALK;
            }
            if main {
                found.flags |= ENTRANCE;
                found.main = Some(index);
            }
            let point = portal.waypoint_position;
            // Only the first vector is rounded before taking its length.
            let own = distance(sub(self.points[0], point), [0.; 2]) as f32;
            let other = distance(self.points[1], point) as f32;
            found.min_own = found.min_own.min(own);
            found.max_own = found.max_own.max(own);
            found.min_other = found.min_other.min(other);
            found.max_other = found.max_other.max(other);
            found.exits.push(LotExit {
                portal: index,
                waypoint: key,
                point,
                own,
                other,
                road,
                sidewalk,
                main,
                ..Default::default()
            });
        }
        if let Some(trace) = self.trace {
            let components = self
                .map
                .areas
                .get(usize::from(self.map.shared_area))
                .map_or(&[][..], |area| area.components.as_slice());
            let reached = |root: &&u16| self.reachable.contains(&u32::from(**root));
            let _ = write!(
                trace.borrow_mut(),
                concat!(
                    " exits_{}=total:{},roots:{},refreshed:{},missing:{},interior:{},",
                    "disabled:{},vertex:{},blocked:{},water:{},degree:{},closed:{},unreachable:{},",
                    "occupied:{},accepted:{},components:{},reached_components:{},",
                    "open_roots:{},open_components:{},open_reached:{},",
                    "component_zero:{},reached_zero:{},open_zero:{}"
                ),
                side(self.options),
                portals.len(),
                self.reachable.len(),
                u8::from(self.map.exits_refreshed),
                rejected.missing,
                rejected.interior,
                rejected.disabled,
                rejected.vertex,
                rejected.blocked,
                rejected.water,
                rejected.degree,
                rejected.closed,
                rejected.unreachable,
                rejected.occupied,
                found.exits.len(),
                components.len(),
                components.iter().filter(reached).count(),
                open.len(),
                components
                    .iter()
                    .filter(|root| open.contains(*root))
                    .count(),
                open.iter().filter(reached).count(),
                u8::from(components.contains(&0)),
                u8::from(self.reachable.contains(&0)),
                u8::from(open.contains(&0))
            );
        }
        Ok(found)
    }
}

fn deep_open(
    depth: f64,
    clear: impl FnOnce() -> Result<bool, Unsupported>,
) -> Result<bool, Unsupported> {
    Ok(depth <= 0. || depth as f32 >= 0.75 && clear()?)
}

pub(super) fn gather(
    world: &SavedSearchWorld<'_>,
    graph: &Graph,
    lot: Option<u64>,
    points: [PlanPoint; 2],
    reachable: &BTreeSet<u32>,
    params: &PlanParams,
    options: u32,
) -> Result<LotExits, Unsupported> {
    #[cfg(native_stubs)]
    let trace = world.plan_trace.as_ref();
    #[cfg(not(native_stubs))]
    let trace: Option<&RefCell<String>> = None;
    let empty = |why: &str, lot| {
        if let Some(trace) = trace {
            let _ = write!(trace.borrow_mut(), " exits_{}={why}", side(options));
        }
        Ok(LotExits {
            lot,
            ..Default::default()
        })
    };
    let Some(id) = lot else {
        return empty("outside", None);
    };
    let Some(view) = world.lot(id) else {
        return empty("no-lot", None);
    };
    if view.houseboat {
        return empty("houseboat", None);
    }
    let Some(tables) = world.lot_portals(id, Some(params.path_type)) else {
        return empty("no-tables", None);
    };
    let prepared = tables
        .prepared(tables.lot.lot_area)
        .inspect_err(|_| world.trace_stage("path.exits.prepare"))?;
    let tables = LotPortalWorld {
        lot: &prepared,
        path_type: tables.path_type,
        world,
    };
    let lot = tables.lot;
    let map = &lot.connectivity;
    let Some(area) = map.areas.get(usize::from(lot.lot_area)) else {
        return empty("no-area", Some(id));
    };
    let check_water = (view.special || view.submerged) && is_water_path(params.path_type & 0xCF00);
    let check_people = options & 4 == 0
        && !preferences::check_footprints()
            .inspect_err(|_| world.trace_stage("path.exits.preferences"))?;
    let mut cache = PortalCheckCache::new(Some(portal_state::PlanParams {
        path_type: params.path_type,
        router: params.follower,
    }));
    if check_water {
        map.seed_geometry(&mut cache);
    }
    Gather {
        lot: id,
        size: [view.width as f32, view.depth as f32],
        points: points.map(|p| [p.x, p.z]),
        map,
        options,
        reachable,
        trace,
    }
    .collect(
        graph,
        &area.portals,
        |portal| {
            if !check_water {
                return Ok(true);
            }
            let p = portal.ends[0];
            let local = LotPoint {
                x: p.x,
                y: 0.,
                z: p.z,
            };
            let sea = world.sea_level.unwrap_or(-100.) - view.origin[1];
            let depth = f64::from(sea) - view.floor(local, p.level)?;
            deep_open(depth, || {
                let [x, z] = lot_to_world(&lot.local_to_world, p.x, p.z);
                let point = RoutePoint::at([x, 0., z], p.level);
                Ok(world
                    .lot_footprints_at(id, &point, 0.01, true, &cache)?
                    .is_empty())
            })
        },
        |index| tables.exit_root(index),
        |portal| {
            if !check_people {
                return Ok(true);
            }
            let p = portal.ends[0];
            let [x, z] = lot_to_world(&lot.local_to_world, p.x, p.z);
            let level = map.ground_level();
            let y = view.floor_at(view.local([x, 0., z]), level, false)?;
            Ok(!world.people_near(&RoutePoint::at([x, y, z], level), 0.3, params.follower)?)
        },
        |name| world.trace_stage(name),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::world_routing::{Edge, Node};

    fn node(usage: u16, degree: usize) -> Node {
        Node {
            tile: [0; 2],
            point: [0; 2],
            usage,
            edges: (0..degree).map(|_| Edge { target: 0, kind: 1 }).collect(),
        }
    }

    fn portal(slot: u32, marks: u32, x: f32, z: f32) -> Option<Arc<PortalObject>> {
        let mut p = PortalObject {
            flags: 2,
            waypoint: (slot << 14) | (marks << 28),
            waypoint_position: [x + 3., z + 4.],
            ..Default::default()
        };
        p.ends[0].x = x;
        p.ends[0].z = z;
        Some(Arc::new(p))
    }

    #[test]
    fn openings_respect_corner_degree_disabled_vertices_and_original_indices() {
        let graph = Graph {
            dimensions: [1, 1],
            nodes: vec![
                node(2, 3),
                node(2, 4),
                node(2, 5),
                node(0x82, 5),
                node(7, 0),
            ],
        };
        let portals = [
            None,
            portal(0, 1, 0., 2.),
            portal(1, 1, 0., 0.49),
            portal(1, 4, 0., 0.5),
            portal(2, 1, 0., 0.),
            portal(3, 1, 0., 8.),
            portal(4, 0, 0., 8.),
            portal(65535, 2, 0., 1.),
        ];
        let found = Gather {
            lot: 91,
            size: [6., 8.],
            points: [[3., 4.], [6., 8.]],
            map: &LotConnectivity {
                main_entrance: 4,
                ..Default::default()
            },
            options: 0x103,
            reachable: &BTreeSet::from([3, 4]),
            trace: None,
        }
        .collect(
            &graph,
            &portals,
            |_| Ok(true),
            Ok,
            |_| Ok(true),
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(found.lot, Some(91));
        assert_eq!(found.flags, ROAD | SIDEWALK | ENTRANCE);
        assert_eq!(found.main, Some(4));
        assert_eq!(found.exits.len(), 2);
        assert_eq!(found.exits[0].portal, 3);
        assert_eq!(found.exits[0].waypoint, [0, 1]);
        assert!(found.exits[0].sidewalk);
        assert!(found.exits[1].road && found.exits[1].main);
        assert_eq!(found.min_own, 0.);
        assert_eq!(found.max_own, 0.5);
        assert_eq!(found.max_other, 5.);
    }

    #[test]
    fn flooded_exits_require_depth_and_a_clear_footprint_only_below_water() {
        assert!(deep_open(-0.1, || Err(Unsupported)).unwrap());
        assert!(deep_open(0., || Err(Unsupported)).unwrap());
        assert!(!deep_open(0.749, || Err(Unsupported)).unwrap());
        assert!(deep_open(0.75, || Ok(true)).unwrap());
        assert!(!deep_open(1., || Ok(false)).unwrap());
    }

    #[test]
    fn exit_errors_retain_failed_query_and_propagate_unsupported() {
        let graph = Graph {
            dimensions: [1, 1],
            nodes: vec![node(1, 1)],
        };
        let query = Gather {
            lot: 11,
            size: [5., 5.],
            points: [[0., 0.]; 2],
            map: &LotConnectivity::default(),
            options: 0,
            reachable: &BTreeSet::from([2]),
            trace: None,
        };
        for (source, reason) in ["path.exits.water", "path.exits.root", "path.exits.vacancy"]
            .into_iter()
            .enumerate()
        {
            let stage = std::cell::Cell::new(None);
            let result = query.collect(
                &graph,
                &[portal(0, 5, 2., 3.)],
                |_| {
                    if source == 0 {
                        Err(Unsupported)
                    } else {
                        Ok(true)
                    }
                },
                |_| if source == 1 { Err(Unsupported) } else { Ok(2) },
                |_| Err(Unsupported),
                |name| stage.set(Some(name)),
            );
            assert!(result.is_err());
            assert_eq!(stage.get(), Some(reason));
        }
    }

    #[test]
    fn trace_partitions_portals_by_the_first_rejection_and_only_counts() {
        let graph = Graph {
            dimensions: [1, 1],
            nodes: vec![node(2, 3), node(0x82, 5), node(2, 5)],
        };
        let mut portals = vec![
            None,
            Some(Arc::new(PortalObject::default())),
            portal(0, 2, 1., 1.),
            portal(1, 0, 1., 1.),
            portal(0, 0, 1., 1.),
        ];
        // The graph has no such vertex.
        portals.push(portal(3, 0, 5., 1.));
        portals.extend((5..10).map(|i| portal(2, 0, i as f32, 1.)));
        let log = std::cell::RefCell::new(String::new());
        let mut map = LotConnectivity::default();
        map.resize_areas(5);
        map.areas[4].components = vec![0, 2, 4];
        for enabled in [false, true] {
            let answer = Gather {
                lot: 12345678,
                size: [15., 12.],
                points: [[0., 0.]; 2],
                map: &map,
                options: 8,
                reachable: &BTreeSet::from([2]),
                trace: enabled.then_some(&log),
            }
            .collect(
                &graph,
                &portals,
                |p| Ok(p.ends[0].x != 5.),
                |i| {
                    Ok(match i {
                        7 => u16::MAX,
                        8 => 3,
                        _ => 2,
                    })
                },
                |p| Ok(p.ends[0].x != 8.),
                |_| unreachable!(),
            )
            .unwrap();
            assert_eq!(answer.exits.len(), 1);
            assert_eq!(answer.exits[0].portal, 10);
            assert_eq!(log.borrow().is_empty(), !enabled);
        }
        assert_eq!(
            &*log.borrow(),
            concat!(
            " exits_goal=total:11,roots:1,refreshed:0,missing:1,interior:1,disabled:1,vertex:1,",
            "blocked:1,water:1,degree:1,closed:1,unreachable:1,occupied:1,accepted:1,",
            "components:3,reached_components:1,open_roots:2,open_components:1,open_reached:1,",
            "component_zero:1,reached_zero:0,open_zero:0"
        )
        );
    }

    #[test]
    fn no_access_marks_no_availability_and_avoids_occupancy_queries() {
        let graph = Graph {
            dimensions: [1, 1],
            nodes: vec![node(1, 1)],
        };
        let portals = [portal(0, 5, 2., 3.)];
        let query = Gather {
            lot: 11,
            size: [5., 5.],
            points: [[0., 0.]; 2],
            map: &LotConnectivity {
                main_entrance: 0,
                ..Default::default()
            },
            options: 0,
            reachable: &BTreeSet::from([2]),
            trace: None,
        };
        let empty = query
            .collect(
                &graph,
                &portals,
                |_| Ok(true),
                |_| Ok(u16::MAX),
                |_| Err(Unsupported),
                |_| unreachable!(),
            )
            .unwrap();
        assert_eq!(empty.lot, Some(11));
        assert!(empty.exits.is_empty());
        let blocked = query
            .collect(
                &graph,
                &portals,
                |_| Ok(true),
                |_| Ok(2),
                |_| Ok(false),
                |_| unreachable!(),
            )
            .unwrap();
        assert!(blocked.exits.is_empty());
        let normal = query
            .collect(
                &graph,
                &portals,
                |_| Ok(true),
                |_| Ok(2),
                |_| Ok(true),
                |_| unreachable!(),
            )
            .unwrap();
        assert_eq!(normal.flags, 0);
        let exit = normal.exits[0];
        assert!(exit.road && exit.sidewalk && !exit.main);
    }
}
