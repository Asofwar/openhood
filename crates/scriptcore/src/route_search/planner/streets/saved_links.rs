//! Check the lot's stored links independently of path weights and door states.

use super::super::{
    components::ComponentWorld,
    connectivity::LotConnectivity,
    job::{PlanParams, PlanPoint},
    point_check::open_class,
    portal_cost::PortalObject,
};
use crate::route_search::world::SavedSearchWorld;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};

type Key = (usize, usize);
type Edges = BTreeMap<Key, Vec<Key>>;

// A strict upper bound on connectivity. Permit both directions of every
// stored link and join all references to the same portal across areas.
fn edges_with_crossings(
    map: &LotConnectivity,
    mut permits: impl FnMut(&PortalObject) -> Result<bool>,
) -> Result<Edges> {
    let mut owners = BTreeMap::new();
    let mut edges = Edges::new();
    let mut join = |a: Key, b: Key| {
        edges.entry(a).or_default().push(b);
        edges.entry(b).or_default().push(a);
    };
    for (area, record) in map.areas.iter().enumerate() {
        for (slot, portal) in record.portals.iter().enumerate() {
            let Some(portal) = portal else { continue };
            if let Some(previous) = owners.insert(portal.id, (area, slot)) {
                if permits(portal)? {
                    join(previous, (area, slot));
                }
            }
        }
        for (slot, links) in record.links.iter().enumerate() {
            for link in links {
                let other = usize::from(link.portal);
                anyhow::ensure!(
                    slot < record.portals.len() && other < record.portals.len(),
                    "link outside its area"
                );
                join((area, slot), (area, other));
            }
        }
    }
    Ok(edges)
}

fn walk(edges: &Edges, start: Key) -> BTreeSet<Key> {
    let mut found = BTreeSet::new();
    let mut pending = vec![start];
    while let Some(at) = pending.pop() {
        if found.insert(at) {
            if let Some(adjacent) = edges.get(&at) {
                pending.extend(adjacent);
            }
        }
    }
    found
}

