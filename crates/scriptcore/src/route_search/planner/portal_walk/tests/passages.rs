use super::*;
use crate::route_search::planner::portal_state::PlanParams;

fn tunnel(owner: u64, center: f32, cost: f32) -> PortalObject {
    PortalObject {
        owner,
        id: owner,
        ends: [point(center - 0.5), point(center + 0.5)],
        cost,
        sides: [1, 1],
        tag: 71,
        extra: 45,
        ..PortalObject::default()
    }
}

fn with_internal(doors: Vec<PortalObject>) -> LotConnectivity {
    let mut lot = lot();
    lot.internal_count = doors.len() as u32;
    lot.areas[1].internal = doors.into_iter().map(Arc::new).collect();
    lot
}

fn path(xs: &[f32]) -> Vec<PlanNode> {
    xs.iter()
        .copied()
        .enumerate()
        .map(|(i, x)| PlanNode {
            position: [x, 5., 2.],
            kind: if i == 0 {
                6
            } else if i + 1 == xs.len() {
                7
            } else {
                0
            },
            cost: 100.,
            indices: [i as u16, 0, 0],
            ..PlanNode::default()
        })
        .collect()
}

#[test]
fn passage_replaces_inner_nodes_and_inherits_the_two_retained_neighbors() {
    let map = Map::default();
    let cache = PortalCheckCache::default();
    let lot = with_internal(vec![tunnel(14, 1.5, 3.)]);
    let mut nodes = path(&[0., 1., 1.1, 1.4, 1.6, 1.9, 2., 2.5]);
    internal_passages(&map, &lot, &cache, &mut nodes, false).unwrap();
    assert_eq!(
        nodes.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [6, 0, 2, 3, 0, 7]
    );
    assert_eq!(
        nodes.iter().map(|n| n.indices[0]).collect::<Vec<_>>(),
        [0, 1, 1, 6, 6, 7]
    );
    assert_eq!(nodes[2].position, [1., 5., 2.]);
    assert_eq!(nodes[3].position, [2., 5., 2.]);
    assert_eq!((nodes[2].cost, nodes[3].cost), (0., 3.));
    for n in &nodes[2..4] {
        assert_eq!((n.object, n.tag, n.extra), (14, 71, 45));
    }
}

#[test]
fn consecutive_samples_choose_the_cheapest_detected_passage() {
    let lot = with_internal(vec![
        tunnel(1, 1., 4.),
        tunnel(2, 1.5, 2.),
        tunnel(3, 2., 2.),
    ]);
    let mut cache = PortalCheckCache::new(Some(PlanParams::default()));
    for (ignored, expected) in [(vec![], 2), (vec![2], 1)] {
        cache.ignored = ignored;
        let mut nodes = path(&[0., 1., 1.5, 2., 2.5]);
        internal_passages(&Map::default(), &lot, &cache, &mut nodes, false).unwrap();
        assert_eq!(nodes.iter().find(|n| n.kind == 2).unwrap().object, expected);
        if expected == 2 {
            assert_eq!(nodes.iter().filter(|n| n.kind == 3).count(), 1);
        } else {
            assert_eq!(nodes.iter().filter(|n| n.kind == 3).count(), 2);
        }
    }
}

#[test]
fn a_narrow_passage_respects_the_path_radius_and_regular_door_overlap() {
    let narrow = PortalObject {
        flags: 4,
        ..tunnel(11, 1.5, 2.)
    };
    let lot = with_internal(vec![narrow.clone()]);
    let mut cache = PortalCheckCache::new(Some(PlanParams::default()));
    let mut nodes = path(&[0., 1.645, 2.5]);
    internal_passages(&Map::default(), &lot, &cache, &mut nodes, false).unwrap();
    assert_eq!(nodes[1].kind, 2);
    cache.params.as_mut().unwrap().path_type = 2;
    let mut nodes = path(&[0., 1.645, 2.5]);
    internal_passages(&Map::default(), &lot, &cache, &mut nodes, false).unwrap();
    assert_eq!(nodes, path(&[0., 1.645, 2.5]));
    let overlap = with_internal(vec![narrow, tunnel(12, 1.6, 1.)]);
    let mut nodes = path(&[0., 1.5, 2.5]);
    internal_passages(&Map::default(), &overlap, &cache, &mut nodes, false).unwrap();
    assert_eq!(nodes, path(&[0., 1.5, 2.5]));
}

#[test]
fn exiting_a_door_switches_the_passage_table_for_later_nodes() {
    let mut lot = with_internal(vec![tunnel(7, 3.0, 1.0)]);
    lot.internal_count += 1;
    lot.areas[2].internal.push(Arc::new(PortalObject {
        sides: [2, 2],
        ..tunnel(8, 3.0, 4.0)
    }));
    let mut nodes = path(&[0., 2.0, 2.5, 3.0, 4.0]);
    nodes[1].kind = 2;
    nodes[2].kind = 3;
    let first_pair = nodes[1..=2].to_vec();
    internal_passages(
        &Map::default(),
        &lot,
        &PortalCheckCache::default(),
        &mut nodes,
        false,
    )
    .unwrap();
    assert_eq!(nodes[1..=2], first_pair);
    assert_eq!((nodes[3].kind, nodes[3].object), (2, 8));
    assert_eq!((nodes[4].kind, nodes[4].object), (3, 8));
    assert_eq!(nodes[5].kind, 7);
}

#[test]
fn reverse_direction_selects_reverse_variants_only_on_eligible_paths() {
    use crate::route_search::planner::portal_cost::PortalVariant;
    let door = PortalObject {
        variants: vec![PortalVariant {
            points: [point(0.6), point(2.4), point(2.1), point(0.9)],
            mask: u64::MAX,
        }],
        ..tunnel(12, 1.5, 1.)
    };
    let lot = with_internal(vec![door]);
    for (path_type, want) in [(0x104, [2., 1.]), (0x204, [2.1, 0.9])] {
        let cache = PortalCheckCache::new(Some(PlanParams {
            path_type,
            router: 0,
        }));
        let mut nodes = path(&[2.25, 1.5, 0.5]);
        internal_passages(&Map::default(), &lot, &cache, &mut nodes, false).unwrap();
        assert_eq!([nodes[1].position[0], nodes[2].position[0]], want);
    }
}

#[test]
fn a_world_path_converts_only_the_inserted_pair_back_to_world_space() {
    let mut lot = with_internal(vec![tunnel(9, 1.5, 2.)]);
    lot.matrices[0][3][2] = -10.;
    lot.matrices[1][3][2] = 10.;
    let mut nodes = path(&[0., 1.5, 2.5]);
    for n in &mut nodes {
        n.position[2] += 10.;
    }
    internal_passages(
        &Map::default(),
        &lot,
        &PortalCheckCache::default(),
        &mut nodes,
        true,
    )
    .unwrap();
    assert_eq!(
        nodes.iter().map(|n| n.position[0]).collect::<Vec<_>>(),
        [0., 1., 2., 2.5]
    );
    assert!(nodes.iter().all(|n| n.position[2] == 12.));
}
