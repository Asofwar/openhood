//! Local checks against installed world resources. No saved slot is opened.

use anyhow::{Context, Result};
use oh_formats::{world_roads, world_routing};

use crate::{
    road_network::Roads,
    saved_world_routing::{world_extents, WORLD_DESCRIPTION},
};

use super::{
    super::path::{PathPlan, PlanNode},
    add, distance,
    lanes::Profile,
    waypoints::{Query, StreetGraph},
    Components,
};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn installed_worlds_connect_routing_vertices_to_road_lanes() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let user = std::env::var_os("OPENHOOD_USER_DIR").context("set OPENHOOD_USER_DIR")?;
    let user = std::path::PathBuf::from(user).join("InstalledWorlds");
    let mut pending = vec![std::path::PathBuf::from(game), user];
    let mut worlds = 0;
    let mut vertices = 0;
    let mut runs = 0;
    let mut older = std::collections::BTreeSet::new();
    while let Some(dir) = pending.pop() {
        for file in std::fs::read_dir(dir)? {
            let file = file?;
            let path = file.path();
            if file.file_type()?.is_dir() {
                pending.push(path);
                continue;
            }
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("world"))
            {
                continue;
            }
            let package = oh_dbpf::Package::open(&path)?;
            let entry = |kind| {
                package
                    .entries()
                    .iter()
                    .find(|e| e.tgi.type_id == kind && e.tgi.group == 0 && e.tgi.instance == 1)
            };
            let (Some(graph), Some(network), Some(description)) = (
                entry(world_routing::TYPE_ID),
                entry(world_roads::TYPE_ID),
                entry(WORLD_DESCRIPTION),
            ) else {
                continue;
            };
            let graph = package.read(graph)?;
            if graph[0] == 1 {
                older.insert(path.file_stem().unwrap().to_string_lossy().into_owned());
            }
            let graph = world_routing::parse(&graph)
                .with_context(|| format!("routing graph of {}", path.display()))?;
            let components = Components::new(&graph);
            let extents =
                world_extents(&package.read(description)?, 1.).context("world extents")?;
            let roads = Roads::new(world_roads::parse(&package.read(network)?)?);
            let street = StreetGraph {
                graph: &graph,
                components: &components,
                extents,
                changes: &super::UpdatedExits::new(),
            };
            worlds += 1;
            vertices += graph.nodes.len();
            for index in 0..graph.nodes.len() {
                let key = components.key(&graph, index).unwrap();
                assert_eq!(components.dense(key), Ok(index));
                assert!(components.get(key).is_ok());
            }
            runs += check_runs(street, &roads);
        }
    }
    eprintln!(
        "{worlds} world graphs, {vertices} vertices, {runs} lane pairs, version 1: {older:?}"
    );
    assert!(worlds > 0 && vertices > 0 && runs > 0);
    for name in ["Sunset Valley", "Riverview"] {
        assert!(older.contains(name), "{name}: {older:?}");
    }
    Ok(())
}

fn check_runs(street: StreetGraph<'_>, roads: &Roads) -> usize {
    let mut runs = 0;
    let [x, z, _, _] = street.extents;
    let position = |n| add([x, z], super::super::lot_entry::waypoint_xz(n));
    let lane = Profile {
        roads,
        flags: 0x280,
        mode: 2,
        car_distance: 30.,
        mark_crossings: false,
    };
    for node in street.graph.nodes.iter().filter(|v| v.usage & 0x9F == 13) {
        let from = position(node);
        let Some(next) = node
            .edges
            .iter()
            .map(|edge| &street.graph.nodes[edge.target])
            .find(|v| v.usage & 0x9F == 13 && distance(position(v), from) > 1.)
        else {
            continue;
        };
        let to = position(next);
        let query = Query {
            from,
            to,
            flags: 2,
            ignore_lot: false,
        };
        let keys = street
            .find(
                query,
                1,
                |_, _| unreachable!(),
                |_| unreachable!(),
                |_| Ok(true),
            )
            .unwrap();
        assert_eq!(keys.len(), 1, "{from:?}");
        let selected = street.components.dense(keys[0]).unwrap();
        assert_eq!(position(&street.graph.nodes[selected]), from);

        let point = |[x, z]: [f32; 2], data| PlanNode {
            position: [x, 0., z],
            data,
            ..PlanNode::default()
        };
        let mut plan = PathPlan {
            nodes: vec![point(from, 0), point(from, 13), point(to, 13), point(to, 0)],
        };
        lane.align(&mut plan, |a, b| Ok(a == b), |_| unreachable!())
            .unwrap();
        assert_eq!(plan.nodes.len(), 4);
        assert_eq!(plan.nodes[1].kind, 1);
        let [end_x, _, end_z] = plan.nodes[2].position;
        assert!((distance(to, [end_x, end_z]) - 2.).abs() < 0.001);
        runs += 1;
    }
    runs
}

