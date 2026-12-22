use super::*;

fn path(length: f32, hash: u32) -> RoutingPath {
    let mut path = RoutingPath::from_points(&[[0.; 3], [length, 0., 0.]]);
    path.length = length;
    path.hash = hash;
    path
}

#[test]
fn check_the_final_endpoint_even_when_the_remaining_distance_stops_at_a_transition() {
    let walk = 0xC660_0B67;
    let road = 0xF00E_2192;
    let paths = [path(4., walk), path(1., walk), path(36., road)];
    assert_eq!(destination(&paths, 2.99, 2.), None);
    assert_eq!(destination(&paths, 3., 2.), Some([36., 0., 0.]));
    assert_eq!(destination(&paths[2..], 21., 15.), Some([36., 0., 0.]));
    assert_eq!(destination(&paths[2..], 20.99, 15.), None);
    assert_eq!(destination(&[], 0., 2.), None);
}

/// A stop request leaves the assigned path in place until the body stops.
pub(in crate::saved_native_reader::routes) fn moving(reader: &Reader, guid: u64) {
    assert_eq!(
        waiting::check(
            reader,
            guid,
            || panic!("unexpected array read"),
            0.25,
            0x2110
        ),
        Ok(2)
    );
}

fn idle_on_a_road(reader: &mut Reader, actor: u64) {
    use crate::road_network::Roads;
    use oh_formats::world_roads::{Spline, WorldRoads};

    let spline = |z| Spline {
        points: [[0., z], [2., z], [4., z], [6., z]],
        texture_set: 0,
        flag: false,
        flag_b: false,
        flag_c: false,
        links: Vec::new(),
    };
    let network = |roads, sidewalks| {
        Roads::new(WorldRoads {
            version: 13,
            roads,
            sidewalks,
            ..WorldRoads::default()
        })
    };
    let previous = reader.routing.as_mut().unwrap().roads.take();
    for roads in [
        network(vec![spline(1.)], vec![]),
        network(vec![spline(6.)], vec![]),
        network(vec![], vec![spline(1.)]),
    ] {
        reader.routing.as_mut().unwrap().roads = Some(roads);
        assert_eq!(
            waiting::check(reader, actor, || Some(None), 0.25, 0x2110),
            Ok(128)
        );
    }
    reader.routing.as_mut().unwrap().roads = previous;
}

