use super::*;
use oh_formats::world_roads::{Link, Spline, WorldRoads};

fn road(z: f32) -> Spline {
    Spline {
        points: [[-15., z], [-5., z], [5., z], [15., z]],
        texture_set: 0,
        flag: false,
        flag_b: false,
        flag_c: false,
        links: vec![Link {
            slot: 1,
            object: 1,
            other_slot: 0,
        }],
    }
}

fn network(roads: Vec<Spline>) -> Roads {
    Roads::new(WorldRoads {
        roads,
        ..Default::default()
    })
}

fn flat(_: [f32; 2], _: bool) -> Result<f32, Unsupported> {
    Ok(6.)
}

#[test]
fn only_connected_streets_enter_the_radius_search() {
    let mut isolated = road(30.);
    isolated.links.clear();
    let streets = Roads::new(WorldRoads {
        roads: vec![isolated, road(0.), road(53.)],
        sidewalks: vec![road(30.)],
        ..Default::default()
    });
    // The first road has no links, the next has no radial direction, and
    // the last is within the first distance gate but fails the second.
    assert!(candidates(&streets, [0.; 2], 4, 30.).unwrap().is_empty());
    let streets = network(vec![road(30.)]);
    assert!(candidates(&streets, [0.; 2], 3, 30.).unwrap().is_empty());
    assert_eq!(candidates(&streets, [0.; 2], 4, 30.).unwrap().len(), 1);
}

#[test]
fn rejects_a_distant_midpoint_even_if_the_curve_crosses_the_target_circle() {
    let mut distant = road(20.);
    distant.points = [[0., 20.], [60., 20.], [120., 20.], [180., 20.]];
    assert!(candidates(&network(vec![distant]), [0.; 2], 4, 30.)
        .unwrap()
        .is_empty());
}

#[test]
fn the_projected_target_selects_the_side_and_the_deck_test() {
    let streets = network(vec![road(20.)]);
    let run = |distance, bridges| {
        let ranked = candidates(&streets, [0.; 2], 4, distance).unwrap();
        choose(
            &ranked,
            4,
            |_, deck| {
                assert_eq!(deck, bridges);
                Ok(7.)
            },
            |_| Ok(false),
            |_| Ok(true),
        )
        .unwrap()
        .unwrap()
    };
    // Even when the origin lies below the road, the point at the
    // requested radius may lie on the opposite side.
    let near = run(18., false);
    let far = run(30., true);
    assert_eq!(near.position, [0., 7., 14.5]);
    assert_eq!(far.position, [0., 7., 25.5]);
    assert_ne!(near.rotation, far.rotation);
    assert_eq!(run(20., true), far);
}

#[test]
fn visibility_precedes_distance_then_visible_places_retain_their_order() {
    let streets = network(vec![road(32.), road(29.), road(30.)]);
    let ranked = candidates(&streets, [0.; 2], 4, 30.).unwrap();
    let mut seen = Vec::new();
    let place = choose(
        &ranked,
        4,
        flat,
        |p| {
            seen.push(p[2]);
            Ok(p[2] != 26.5)
        },
        |_| Ok(true),
    )
    .unwrap()
    .unwrap();
    assert_eq!(seen, [35.5, 34.5, 26.5]);
    assert_eq!(place.position, [0., 6., 26.5]);
    let visible = choose(&ranked, 4, flat, |_| Ok(true), |_| Ok(true))
        .unwrap()
        .unwrap();
    assert_eq!(visible.position, [0., 6., 35.5]);
}

