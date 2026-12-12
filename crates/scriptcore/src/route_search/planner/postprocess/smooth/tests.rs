use super::*;
use crate::route_search::planner::postprocess::tests::n;
use std::cell::RefCell;

#[derive(Default)]
struct Terrain {
    indoors: bool,
    open: bool,
    blocked: bool,
    rays: RefCell<Vec<(PlanPoint, PlanPoint)>>,
    corridors: RefCell<Vec<f32>>,
}

impl ShortcutWorld for Terrain {
    fn lot(&self, _: Xz) -> Result<Option<Lot>, Unsupported> {
        Ok(self.indoors.then_some(Lot {
            id: 1,
            ..Lot::default()
        }))
    }
    fn passable(&self, a: PlanPoint, b: PlanPoint) -> Result<bool, Unsupported> {
        self.rays.borrow_mut().push((a, b));
        Ok(self.open)
    }
    fn road(&self, _: Xz) -> Result<bool, Unsupported> {
        unreachable!()
    }
    fn road_ray(&self, _: Xz, _: Xz) -> Result<bool, Unsupported> {
        unreachable!()
    }
}

impl SmoothWorld for Terrain {
    fn blocked(
        &self,
        lot: u64,
        _: PlanPoint,
        _: PlanPoint,
        radius: f32,
    ) -> Result<bool, Unsupported> {
        assert_eq!(lot, 1);
        self.corridors.borrow_mut().push(radius);
        Ok(self.blocked)
    }
}

#[test]
fn an_unrepresentable_sample_count_does_not_issue_rays() {
    let t = Terrain::default();
    let mut nodes = vec![n(0.0, 0.0, 6), n(f32::MAX, 0.0, 7)];
    let original = nodes.clone();
    assert_eq!(
        interpolate(&t, &mut nodes, [0.0; 2], [0.0; 2], 0),
        Err(Unsupported)
    );
    assert_eq!(nodes, original);
    assert!(t.rays.borrow().is_empty());
}

#[test]
fn the_end_facing_shapes_a_curve_while_preserving_node_metadata() {
    let mut nodes = vec![n(0.0, 0.0, 6), n(0.5, 0.0, 7)];
    nodes[0].object = 17;
    let t = Terrain {
        open: true,
        ..Terrain::default()
    };
    interpolate(&t, &mut nodes, [1.0, 0.0], [0.0, 1.0], 0).unwrap();
    assert_eq!(nodes.len(), 3);
    let weight = 1.0 / (1.0 + 2.0 * 0.0625 * 0.0625);
    assert_eq!(
        nodes[1].position,
        [0.25 + 0.0625 * weight, 3.0, -0.0625 * weight]
    );
    assert_eq!(nodes[1].object, 17);
    assert_eq!(nodes[1].kind, 0);
    assert_eq!(t.rays.borrow().len(), 4);
}

#[test]
fn opposite_or_disabled_goal_facing_skips_the_entire_span() {
    for (facing, flags) in [([-2.0, 0.0], 0), ([0.0, 1.0], 0x400_0000)] {
        let t = Terrain {
            open: true,
            ..Terrain::default()
        };
        let mut nodes = vec![n(0.0, 0.0, 6), n(1.0, 0.0, 7)];
        interpolate(&t, &mut nodes, [0.0, 0.0], facing, flags).unwrap();
        assert_eq!(nodes.len(), 2);
        assert!(t.rays.borrow().is_empty());
    }
}

#[test]
fn a_failed_outer_probe_requires_direct_checks_for_each_sample() {
    let t = Terrain::default();
    let mut nodes = vec![n(0.0, 0.0, 6), n(1.0, 0.0, 7)];
    let original = nodes.clone();
    interpolate(&t, &mut nodes, [0.0, 0.0], [0.0, 0.0], 0).unwrap();
    assert_eq!(nodes, original);
    assert_eq!(t.rays.borrow().len(), 3);
}

#[test]
fn same_lot_checks_two_widths_and_merges_collinear_points() {
    let t = Terrain {
        indoors: true,
        blocked: true,
        ..Terrain::default()
    };
    let mut nodes = vec![n(0.0, 0.0, 6), n(0.25, 0.0, 7)];
    interpolate(&t, &mut nodes, [0.0, 0.0], [0.0, 0.0], 0).unwrap();
    assert_eq!(t.corridors.borrow().as_slice(), [0.125, 0.25]);
    assert!(t.rays.borrow().is_empty());
    assert_eq!(nodes.len(), 3);
    assert!(nodes[1].position[0] > 0.15);
    assert_eq!(nodes[1].position[2], 0.0);
}

#[test]
fn water_transition_needs_both_ends_and_excludes_flagged_nodes() {
    let t = Terrain {
        open: true,
        ..Terrain::default()
    };
    for (flags, mask, kind) in [
        (0xc000_8000, 0, 13),
        (0x4000_8000, 0, 0),
        (0xc000_8000, 0x2000, 0),
    ] {
        let mut nodes = vec![n(0.0, 0.0, 6), n(0.5, 0.0, 7)];
        nodes[1].flags = mask;
        interpolate(&t, &mut nodes, [0.0, 0.0], [0.0, 0.0], flags).unwrap();
        assert_eq!(nodes[1].kind, kind);
        assert_eq!(nodes[1].data, if kind == 13 { 20 } else { 0 });
    }
}

#[test]
fn long_spans_test_only_the_ten_samples_nearest_each_end() {
    let t = Terrain::default();
    let mut nodes = vec![n(0.0, 0.0, 6), n(300.0, 0.0, 7)];
    interpolate(&t, &mut nodes, [0.0, 0.0], [0.0, 0.0], 0).unwrap();
    assert_eq!(t.rays.borrow().len(), 21);
}

#[test]
fn turns_split_from_the_back_and_keep_metadata_and_levels() {
    let mut nodes = vec![
        n(0.0, 0.0, 6),
        n(1.0, 0.0, 0),
        n(0.0, 0.0, 0),
        n(1.0, 0.0, 0),
        n(0.0, 0.0, 7),
    ];
    nodes[3].object = 37;
    split_turns(&mut nodes);
    assert_eq!(nodes.len(), 7);
    assert_eq!(nodes[1], n(1.0, 0.0, 0));
    assert_eq!(nodes[4].object, 37);
    assert_eq!(nodes[5].object, 37);
    assert_eq!(nodes[4].position[2].abs(), 0.0625);
    assert_eq!(nodes[4].position[2], -nodes[5].position[2]);
    let mut protected = vec![
        n(0.0, 0.0, 6),
        n(1.0, 0.0, 0),
        n(0.0, 0.0, 0),
        n(1.0, 0.0, 7),
    ];
    protected[1].level = 1;
    split_turns(&mut protected);
    assert_eq!(protected.len(), 4);
}
