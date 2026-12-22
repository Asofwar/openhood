//! Optional validation against a local world package. No game data is retained.

use super::{at, point_class, CellWorld, LotPortals, PlanParams, PortalCheckCache, PortalGoal};
use crate::route_search::geometry::{Level, LotGeometry, Node};
use crate::route_search::planner::point_check;
use oh_dbpf::Package;
use oh_formats::types;

/// Shapes of one outline whose saved cells do not cover that outline. A tree
/// with a wrong origin moves the cells of every shape by the same distance.
fn misplaced_shapes(lot: &LotGeometry, level: &Level) -> usize {
    let mut cells = vec![[f32::MAX, f32::MAX, f32::MIN, f32::MIN]; level.entries.len()];
    let mut pending = vec![(0usize, lot.root_square())];
    while let Some((index, square)) = pending.pop() {
        match &level.nodes[index] {
            Node::Branch(children) => pending.extend(
                (0..4)
                    .filter(|&q| children[q] != 0)
                    .map(|q| (children[q] as usize, square.child(q))),
            ),
            Node::Leaf { range, .. } => {
                let size = square.size / 8.0;
                let [left, bottom] = [square.x, square.z].map(|v| v - square.size * 0.5);
                for entry in &level.masks[range.clone()] {
                    let covered = &mut cells[entry.level_index as usize];
                    for bit in (0..64).filter(|bit| entry.mask >> bit & 1 != 0) {
                        let x = left + (bit % 8) as f32 * size;
                        let z = bottom + (bit / 8) as f32 * size;
                        covered[0] = covered[0].min(x);
                        covered[1] = covered[1].min(z);
                        covered[2] = covered[2].max(x + size);
                        covered[3] = covered[3].max(z + size);
                    }
                }
            }
        }
    }
    let [left, bottom, right, top] = lot.placement.local_bounds();
    let mut misplaced = 0;
    for (entry, covered) in level.entries.iter().zip(cells) {
        let Some(shape) = lot.register.shape(entry.geometry_id) else {
            continue;
        };
        let mut groups = shape.groups.iter().filter(|g| !g.contours.is_empty());
        let (Some(group), None) = (groups.next(), groups.next()) else {
            continue;
        };
        let [x0, z0, x1, z1] = group.bounds;
        if covered[0] > covered[2] || x0 < left || z0 < bottom || x1 > right || z1 > top {
            continue;
        }
        // The cells may miss the tip of a corner, never a whole cell.
        let slack = 0.125;
        let covers = covered[0] <= x0 + slack
            && covered[1] <= z0 + slack
            && covered[2] >= x1 - slack
            && covered[3] >= z1 - slack;
        misplaced += usize::from(!covers);
    }
    misplaced
}

#[test]
#[ignore = "requires OPENHOOD_TEST_ROUTE_WORLD pointing to a world with saved routing spaces"]
fn classifies_points_on_every_lot_floor() {
    let path = std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD").expect("world package");
    let package = Package::open(std::path::PathBuf::from(path)).unwrap();
    let mut totals = [0usize; 7];
    let mut misplaced = 0;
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
            misplaced += misplaced_shapes(lot, level);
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
                let inner = lot.placement.local_bounds();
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
    assert_eq!(misplaced, 0, "shapes away from their saved cells");
    assert!(lots > 0 && floors > 0 && leaves > 0);
    assert!(endpoints > 0 && floods > 0);
}