#[test]
fn visible_fallback_checks_reachability_only_after_hidden_candidates() {
    let streets = network(vec![road(30.), road(32.)]);
    let ranked = candidates(&streets, [0.; 2], 0, 30.).unwrap();
    let mut checked = Vec::new();
    let found = choose(
        &ranked,
        0,
        flat,
        |p| Ok(p[2] == 32.),
        |p| {
            checked.push(p.position[2]);
            Ok(p.position[2] == 32.)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(checked, [30., 32.]);
    assert_eq!(found.position, [0., 6., 32.]);
}

#[test]
fn clamp_radius_to_one_and_keep_unknown_visibility_distinct_from_no_place() {
    let streets = network(vec![road(1.), road(3.)]);
    let ranked = candidates(&streets, [0.; 2], 5, -1.).unwrap();
    assert_eq!(ranked.len(), 1);
    assert_eq!(
        choose(&ranked, 5, flat, |_| Err(Unsupported), |_| Ok(true)),
        Err(Unsupported)
    );
    let place = choose(&ranked, 5, flat, |_| Ok(false), |_| Ok(true))
        .unwrap()
        .unwrap();
    assert_eq!(place.position[..2], [0., 6.]);
    assert!(place.position[2].to_bits().abs_diff(7f32.to_bits()) <= 1);
    assert_eq!(
        choose(&ranked, 5, flat, |_| Ok(false), |_| Ok(false)),
        Ok(None)
    );
}

#[cfg(native_stubs)]
fn vehicle_footprint() -> crate::saved_native_reader::footprints::ObjectFootprint {
    use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
    use oh_formats::footprint::{Area, Footprint};

    let surface = Footprint {
        version: 8,
        areas: vec![Area {
            name: 1,
            priority: 0,
            flags: 5,
            points: vec![[0., 0.], [1., 0.], [1., 1.]],
            intersection: 0,
            surface_type: 0,
            extra_mask: Some(0),
            surface_attributes: 4,
            level_offset: 0,
            height: Some(1.),
            bounds: [0., 0., 1., 1.],
        }],
        slots: vec![],
    };
    ObjectFootprint::Loaded(FootprintState::created([None; 2], [Some(&surface), None]).unwrap())
}

/// The proxy of a model without geometry, the visual of object 21.
#[cfg(native_stubs)]
const EMPTY_MODEL: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: oh_formats::types::VPXY,
    group: 1,
    instance: 0x55_0001,
};

#[cfg(native_stubs)]
fn placed_objects(origin: [f32; 3]) -> oh_world::native_objects::NativeObjects {
    use oh_world::native_objects::{
        NativeGroupFrame, NativeObjectState, NativeObjects, NativeSpatialComponents,
        NativeTransform,
    };
    let actor = NativeObjectState {
        guid: 17,
        group: 99,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            physics_visible_for_los: Some(false),
            sim: true,
            steering: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: Some(0),
        transform: Some(NativeTransform {
            position: origin,
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: None,
    };
    let mut car = actor.clone();
    car.guid = 19;
    car.spatial.sim = false;
    car.spatial.footprint = true;
    car.spatial.model = true;
    car.visual = Some(oh_dbpf::Tgi {
        type_id: oh_formats::types::VPXY,
        group: 0,
        instance: 0,
    });
    let mut jig = car.clone();
    jig.guid = 21;
    jig.visual = Some(EMPTY_MODEL);
    NativeObjects::from_saved([actor, car, jig]).unwrap()
}

#[cfg(native_stubs)]
#[test]
fn the_mounted_search_uses_the_actor_body_and_samples_the_selected_street() {
    use crate::saved_native_reader::{
        routes::direct_test::flat_ground, SavedNativeReader, SavedSpatialShape,
        HUMAN_BOUNDING_RADIUS, READERS, TEST_WORLD,
    };
    let _exclusive = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (package, map) = flat_ground();
    let mut routing = crate::saved_world_routing::routing_fixture(7, false);
    routing.terrain =
        crate::route_search::height::terrain::Terrain::read(&package, &package, &map).unwrap();
    routing.heightmap = map;
    routing.extents = Some([0., 0., 256., 256.]);
    routing.sea_level = Some(0.);
    let near = road(50.);
    let far = road(220.);
    let mut streets = vec![near, far];
    for segment in &mut streets {
        for point in &mut segment.points {
            point[0] += 32.;
        }
    }
    routing.roads = Some(network(streets));
    let origin = [32., 1., 20.];
    let _mounted = SavedNativeReader::mount(
        placed_objects(origin),
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        Some(routing),
    )
    .unwrap();
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.spatial_shapes.insert(17, SavedSpatialShape::Human);
    reader.footprints.insert(19, vehicle_footprint());
    reader.footprints.insert(21, vehicle_footprint());
    let world = crate::route_search::world::SavedSearchWorld::new(
        &reader.world,
        &package,
        [],
        Some(0.),
        &|_, _| Some(1.),
    )
    .unwrap();
    let item = actors::Actor::read(reader, &world, 17).unwrap().unwrap();
    assert_eq!(item.radius, HUMAN_BOUNDING_RADIUS);
    let model = actors::Actor::read(reader, &world, 19).unwrap().unwrap();
    assert_eq!(model.radius, 0.75_f32.sqrt());
    for (radius, z) in [(30., 55.5), (200., 225.5)] {
        for object in [0, 17, 19, 88] {
            let place = mounted(reader, Some(&package), None, object, origin, 4, radius)
                .unwrap()
                .unwrap();
            assert_eq!(place.position, [32., 1., z]);
        }
    }
    // A model without geometry has an infinite body, so with a camera every
    // place counts as visible and the visible places are tried in order.
    super::super::sight::bridge::remember_bounds(EMPTY_MODEL, [[f32::MAX; 3], [f32::MIN; 3]]);
    reader.camera_visibility.test_view();
    reader.applied_camera = Some(crate::saved_camera::SavedCameraView {
        eye: [32., 50., 20.],
        target: [32., 0., 21.],
    });
    let jig = actors::Actor::read(reader, &world, 21).unwrap().unwrap();
    assert_eq!(jig.radius, f32::INFINITY);
    let place =
        mounted(reader, Some(&package), None, 21, origin, 4, 30.).map(|p| p.unwrap().position);
    assert_eq!(place, Ok([32., 1., 55.5]));
    reader.applied_camera = None;

    // The driving-lane variant must also plan a return route.
    let routing = reader.routing.as_mut().unwrap();
    routing.grid = crate::route_search::planner::world_grid::WorldGrid {
        width: 5,
        height: 4,
        cells: vec![[0, 0]; 20],
        ..Default::default()
    };
    routing.extents = Some([0., 0., 16., 16.]);
    let mut lane = road(1.);
    lane.points = [[1., 1.], [3., 1.], [5., 1.], [7., 1.]];
    routing.roads = Some(network(vec![lane]));
    let drive = |reader: &super::super::Reader| {
        mounted(reader, Some(&package), None, 19, [2., 1., 1.], 0, 2.)
    };
    assert_eq!(drive(reader), Ok(None));
    let routing = reader.routing.as_mut().unwrap();
    for (node, point) in routing.graph.nodes.iter_mut().zip([[16, 8], [32, 24]]) {
        // Only vertices with the edge-type bit set expose the lane connection.
        node.usage = 0x40 | 5;
        node.point = point;
    }
    // A single driving edge only allows travel from the candidate to the origin.
    routing.graph.nodes[1].edges[0].kind = 3;
    routing.components = crate::route_search::planner::streets::Components::new(&routing.graph);
    let driven = drive(reader).unwrap().unwrap();
    assert_eq!(driven.position, [4., 1., 3.]);
    let routing = reader.routing.as_mut().unwrap();
    routing.graph.nodes[1].edges[0].kind = 7;
    routing.graph.nodes[0].edges[0].kind = 3;
    assert_eq!(drive(reader), Ok(None));
}
