use super::*;
use crate::route_search::planner::postprocess::tests::n;
use std::cell::RefCell;

#[derive(Default)]
struct Terrain {
    open: bool,
    threshold: bool,
    road: bool,
    probes: RefCell<Vec<(Xz, Xz)>>,
}

impl ShortcutWorld for Terrain {
    fn lot(&self, p: Xz) -> Result<Option<Lot>, Unsupported> {
        Ok((p[0] > 7.0).then_some(Lot {
            id: 4,
            special: true,
            ..Lot::default()
        }))
    }
    fn road(&self, _: Xz) -> Result<bool, Unsupported> {
        Ok(self.road)
    }
    fn passable(&self, a: PlanPoint, b: PlanPoint) -> Result<bool, Unsupported> {
        let mut log = self.probes.borrow_mut();
        log.push(([a.x, a.z], [b.x, b.z]));
        assert!(log.len() < 50);
        Ok(self.open || (self.threshold && a.x == 4.0 && b.z == 4.0))
    }
    fn road_ray(&self, a: Xz, b: Xz) -> Result<bool, Unsupported> {
        self.probes.borrow_mut().push((a, b));
        Ok(a[1] == -0.25)
    }
}

#[test]
fn a_sharp_bend_prefers_the_extension_from_the_goal_at_equal_distance() {
    let t = Terrain {
        open: true,
        ..Terrain::default()
    };
    let original = [
        n(-1.0, -1.0, 6),
        n(0.0, 0.0, 0),
        n(3.0, 1.0, 0),
        n(0.0, 2.0, 0),
        n(-1.0, 3.0, 7),
    ];
    let mut nodes = original;
    curves::bend(&t, &mut nodes).unwrap();
    assert_eq!(nodes[2].position, [1.5, 3.0, 0.5]);
    assert_eq!(
        *t.probes.borrow(),
        [([0.0, 0.0], [1.5, 1.5]), ([0.0, 2.0], [1.5, 0.5]),]
    );

    let mut protected = original;
    protected[2].kind = 2;
    let mut nodes = protected;
    curves::bend(&t, &mut nodes).unwrap();
    assert_eq!(nodes, protected);
    assert_eq!(t.probes.borrow().len(), 2);
    let mut nodes = original;
    curves::bend(&Terrain::default(), &mut nodes).unwrap();
    assert_eq!(nodes, original);
}

#[test]
fn clear_straight_line_replaces_a_walk_but_protects_the_transition() {
    let t = Terrain {
        open: true,
        ..Terrain::default()
    };
    let a = n(0.0, 0.0, 6);
    let b = n(2.0, 0.0, 7);
    let portal = n(1.0, 0.0, 2);
    let mut nodes = vec![a, n(0.5, 0.5, 0), portal, n(1.4, 0.5, 0), b];
    simplify(&t, &mut nodes, false).unwrap();
    assert_eq!(nodes, [a, portal, b]);
    simplify(&t, &mut nodes, true).unwrap();
    assert_eq!(nodes, [a, b]);
}

#[test]
fn an_intermediate_sample_can_become_a_shortcut_endpoint() {
    let t = Terrain {
        threshold: true,
        ..Terrain::default()
    };
    let mut nodes = vec![n(0.0, 0.0, 6), n(12.0, 0.0, 0), n(12.0, 12.0, 7)];
    nodes[1].object = 7;
    simplify(&t, &mut nodes, false).unwrap();
    assert_eq!(
        nodes.iter().map(xz).collect::<Vec<_>>(),
        [[0.0, 0.0], [4.0, 0.0], [12.0, 4.0], [12.0, 12.0]]
    );
    assert_eq!(nodes[1].object, 7);
    assert_eq!(nodes[2].object, 7);
}

#[test]
fn samples_skip_roads_and_change_levels_on_a_special_lot() {
    let mut t = Terrain::default();
    let nodes = [n(0.0, 0.0, 6), n(12.0, 0.0, 7)];
    let mut cursor = Cursor::at(&t, &nodes, 0).unwrap();
    cursor.next(&t, &nodes).unwrap();
    assert_eq!((cursor.position, cursor.level), ([4.0, 0.0], 0));
    cursor.next(&t, &nodes).unwrap();
    assert_eq!((cursor.position, cursor.level), ([8.0, 0.0], 1));
    t.road = true;
    let mut cursor = Cursor::at(&t, &nodes, 0).unwrap();
    cursor.next(&t, &nodes).unwrap();
    assert_eq!(cursor.index, 1);
    assert_eq!(cursor.position, [12.0, 0.0]);
}

