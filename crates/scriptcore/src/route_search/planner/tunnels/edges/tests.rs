use super::super::NodePoint;
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Map {
    tree: bool,
    samples: RefCell<Vec<[Point; 2]>>,
    roads: RefCell<Vec<Point>>,
    anchor: Option<Point>,
    paving: Vec<([i32; 2], Surface)>,
}

impl EdgeWorld for Map {
    fn size(&self) -> Result<[u32; 2], Unsupported> {
        Ok([8, 6])
    }

    fn ground_tree(&self, _: i32) -> bool {
        self.tree
    }

    fn occupied(&self, _: &LotConnectivity, rect: [Point; 2]) -> Result<bool, Unsupported> {
        self.samples.borrow_mut().push(rect);
        Ok(rect[0][0] < 0.0 || rect[0][1] > 5.0)
    }

    fn road_flags(&self, point: Point) -> Result<[bool; 2], Unsupported> {
        self.roads.borrow_mut().push(point);
        Ok([true, false])
    }

    fn anchor(&self, _: i32) -> Result<Option<Point>, Unsupported> {
        Ok(self.anchor)
    }

    fn paving(
        &self,
        cell: [i32; 2],
        _: i32,
        previous: Option<Surface>,
    ) -> Result<Option<Surface>, Unsupported> {
        Ok(self.paving.iter().find_map(|&(at, surface)| {
            (cell == at && previous.map_or(true, |same| surface == same)).then_some(surface)
        }))
    }
}

fn portal(key: u64, side: u32, [x, z]: Point) -> Arc<PortalObject> {
    Arc::new(PortalObject {
        id: key + 1,
        owner: (key << 16) | 0x1205,
        sides: [4, u16::MAX],
        flags: 2,
        other_extra: 1,
        ends: [NodePoint { x, z, level: 0 }; 2],
        waypoint: (side << 24) | 0x400b,
        ..PortalObject::default()
    })
}

fn lot(portals: Vec<Arc<PortalObject>>) -> LotConnectivity {
    let mut lot = LotConnectivity {
        lot_id: 99,
        edge_count: portals.len() as u32,
        portal_list: portals,
        ..LotConnectivity::default()
    };
    lot.resize_areas(5);
    lot.areas[4].portals = lot.portal_list.iter().cloned().map(Some).collect();
    lot
}

#[test]
fn edge_flags_are_overwritten_in_side_order_and_leave_the_corners_unsampled() {
    let mut lot = lot(vec![]);
    lot.edge_flags.insert(22, 4);
    let mut map = Map::default();
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.edge_flags.get(&22), Some(&4));
    assert!(map.samples.borrow().is_empty());
    map.tree = true;
    refresh(&map, &mut lot).unwrap();
    let samples = map.samples.borrow();
    assert_eq!(samples.len(), 20);
    assert_eq!(samples[0], [[1., -0.123], [2., 0.5]]);
    assert_eq!(samples[5], [[6., -0.123], [7., 0.5]]);
    assert_eq!(samples[6], [[8.123 - 0.5, 1.], [8.123, 2.]]);
    assert_eq!(samples[10], [[1., 6.123 - 0.5], [2., 6.123]]);
    assert_eq!(samples[19], [[-0.123, 4.], [0.5, 5.]]);
    assert_eq!(lot.edge_flags, [(0, 1), (7 << 16, 0), (5, 1)].into());
}

