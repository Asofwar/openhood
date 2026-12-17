//! Optional validation against a local world package. No game data is retained.

use super::{at, point_class, CellWorld, LotPortals, PlanParams, PortalCheckCache, PortalGoal};
use crate::route_search::geometry::Node;
use crate::route_search::planner::point_check;
use oh_dbpf::Package;
use oh_formats::types;

#[test]
#[ignore = "requires OPENHOOD_TEST_ROUTE_WORLD pointing to a world with saved routing spaces"]
fn classifies_points_on_every_lot_floor() {
    let path = std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD").expect("world package");
    let package = Package::open(std::path::PathBuf::from(path)).unwrap();
    let mut totals = [0usize; 7];
    let cache = PortalCheckCache::default();
    let mut planned = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x104,
        router: 0,
    }));
    planned.options = Some(Default::default());
    for resource in package
        .entries()
        .iter()
        .filter(|r| r.tgi.type_id == types::LOT_LOCATION)
    {
        totals[0] += 1;
        let bytes = package.read(resource).unwrap();
        let portals = LotPortals::read(&bytes, false).expect("readable lot portals");
        let lot = portals
            .geometry
            .as_ref()
            .expect("readable lot navigation tree");
        let id = resource.tgi.instance;
        assert_eq!(lot.placement.id(), id);
        let mut flooded = false;
        for point in portals.connectivity.portal_list.iter().flat_map(|p| p.ends) {
            let class = point_class(&portals, point.x, point.z, point.level).unwrap();
            let open = point_check::point_open(&portals, &cache, id, point).unwrap();
            assert_eq!(open, class.is_some_and(point_check::open_class));
            totals[5] += 1;
            if open && !flooded {
                let goal = PortalGoal {
                    point,
                    ..PortalGoal::default()
                };
                assert_eq!(lot.connected(&cache, &goal, &[goal]), Ok(Some([0].into())));
                flooded = true;
                totals[6] += 1;
            }
        }
        for level in lot.levels() {
            totals[1] += 1;
            for &entry in &level.entries {
                let _ = lot.raw_info(entry, &planned).unwrap();
                totals[2] += 1;
            }
            for fraction in [0.0, 0.25, 0.5, 0.75] {
                let [x, z] = lot.min;
                let [right, top] = lot.max;
                let mut point = at(x + (right - x) * fraction, z + (top - z) * fraction);
                point.level = level.floor;
                let cell = lot.cell(point, &cache).unwrap().unwrap();
                assert_eq!(cell.level, point.level);
                assert!(cell.size > 0.0 && cell.size <= lot.side);
                assert!(cell.cost.is_finite());
                assert_eq!(lot.tree_cell(point, &cache).unwrap(), Some(cell));
                totals[3] += 1;
            }
            if level.nodes.is_empty() {
                continue;
            }
            // Leaves of the ground floor reach every side of the lot; a root
            // square of the wrong size would scale them into a corner.
            let mut reach = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            let mut pending = vec![(0usize, lot.root_square())];
            while let Some((index, square)) = pending.pop() {
                match level.nodes[index] {
                    Node::Branch(children) => {
                        for (q, child) in children.into_iter().enumerate() {
                            if child != 0 {
                                pending.push((child as usize, square.child(q)));
                            }
                        }
                    }
                    Node::Leaf { .. } => {
                        let half = square.size * 0.5;
                        reach[0] = reach[0].min(square.x - half);
                        reach[1] = reach[1].min(square.z - half);
                        reach[2] = reach[2].max(square.x + half);
                        reach[3] = reach[3].max(square.z + half);
                        let mut point = at(square.x, square.z);
                        point.level = level.floor;
                        let cell = lot.tree_cell(point, &planned).unwrap().unwrap();
                        assert!(cell.size > 0.0 && cell.size <= square.size);
                        assert!(cell.cost.is_finite());
                        totals[4] += 1;
                    }
                }
            }
            if level.floor == 0 {
                // The saved trees leave the outer half metre of padding to
                // the floor default.
                let [left, bottom, right, top] = lot.placement.local_bounds();
                let inner = [left + 0.5, bottom + 0.5, right - 0.5, top - 0.5];
                assert!(
                    reach[0] <= inner[0]
                        && reach[1] <= inner[1]
                        && reach[2] >= inner[2]
                        && reach[3] >= inner[3],
                    "lot {id:016X}: leaves reach {reach:?}, bounds {inner:?}"
                );
            }
        }
    }
    let [lots, floors, groups, probes, leaves, endpoints, floods] = totals;
    eprintln!(
        "Lots {lots}, floors {floors}, groups {groups}, probes {probes}, leaf centers {leaves}, endpoints {endpoints}, floods {floods}"
    );
    assert!(lots > 0 && floors > 0 && leaves > 0);
    assert!(endpoints > 0 && floods > 0);
}