#[test]
#[ignore = "requires OPENHOOD_TEST_ROUTE_WORLD pointing to an installed world with routing lots"]
fn installed_lot_exits_resolve_to_world_vertices() -> Result<()> {
    use oh_formats::types;
    use oh_world::native_objects::NativeObjects;

    use super::{
        super::{
            job::{PlanParams, PlanPoint},
            path::{LotExits, PathWorld},
        },
        world,
    };
    use crate::{route_search::world::SavedSearchWorld, saved_world_routing::routing_fixture};

    let path = std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD").context("world package")?;
    let package = oh_dbpf::Package::open(std::path::PathBuf::from(path))?;
    let resource = |kind| -> Result<Vec<u8>> {
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == kind && e.tgi.group == 0 && e.tgi.instance == 1)
            .context("missing routing resource")?;
        Ok(package.read(entry)?.into_owned())
    };
    let mut routing = routing_fixture(0, false);
    routing.graph = world_routing::parse(&resource(world_routing::TYPE_ID)?)?;
    routing.components = Components::new(&routing.graph);
    routing.extents = world_extents(&resource(WORLD_DESCRIPTION)?, 1.);
    // A world package can retain lots absent from the placement manager.
    let records: std::collections::HashSet<_> = package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LOT_LOCATION && e.tgi.group == 0)
        .map(|e| e.tgi.instance)
        .collect();
    let lot_ids: Vec<_> = crate::saved_world_objects::placement_order(&package)?
        .into_iter()
        .filter(|id| records.contains(id))
        .collect();
    eprintln!("{} lot records, {} placed", records.len(), lot_ids.len());
    let objects = NativeObjects::from_saved([]).unwrap();
    let mut search = SavedSearchWorld::new(
        &objects,
        &package,
        lot_ids.iter().copied(),
        None,
        &|_, _| None,
    )
    .context("installed lot views")?;
    search.routing = Some(&routing);
    let params = PlanParams {
        path_type: 0x104,
        ..Default::default()
    };
    let options = super::exit_preferences().unwrap().0;
    let mut centres = 0;
    let mut active = 0;
    let mut exits = 0;
    let mut mapped = 0;
    let mut shifted = 0;
    let mut absent = 0;
    for &id in &lot_ids {
        let lot = search.lot(id).context("missing lot")?;
        let [a, _, c, _] = lot.corners();
        let [x, z] = super::scale(add(a, c), 0.5);
        if let Some(key) = search.lot_waypoint(id).unwrap() {
            assert!(routing.components.get(key).is_ok());
            centres += 1;
        }
        let tables = search
            .lot_portals(id, Some(params.path_type))
            .with_context(|| format!("lot {id} has no readable routing tables"))?;
        let area = &tables.lot.connectivity.areas[usize::from(tables.lot.lot_area)];
        for portal in area.portals.iter().flatten() {
            let packed = portal.waypoint;
            let key = [(packed & 0x3fff) as u16, ((packed >> 14) & 0x3ff) as u16];
            let leads_out = portal.shared_ends() && packed & (1 << 29) == 0;
            absent += usize::from(leads_out && routing.components.get(key).is_err());
        }
        let roots = tables
            .node_portals(tables.lot.lot_area)
            .map_err(|_| anyhow::anyhow!("lot {id} roots"))?;
        let reachable = roots.into_iter().map(u32::from).collect();
        let from = PlanPoint {
            x,
            z,
            level: tables.lot.connectivity.ground_level(),
        };
        let to = PlanPoint::default();
        let found = search
            .lot_exits(Some(id), from, to, &reachable, &params, options[0])
            .map_err(|_| anyhow::anyhow!("lot {id} exits failed at {}", search.last_stage()))?;
        let mut sides = [found, LotExits::default()];
        let chosen = search
            .closest_wps(&mut sides, [from, to], &params, options, 0, 0)
            .map_err(|_| anyhow::anyhow!("lot {id} selection"))?;
        let [found, _] = sides;
        assert_eq!(chosen, found.exits.first().map(|exit| exit.waypoint));
        assert!(found
            .exits
            .windows(2)
            .all(|pair| pair[0].cost <= pair[1].cost));
        active += usize::from(chosen.is_some());
        for exit in &found.exits {
            assert_eq!(world::waypoint_blocked(&search, exit.waypoint), Ok(false));
            if let Some(point) = world::exit_position(&search, [x, z], exit.waypoint).unwrap() {
                // In one lot of Roaring Heights the table is one portal off.
                assert!(distance(point, exit.point) <= 2.);
                shifted += usize::from(point != exit.point);
                mapped += 1;
            }
            assert!(exit.own.is_finite() && exit.other.is_finite());
            assert!((found.min_own..=found.max_own).contains(&exit.own));
            exits += 1;
        }
    }
    eprintln!("{} installed lots, {centres} centre vertices, {active} connected lots, {exits} usable exits, {mapped} portal coordinates, {shifted} shifted, {absent} exits to absent vertices",lot_ids.len());
    assert!(centres > 0 && active > 0 && exits >= active && mapped >= active);
    Ok(())
}