#[test]
#[ignore = "requires OPENHOOD_TEST_SAVE_WORLD, OPENHOOD_TEST_ROUTE_LOT and OPENHOOD_TEST_ROUTE_POINT"]
fn saved_exterior_links_match_the_target_component() -> Result<()> {
    use oh_world::native_objects::NativeObjects;
    let file = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("world package")?;
    let id = std::env::var("OPENHOOD_TEST_ROUTE_LOT")?.parse::<u64>()?;
    let target = std::env::var("OPENHOOD_TEST_ROUTE_POINT")?;
    let mut fields = target.split(',');
    let point = PlanPoint {
        x: fields.next().context("target x")?.parse()?,
        z: fields.next().context("target z")?.parse()?,
        level: fields.next().context("target level")?.parse()?,
    };
    let package = oh_dbpf::Package::open(std::path::PathBuf::from(file))?;
    let objects = NativeObjects::from_saved([]).unwrap();
    let search = SavedSearchWorld::new(&objects, &package, [id], None, &|_, _| None)
        .context("missing lot view")?;
    let params = PlanParams::default();
    let portals = search
        .lot_portals(id, Some(params.path_type))
        .context("lot routing tables")?;
    let map = &portals.lot.connectivity;
    let area = usize::from(map.shared_area);
    let record = map.areas.get(area).context("missing shared area")?;
    let graph = edges_with_crossings(map, |_| Ok(true))?;
    // Also test the endpoints in both directions with the plan's point
    // classes. Leave one-way flags, locks and crossing costs unrestricted.
    let cache = portals.plan_cache(&params);
    let permits_point = |p| -> Result<bool> {
        Ok(portals
            .cell_class(&cache, p)
            .map_err(|_| anyhow::anyhow!("unreadable portal end"))?
            .is_some_and(open_class))
    };
    let physical = edges_with_crossings(map, |portal| {
        for first in [true, false] {
            if permits_point(portal.end(Some(params.path_type), first, false))?
                && (portal.shared_ends()
                    || permits_point(portal.end(Some(params.path_type), !first, true))?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    })?;
    let mut open = BTreeSet::new();
    let mut exits = 0;
    let mut assigned = BTreeMap::new();
    for (i, p) in record.portals.iter().enumerate() {
        if p.as_ref()
            .is_some_and(|portal| portal.shared_ends() && portal.waypoint & (1 << 29) == 0)
        {
            exits += 1;
            let root = portals
                .exit_root(u16::try_from(i)?)
                .map_err(|_| anyhow::anyhow!("unreadable exit"))?;
            if root != u16::MAX {
                assigned.insert((area, i), root);
                open.insert((area, i));
            }
        }
    }
    eprintln!(
        "LOT_LINKS roots={} exits={exits} open={} built={} shared_ready={}",
        record.components.len(),
        open.len(),
        map.tunnels_built,
        record.connected
    );
    for &root in &record.components {
        let found = walk(&graph, (area, usize::from(root)));
        let passable = walk(&physical, (area, usize::from(root)));
        assert!(passable.is_subset(&found));
        let stale = found.iter().any(|&(a, _)| !map.areas[a].connected);
        eprintln!(
            "LOT_LINKS zero={} total={} shared={} open={} stale={stale} physical_nodes={} physical_open={}",
            root == 0,
            found.len(),
            found.iter().filter(|&&(a, _)| a == area).count(),
            found.intersection(&open).count(),
            passable.len(),
            passable.intersection(&open).count()
        );
    }
    let reached = portals
        .reached_exits(Some(&params), point, true)
        .map_err(|_| anyhow::anyhow!("target flood needs mounted state"))?;
    let mut unrestricted = BTreeSet::new();
    let mut passable = BTreeSet::new();
    for &root in &reached {
        assert!(record.components.contains(&root));
        unrestricted.extend(walk(&graph, (area, usize::from(root))));
        passable.extend(walk(&physical, (area, usize::from(root))));
    }
    let selected = assigned
        .iter()
        .filter_map(|(&key, root)| reached.contains(root).then_some(key))
        .collect::<BTreeSet<_>>();
    eprintln!(
        "LOT_TARGET reached={} zero={} selected={} unrestricted_open={} physical_open={}",
        reached.len(),
        reached.contains(&0),
        selected.len(),
        unrestricted.intersection(&open).count(),
        passable.intersection(&open).count()
    );
    assert!(selected.is_subset(&passable));
    assert!(passable.is_subset(&unrestricted));
    assert!(!reached.is_empty());
    assert!(!open.is_empty());
    Ok(())
}

#[test]
fn structural_walk_connects_sides_even_when_permission_checks_would_block_them() {
    use super::super::connectivity::PortalLink;
    use std::sync::Arc;
    let mut map = LotConnectivity::default();
    map.resize_areas(5);
    let portal = |id| {
        Some(Arc::new(PortalObject {
            id,
            flags: 1,
            ..Default::default()
        }))
    };
    let link = |portal| PortalLink { portal, weight: 1. };
    map.areas[4].portals = vec![portal(2), portal(9), portal(13), portal(7)];
    map.areas[4].links = vec![vec![], vec![link(0)], vec![], vec![]];
    map.areas[3].portals = vec![portal(9), portal(13)];
    map.areas[3].links = vec![vec![link(1)], vec![]];
    let edges = edges_with_crossings(&map, |_| Ok(true)).unwrap();
    let found = walk(&edges, (4, 0));
    assert_eq!(
        found,
        BTreeSet::from([(4, 0), (4, 1), (4, 2), (3, 0), (3, 1)])
    );
    assert!(!found.contains(&(4, 3)));
    let cut = edges_with_crossings(&map, |portal| Ok(portal.id != 9)).unwrap();
    assert_eq!(walk(&cut, (4, 0)), BTreeSet::from([(4, 0), (4, 1)]));
}