/// Uses the same mounted reader and synthetic two-metre route as the motion tests.
/// Keep its reader guard held during every obstruction check.
pub(in crate::saved_native_reader::routes) fn mounted(
    reader: &mut Reader,
    handle: u32,
    actor: u64,
    planned: &SavedRoute,
    package: oh_dbpf::Package,
) {
    use crate::{save_resource_scope::mount_saved_world, saved_routes::tests::fixture};
    use oh_world::native_objects::{NativeGroupFrame, NativeObjects, NativeTransform};
    let _mount = mount_saved_world(package.into(), None, None).unwrap();
    let start = [2., 1., 1.];
    let end = [4., 1., 1.];
    let template = reader
        .world
        .get(reader.world.handle_for_guid(actor).unwrap())
        .unwrap();
    let body = |guid, position| {
        let mut body = template.clone();
        body.guid = guid;
        body.group_origin = [0.; 3];
        body.group_heading = 0.;
        body.destination_frame = Some(NativeGroupFrame::default());
        body.spatial.steering = true;
        body.spatial.steering_kind = 1;
        body.spatial.sim = true;
        body.spatial.query_visible = true;
        body.transform = Some(NativeTransform {
            position,
            rotation: [0., 0., 0., 1.],
            parent: None,
        });
        body
    };
    // 9 has no pose, so its range record stays open.
    let mut unplaced = body(9, start);
    unplaced.transform = None;
    let scene =
        NativeObjects::from_saved([body(actor, start), body(42, end), body(7, end), unplaced])
            .unwrap();
    let previous_world = std::mem::replace(&mut reader.world, scene);
    let previous_guids = std::mem::replace(&mut reader.spatial_guids, vec![actor, 42, 7]);
    let previous_shapes = std::mem::replace(
        &mut reader.spatial_shapes,
        [actor, 42, 7]
            .map(|id| (id, crate::saved_native_reader::SavedSpatialShape::Human))
            .into_iter()
            .collect(),
    );
    reader.query_revision += 1;
    assert_eq!(
        waiting::check(reader, actor, || None, 0.25, 0x2110),
        Err("ignore_ids".into())
    );
    assert_eq!(
        waiting::check(reader, actor, || Some(Some(vec![actor])), 0.25, 0x2110),
        Ok(0)
    );
    assert_eq!(
        waiting::check(reader, actor, || Some(None), 0.25, 0x2110),
        Ok(4)
    );
    assert_eq!(
        waiting::check(reader, actor, || Some(Some(vec![])), 0.25, 0x2110),
        Ok(4)
    );
    assert_eq!(
        waiting::check(reader, 7, || Some(Some(vec![7])), 0.25, 0x2110),
        Ok(4)
    );
    assert_eq!(
        waiting::check(reader, 7, || Some(Some(vec![7, 42])), 0.25, 0x2110),
        Ok(0)
    );
    idle_on_a_road(reader, actor);
    reader.spatial_guids.push(9);
    reader
        .spatial_shapes
        .insert(9, crate::saved_native_reader::SavedSpatialShape::Human);
    reader.query_revision += 1;
    assert_eq!(
        waiting::check(reader, actor, || Some(Some(vec![actor])), 0.25, 0x2110)
            .map_err(|refused| refused.check),
        Err("sim_range")
    );
    assert_eq!(
        reader.uncertain_route_person(start, 0.25, &[actor]),
        Some((9, None))
    );
    assert_eq!(
        reader.uncertain_route_person(start, 0.25, &[actor, 9]),
        None
    );
    reader.spatial_guids = previous_guids;
    reader.spatial_shapes = previous_shapes;
    reader.query_revision += 1;
    let slot = reader.object_handles[&handle];
    let mut subject = fixture(None);
    crate::saved_routes::tests::assign_follower(&mut subject, actor);
    let previous = reader.payloads[slot].replace(SavedPayload::Route(Box::new(subject).into()));

    assert_eq!(resolve(reader, u32::MAX, Query::Routable(start)), Ok(0));
    let available = |r: &Reader, point| resolve(r, handle, Query::Routable(point));
    assert_eq!(available(reader, start), Ok(1));
    assert_eq!(available(reader, [16., 1., 1.]), Ok(0));
    let old_sea = reader.routing.as_mut().unwrap().sea_level.replace(2.);
    let Some(SavedPayload::Route(subject)) = &reader.payloads[slot] else {
        unreachable!()
    };
    subject.borrow_mut().set_option(1 << 60, false, false);
    subject.borrow_mut().set_option(2, false, true);
    assert_eq!(available(reader, start), Ok(0));
    subject.borrow_mut().set_option(1 << 60, true, false);
    assert_eq!(available(reader, start), Ok(1));
    subject.borrow_mut().set_option(1 << 60, false, false);
    subject.borrow_mut().set_option(2, true, true);
    assert_eq!(available(reader, start), Ok(1));
    assert!(subject.borrow().plan_state().subpaths.is_empty());
    reader.routing.as_mut().unwrap().sea_level = old_sea;

    assert_eq!(resolve(reader, u32::MAX, Query::Point(end)), Ok(0));
    assert_eq!(resolve(reader, handle, Query::Destination), Ok(0));
    assert_eq!(resolve(reader, handle, Query::Point(start)), Ok(0));
    assert_eq!(resolve(reader, handle, Query::Point(end)), Ok(7));
    let Some(SavedPayload::Route(route)) = &reader.payloads[slot] else {
        unreachable!()
    };
    let paths = &planned.plan_state().subpaths;
    route.borrow_mut().prepare_start([0; 16]).0.subpaths = paths.clone();
    // This route's main ignore list includes 7. It takes effect with a path.
    assert_eq!(resolve(reader, handle, Query::Destination), Ok(42));
    assert_eq!(resolve(reader, handle, Query::Point(end)), Ok(42));
    assert_eq!(resolve(reader, handle, Query::Sim(end)), Ok(0));
    assert_eq!(
        near_end(reader, actor, start, paths, 0., planned, 0x100),
        Ok(true)
    );
    assert_eq!(
        near_end(reader, actor, end, paths, 0., planned, 0x100),
        Ok(false)
    );
    reader.payloads[slot] = previous;
    reader.world = previous_world;
}

#[test]
fn a_segment_without_finite_ends_is_a_recorded_refusal() {
    use crate::saved_native_reader::{NativeObjects, SavedNativeReader, TEST_WORLD};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let objects = NativeObjects::from_saved([]).unwrap();
    let world = SavedNativeReader::mount(objects, [], vec![], 59, vec![], Default::default(), None)
        .unwrap();
    let point = |x: f32, z: f32| {
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&x.to_le_bytes());
        bytes[4..].copy_from_slice(&z.to_le_bytes());
        bytes
    };
    for ends in [
        [point(0., f32::NAN), point(1., 1.)],
        [point(0., 0.), point(f32::INFINITY, 1.)],
    ] {
        assert_eq!(routing_blocker_check_2d(ends, 0, [0; 2], [0; 2], 0), 8);
    }
    let refused = world.unsupported_calls().unwrap();
    assert_eq!(refused.get("RouteManager_RoutingBlockerCheck2d"), Some(&2));
}