#[test]
fn the_optional_skip_preserves_level_changes_and_marked_roads() {
    let mut nodes = [n(0.0, 0.0, 6), n(1.0, 0.0, 3), n(2.0, 0.0, 7)];
    nodes[2].level = 1;
    assert!(!skippable(&nodes, 1, true));
    nodes[2].level = 0;
    assert!(skippable(&nodes, 1, true));
    for kind in [1, 10, 11] {
        nodes[1].kind = kind;
        assert!(!skippable(&nodes, 1, true));
    }
    nodes[1].kind = 0;
    nodes[1].data = 20;
    nodes[2].data = 19;
    assert!(!skippable(&nodes, 1, false));
}

#[test]
fn the_second_probe_can_bypass_an_intermediate_obstruction() {
    let t = Terrain {
        threshold: true,
        ..Terrain::default()
    };
    let mut nodes = vec![
        n(4.0, 0.0, 6),
        n(4.0, 1.0, 0),
        n(4.0, 2.0, 0),
        n(4.0, 4.0, 0),
        n(4.0, 5.0, 7),
    ];
    simplify(&t, &mut nodes, false).unwrap();
    assert_eq!(
        nodes.iter().map(xz).collect::<Vec<_>>(),
        [[4.0, 0.0], [4.0, 4.0], [4.0, 5.0]]
    );
}

#[test]
fn a_near_start_can_be_skipped_without_a_ray() {
    let t = Terrain::default();
    let mut nodes = vec![n(0.0, 0.0, 6), n(0.25, 0.0, 0), n(2.0, 0.0, 7)];
    simplify(&t, &mut nodes, false).unwrap();
    assert_eq!(nodes.len(), 2);
    assert!(t.probes.borrow().is_empty());
}

#[test]
fn road_offsets_alternate_and_keep_both_nodes_parallel() {
    let t = Terrain::default();
    let mut nodes = [
        n(0.0, 0.0, 6),
        n(1.0, 0.0, 10),
        n(2.0, 0.0, 0),
        n(3.0, 0.0, 7),
    ];
    curves::shift_markers(&t, &mut nodes).unwrap();
    let first_z: Vec<_> = t.probes.borrow().iter().map(|p| p.0[1]).collect();
    assert_eq!(first_z, [0.0, 0.125, -0.125, 0.25, -0.25]);
    assert_eq!(xz(&nodes[1]), [1.0, -0.25]);
    assert_eq!(xz(&nodes[2]), [2.0, -0.25]);
}

#[test]
fn road_edges_and_tail_points_are_trimmed_without_dropping_the_goal() {
    let mut nodes = vec![
        n(0.0, 0.0, 6),
        n(1.0, 0.0, 0),
        n(2.0, 0.0, 1),
        n(3.0, 0.0, 0),
        n(3.8, 0.0, 0),
        n(3.9, 0.0, 0),
        n(4.0, 0.0, 7),
    ];
    curves::mark(&mut nodes, false);
    assert_eq!(
        nodes.iter().map(|v| v.kind).collect::<Vec<_>>(),
        [6, 10, 1, 10, 0, 7]
    );
    assert_eq!(xz(&nodes[4]), [3.8, 0.0]);
}

#[test]
fn an_activated_crossing_marks_the_point_before_a_turn() {
    let mut nodes = [
        n(0.0, 0.0, 6),
        n(2.0, 0.0, 0),
        n(3.0, 0.0, 10),
        n(4.0, 0.0, 0),
        n(1.0, 1.0, 7),
    ];
    nodes[2].data = 18;
    curves::release_turns(&mut nodes, 4, 2, 0.75968, true);
    assert_eq!(nodes[2].kind, 0);
    assert_eq!(nodes[1].flags, 0x20);
}