#[test]
fn snapped_landings_prefer_the_positive_offset_and_replace_old_geometry() {
    let mut lot = lot(vec![portal(0, 1, [3., 0.]), portal(1, 1, [7., 0.])]);
    lot.edge_flags = [(3 << 16, 1), (2 << 16, 0), (4 << 16, 0)].into();
    lot.matrices[1][3][0] = 10.;
    lot.matrices[0][3][0] = -10.;
    let map = Map::default();
    refresh(&map, &mut lot).unwrap();
    let p = &lot.portal_list[0];
    assert_eq!(p.ends[0].x, 4.5);
    assert_eq!(p.ends[1].x, 3.);
    assert_eq!(p.waypoint, 0x1100_400b);
    assert_eq!(p.waypoint_position, [14.5, -0.3]);
    assert!(Arc::ptr_eq(p, lot.areas[4].portals[0].as_ref().unwrap()));
    assert_eq!(map.roads.borrow()[0], p.waypoint_position);
    assert!(lot.removed_footprints.contains(&p.owner));
    let shape = &lot.footprints[0];
    assert_eq!(
        (shape.id, shape.kind, shape.level, shape.cost),
        (p.owner, 18, 0, 1.)
    );
    assert_eq!(
        shape.polygon,
        [[4.377, 0.], [4.377, 0.5], [4.623, 0.5], [4.623, 0.]]
    );
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.footprints.len(), 2);
}

#[test]
fn an_unchanged_corner_keeps_its_key_and_does_not_need_street_geometry() {
    let mut lot = lot(vec![portal(2, 9, [0.1, 0.1])]);
    lot.main_entrance = 9;
    let map = Map::default();
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.main_entrance, -1);
    assert_eq!(lot.portal_list[0].waypoint, 0x0900_400b);
    assert!(lot.removed_footprints.is_empty());
    assert!(map.roads.borrow().is_empty());
}

#[test]
fn a_rebuilt_exit_overrides_the_world_waypoint_access_bit() {
    let mut lot = lot(vec![portal(0, 1, [3.5, 0.])]);
    lot.edge_waypoints.insert((11 << 16) | 1, 0);
    lot.edge_flags.insert(3 << 16, 1);
    assert_eq!(lot.refreshed_exit(11, 1), None);
    refresh(&Map::default(), &mut lot).unwrap();
    assert_eq!(lot.refreshed_exit(11, 1), Some((0, true)));
    assert_eq!(lot.refreshed_exit(11, 2), None);
    lot.edge_flags.insert(3 << 16, 0);
    refresh(&Map::default(), &mut lot).unwrap();
    assert_eq!(lot.refreshed_exit(11, 1), Some((0, false)));
}

#[test]
fn automatic_entrance_uses_the_middle_of_the_nearest_matching_surface_run() {
    let mut lot = lot(vec![
        portal(1, 1, [0.5, 0.]),
        portal(2, 1, [4.5, 0.]),
        portal(3, 8, [0., 1.5]),
    ]);
    let tile = Surface::Floor([1, 2, 3, 4]);
    let map = Map {
        anchor: Some([3.5, 1.0]),
        paving: vec![
            ([1, 0], Surface::Paint(0)),
            ([2, 0], tile),
            ([3, 0], tile),
            ([4, 0], tile),
            ([5, 0], tile),
            ([6, 0], Surface::Paint(0)),
        ],
        ..Map::default()
    };
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.main_entrance, 1);
    assert_eq!(lot.portal_list[1].ends[0].x, 3.5);
    assert_eq!(lot.portal_list[1].ends[1].x, 4.5);
    assert_eq!(
        lot.footprints
            .iter()
            .filter(|shape| shape.id == lot.portal_list[1].owner)
            .count(),
        1
    );
}

#[test]
fn equal_candidate_scores_keep_the_first_portal_and_blocked_cells_are_skipped() {
    let mut lot = lot(vec![
        portal(1, 1, [2.5, 0.]),
        portal(2, 1, [3.5, 0.]),
        portal(3, 9, [0., 0.]),
    ]);
    let map = Map {
        anchor: Some([3., 1.]),
        ..Map::default()
    };
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.main_entrance, 0);
    lot.edge_flags.insert(2 << 16, 1);
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.main_entrance, 1);
    lot.edge_flags.insert(3 << 16, 1);
    refresh(&map, &mut lot).unwrap();
    assert_eq!(lot.main_entrance, -1);
}
