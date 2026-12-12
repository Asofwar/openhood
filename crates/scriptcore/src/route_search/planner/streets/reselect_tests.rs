use super::super::{
    job::PlanParams,
    path::{test_world::World, LotExit, LotExits, PathPlan, PlanNode},
};
use super::{reselect, Components};
use oh_formats::world_routing::{Graph, Node};

fn world(clear: bool) -> World {
    let graph = Graph {
        dimensions: [1, 1],
        nodes: vec![Node {
            tile: [0; 2],
            point: [32, 16],
            usage: 2,
            edges: Vec::new(),
        }],
    };
    World {
        components: Some(Components::new(&graph)),
        graph: Some(graph),
        world_clear: clear,
        ..Default::default()
    }
}

fn side() -> LotExits {
    LotExits {
        lot: Some(1),
        exits: vec![LotExit {
            point: [4., 2.],
            waypoint: [0; 2],
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn point(x: f32) -> PlanNode {
    PlanNode {
        position: [x, 3., 2.],
        flags: 4,
        data: 9,
        ..Default::default()
    }
}

fn plan() -> PathPlan {
    PathPlan {
        nodes: vec![point(0.), point(3.5), point(4.5), point(9.)],
    }
}

#[test]
fn truncation_keeps_the_first_visible_contact_from_the_requested_end() {
    let w = world(true);
    let mut start = plan();
    let mut goal = plan();
    let params = PlanParams::default();
    assert_eq!(
        reselect(&w, &side(), &mut start, &params, true),
        Ok(Some([0; 2]))
    );
    let link = PlanNode {
        position: [4., -100., 2.],
        ..Default::default()
    };
    assert_eq!(start.nodes, [point(0.), point(3.5), link]);
    assert_eq!(
        reselect(&w, &side(), &mut goal, &params, false),
        Ok(Some([0; 2]))
    );
    assert_eq!(goal.nodes, [link, point(4.5), point(9.)]);
    assert_eq!(w.outside.borrow().len(), 2);
}

#[test]
fn blocked_or_penalized_exits_leave_the_original_path_intact() {
    let w = world(false);
    let mut original = plan();
    let params = PlanParams::default();
    assert_eq!(
        reselect(&w, &side(), &mut original, &params, true),
        Ok(None)
    );
    assert_eq!(original, plan());
    assert_eq!(w.outside.borrow().len(), 2);
    let mut exits = side();
    exits.exits[0].cost = 100_000.;
    let w = world(true);
    assert_eq!(
        reselect(&w, &exits, &mut original, &params, false),
        Ok(None)
    );
    assert_eq!(original, plan());
    assert!(w.outside.borrow().is_empty());
}

#[test]
fn a_floor_portal_blocks_reselection_and_a_duplicate_endpoint_is_not_inserted() {
    let w = world(true);
    let mut path = plan();
    let params = PlanParams::default();
    path.nodes[2].kind = 3;
    let original = path.clone();
    assert_eq!(reselect(&w, &side(), &mut path, &params, true), Ok(None));
    assert_eq!(path, original);
    assert!(w.outside.borrow().is_empty());
    path.nodes[2].level = 1;
    path.nodes[1].position[0] = 4. + 1. / 131_072.;
    assert_eq!(
        reselect(&w, &side(), &mut path, &params, true),
        Ok(Some([0; 2]))
    );
    assert_eq!(path.nodes.len(), 2);
    assert_eq!(path.nodes[1].data, 9);
}

#[test]
fn endpoints_wrong_flags_and_distant_nodes_are_not_tested() {
    let w = world(true);
    let mut path = PathPlan {
        nodes: vec![point(4.), point(3.), point(100.), point(4.)],
    };
    path.nodes[1].flags = 2;
    let original = path.clone();
    let params = PlanParams::default();
    assert_eq!(reselect(&w, &side(), &mut path, &params, false), Ok(None));
    assert_eq!(path, original);
    assert!(w.outside.borrow().is_empty());
}
