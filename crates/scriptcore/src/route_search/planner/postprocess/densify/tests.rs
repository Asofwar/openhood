use super::*;
use crate::route_search::planner::postprocess::tests::n;

#[derive(Default)]
struct Terrain {
    depth: f32,
    special: bool,
    invalid: bool,
}

impl SampleWorld for Terrain {
    fn submerged(&self, _: PlanPoint) -> Result<bool, Unsupported> {
        if self.invalid {
            Err(Unsupported)
        } else {
            Ok(self.depth > 0.0)
        }
    }
    fn special(&self, _: Xz) -> Result<bool, Unsupported> {
        Ok(self.special)
    }
    fn transition(&self, from: Xz, to: Xz) -> Result<Option<i16>, Unsupported> {
        Ok(if from[0] < 0.5 && to[0] >= 0.5 {
            Some(1)
        } else if from[0] < 1.5 && to[0] >= 1.5 {
            Some(0)
        } else {
            None
        })
    }
}

#[test]
fn spacing_uses_three_coordinates_and_preserves_the_endpoints() {
    let mut a = n(0.0, 0.0, 6);
    let mut b = n(0.0, 0.0, 7);
    a.object = 93;
    b.position[1] = 4.25;
    let mut nodes = vec![a, b];
    densify(&Terrain::default(), &mut nodes, 0).unwrap();
    assert_eq!(nodes.len(), 4);
    assert_eq!(nodes[0], a);
    assert_eq!(nodes[3], b);
    assert_eq!(nodes[1].position, [0.0, 3.5, 0.0]);
    assert_eq!(nodes[2].position, [0.0, 4.0, 0.0]);
    assert_eq!(nodes[2].kind, 0);
    assert_eq!(nodes[2].object, 93);
}

#[test]
fn started_on_water_skips_the_floor_query_and_keeps_level_transitions() {
    let terrain = Terrain {
        invalid: true,
        ..Terrain::default()
    };
    let mut nodes = vec![n(0.0, 0.0, 6), n(2.5, 0.0, 7)];
    assert_eq!(densify(&terrain, &mut nodes, 0), Err(Unsupported));
    assert_eq!(nodes.len(), 2);
    densify(&terrain, &mut nodes, 0x4000_0000).unwrap();
    assert_eq!(
        nodes.iter().map(|x| x.level).collect::<Vec<_>>(),
        [0, 1, 1, 0, 0, 0]
    );
}

#[test]
fn transition_codes_on_water_get_four_unit_spacing() {
    let terrain = Terrain {
        invalid: true,
        ..Terrain::default()
    };
    let mut a = n(0.0, 0.0, 13);
    a.data = 20;
    let mut nodes = vec![a, n(9.0, 0.0, 7)];
    densify(&terrain, &mut nodes, 0).unwrap();
    assert_eq!(
        nodes.iter().map(|x| x.position[0]).collect::<Vec<_>>(),
        [0.0, 4.0, 8.0, 9.0]
    );
    assert_eq!(nodes[1].kind, 13);
}

#[test]
fn roads_do_not_split_and_an_almost_exact_step_is_left_alone() {
    for (kind, length) in [(1, 7.0), (2, 7.0), (4, 7.0), (6, 0.50001)] {
        let mut nodes = vec![n(0.0, 0.0, kind), n(length, 0.0, 7)];
        densify(&Terrain::default(), &mut nodes, 0).unwrap();
        assert_eq!(nodes.len(), 2);
    }
}

#[test]
fn a_stroller_boundary_is_marked_only_until_the_ordinary_samples_begin() {
    let t = Terrain::default();
    let mut nodes = vec![n(0.0, 0.0, 6), n(3.0, 0.0, 7)];
    densify(&t, &mut nodes, 0x1800).unwrap();
    assert_eq!(
        nodes.iter().map(|n| n.flags).collect::<Vec<_>>(),
        [64, 64, 64, 64, 64, 0, 0]
    );
    assert_eq!(nodes[1].kind, 6);
    assert_eq!(nodes[5].kind, 0);
    let mut nodes = vec![n(0.0, 0.0, 6), n(1.0, 0.0, 7)];
    densify(&t, &mut nodes, 0x2800).unwrap();
    assert_eq!(nodes[1].flags, 0);
}

#[test]
fn stroller_boundary_on_a_dry_transition_has_a_matching_unmarked_copy() {
    let mut a = n(0.0, 0.0, 6);
    a.data = 2;
    let mut nodes = vec![a, n(1.0, 0.0, 7)];
    densify(&Terrain::default(), &mut nodes, 0x800).unwrap();
    assert_eq!(nodes.len(), 4);
    assert_eq!(nodes[1].position, nodes[2].position);
    assert_eq!(nodes[1].position[0], 0.002);
    assert_eq!((nodes[1].flags, nodes[2].flags), (64, 0));
}

#[test]
fn a_stroller_approach_inserts_points_before_the_portal_in_order() {
    let mut a = n(0.0, 0.0, 6);
    a.data = 1;
    let mut b = n(2.0, 0.0, 0);
    b.data = 1;
    let mut nodes = vec![a, b, n(2.25, 0.0, 2)];
    densify(&Terrain::default(), &mut nodes, 0x2800).unwrap();
    assert_eq!(nodes[0], a);
    assert_eq!(nodes[1].position[0], 0.5);
    assert_eq!(nodes[1].kind, 0);
    assert_eq!(nodes[1].flags, 0);
    assert_eq!(nodes[2].flags, 64);
    assert!(nodes
        .windows(2)
        .all(|p| p[0].position[0] < p[1].position[0]));
}
