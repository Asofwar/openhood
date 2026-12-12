use super::boundary::{self, BoundaryWorld};
use super::*;
use crate::route_search::world_lot::tests::lot_package;
use std::cell::Cell;

pub(super) fn n(x: f32, z: f32, kind: u32) -> PlanNode {
    PlanNode {
        position: [x, 3.0, z],
        kind,
        ..PlanNode::default()
    }
}

struct Edges {
    lot: LotView,
    pavement: bool,
    probe: bool,
    clear: Result<bool, Unsupported>,
    checked_lot: Cell<bool>,
    checked_world: Cell<bool>,
}

impl Edges {
    fn fixture() -> Self {
        Self {
            lot: LotView::read(&lot_package(0.0, [0, 0]), 0x77).unwrap(),
            pavement: false,
            probe: false,
            clear: Ok(true),
            checked_lot: Cell::new(false),
            checked_world: Cell::new(false),
        }
    }
}

impl BoundaryWorld for Edges {
    fn near(&self, p: Xz, margin: f32) -> Result<Option<&LotView>, Unsupported> {
        Ok(boundary::within(&self.lot, p, margin).then_some(&self.lot))
    }

    fn sidewalk(&self, _: Xz) -> Result<bool, Unsupported> {
        Ok(self.pavement)
    }

    fn probe(&self, from: Xz, to: Xz) -> Result<bool, Unsupported> {
        assert_eq!(from, [-0.5, 1.0]);
        assert_eq!(to, [-1.5, 1.0]);
        Ok(self.probe)
    }

    fn clear_edge(&self, lot: Option<u64>, _: Xz, _: Xz) -> Result<bool, Unsupported> {
        if let Some(id) = lot {
            assert_eq!(id, 0x77);
            self.checked_lot.set(true);
        } else {
            self.checked_world.set(true);
        }
        self.clear
    }
}

#[test]
fn crossing_copies_the_outside_node_and_preserves_direction() {
    let mut outside = n(-1.0, 1.0, 8);
    outside.flags = 0x40;
    outside.object = 0x99;
    outside.level = 2;
    let inside = n(1.0, 1.0, 9);
    let mut inserted = outside;
    inserted.position[0] = -0.05;
    inserted.flags = 0x50;
    inserted.kind = 0;
    for [a, b] in [[outside, inside], [inside, outside]] {
        let mut nodes = vec![a, b];
        boundary::prepare(&Edges::fixture(), &mut nodes).unwrap();
        assert_eq!(nodes, [a, inserted, b]);
    }
}

#[test]
fn a_nearby_outside_point_or_a_portal_prevents_insertion() {
    let inside = n(1.0, 1.0, 0);
    for outside in [n(-0.04, 1.0, 0), n(-1.0, 1.0, 3)] {
        let mut nodes = vec![inside, outside];
        boundary::prepare(&Edges::fixture(), &mut nodes).unwrap();
        assert_eq!(nodes, [inside, outside]);
    }
}

#[test]
fn closed_and_expanded_lot_bounds_are_distinct() {
    let edges = Edges::fixture();
    assert!(boundary::within(&edges.lot, [2.0, 0.0], 0.0));
    assert!(boundary::within(&edges.lot, [-0.498, 0.0], 0.499));
    assert!(!boundary::within(&edges.lot, [-0.499, 0.0], 0.499));
    assert!(!boundary::within(&edges.lot, [0.0, 2.499], 0.499));
}

#[test]
fn an_edge_shift_requires_clearance_and_propagates_query_errors() {
    let mut edges = Edges::fixture();
    let base = vec![n(1.0, 1.0, 6), n(0.05, 1.0, 0), n(1.0, 1.0, 7)];
    let mut nodes = base.clone();
    edges.clear = Ok(false);
    boundary::prepare(&edges, &mut nodes).unwrap();
    assert_eq!(nodes, base);
    assert!(edges.checked_lot.get());
    assert!(!edges.checked_world.get());
    edges.clear = Err(Unsupported);
    assert_eq!(boundary::prepare(&edges, &mut nodes), Err(Unsupported));
    assert_eq!(nodes, base);
    edges.clear = Ok(true);
    boundary::prepare(&edges, &mut nodes).unwrap();
    assert_eq!(nodes[1].position, [-0.25, 3.0, 1.0]);
}

#[test]
fn sidewalk_offset_depends_on_travel_direction_and_the_outer_probe() {
    for (forward, open, x) in [
        (true, true, -1.25),
        (true, false, -0.75),
        (false, true, -0.5),
        (false, false, -0.25),
    ] {
        let mut edges = Edges::fixture();
        edges.pavement = true;
        edges.probe = open;
        let mut nodes = vec![n(0.5, 0.0, 0), n(0.01, 1.0, 0), n(0.5, 2.0, 0)];
        if !forward {
            nodes.reverse();
        }
        boundary::prepare(&edges, &mut nodes).unwrap();
        assert_eq!(nodes[1].position, [x, 3.0, 1.0]);
        assert!(edges.checked_world.get());
        assert!(!edges.checked_lot.get());
    }
}

#[test]
fn intersections_include_endpoints_but_exclude_almost_parallel_segments() {
    let a = [0.0, 0.0];
    let b = [1.0, 0.0];
    assert_eq!(intersection(a, b, b, [1.0, 1.0]), Some(b));
    assert_eq!(intersection(a, b, [0.0, -0.001], [1.0, 0.001]), None);
    assert_eq!(intersection(a, b, [2.0, -1.0], [2.0, 1.0]), None);
    assert_eq!(intersection(a, b, [0.5, 1.0], [0.5, 2.0]), None);
}

#[test]
fn a_crossing_moves_both_inner_points_unless_one_is_a_portal() {
    let mut path = [
        n(0.0, 0.0, 6),
        n(2.0, 2.0, 2),
        n(0.0, 2.0, 0),
        n(2.0, 0.0, 7),
    ];
    let original = path;
    uncross(&mut path);
    assert_eq!(path, original);
    path[1].kind = 0;
    uncross(&mut path);
    assert_eq!(path[1].position, [0.9, 3.0, 0.9]);
    assert_eq!(path[2].position, [1.1, 3.0, 0.9]);
}

#[test]
fn only_an_isolated_pair_loses_its_mode() {
    let modes = [6, 1, 1, 0, 11, 11, 10, 7];
    let mut nodes = modes.map(|kind| n(0.0, 0.0, kind));
    for flag in [0x80, 0x200, 0x4000_0000, 0x8000_0000] {
        collapse_pairs(&mut nodes, flag);
        assert_eq!(nodes.map(|n| n.kind), modes);
    }
    collapse_pairs(&mut nodes, 0);
    assert_eq!(nodes.map(|n| n.kind), [6, 0, 0, 0, 11, 11, 10, 7]);
    clear_markers(&mut nodes);
    assert_eq!(nodes.map(|n| n.kind), [6, 0, 0, 0, 11, 11, 0, 7]);
}
