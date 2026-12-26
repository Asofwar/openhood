use super::*;
use crate::route_search::planner::path::PathNode;
use crate::saved_routes::{self, SavedRoute};
use oh_world::native_objects::NativeObjects;

fn active(reader: &Reader, slot: usize) -> bool {
    let Some(SavedPayload::Route(route)) = &reader.payloads[slot] else {
        panic!("route slot")
    };
    route.borrow().is_active()
}

/// Continue the end-to-end mounted plan with a bicycle on the same path.
/// The reader guard is already held. The two handles share one payload.
pub(in crate::saved_native_reader::routes) fn mounted(
    reader: &mut Reader,
    handle: u32,
    guid: u64,
    mut route: SavedRoute,
) {
    let object = reader.world.handle_for_guid(guid).unwrap();
    let mut bike = reader.world.get(object).unwrap().clone();
    let slot = reader.object_handles[&handle];
    let alias = *reader
        .object_handles
        .iter()
        .find(|&(&h, &s)| h != handle && s == slot)
        .unwrap()
        .0;
    saved_routes::tests::assign_follower(&mut route, guid);
    let previous_route = reader.payloads[slot].replace(SavedPayload::Route(Box::new(route).into()));
    let mut spec = [0; 16];
    spec[0] = 3;
    assert_eq!(start(reader, u32::MAX, spec, 0), Ok(false));
    assert_eq!(start(reader, handle, spec, 0), Ok(false));
    assert!(!active(reader, slot));
    assert!(!stop(reader, handle, 2));

    bike.spatial.steering = true;
    bike.spatial.steering_kind = 3;
    let previous_world = std::mem::replace(
        &mut reader.world,
        NativeObjects::from_saved([bike]).unwrap(),
    );
    assert_eq!(start(reader, handle, spec, 4), Ok(true));
    assert!(active(reader, slot));
    assert!(stop(reader, alias, 2));
    assert!(stop(reader, handle, 0));
    assert!(stop(reader, alias, 1));
    super::super::obstruction::tests::moving(reader, guid);
    let before = &reader.routes.followers[&guid];
    let run = before.run;
    let distance = before.motion.distance();
    let old_paths = Arc::clone(&before.paths);
    let mut changed = spec;
    changed[0] = 17;
    let companion = RouteMember {
        guid: 0,
        spec: [8, 0, 0, 0],
    };
    update_members(reader, alias, changed, vec![companion]).unwrap();
    assert_eq!(
        reader
            .world
            .vehicle_route_settings(guid)
            .unwrap()
            .group
            .members,
        [companion]
    );
    update_spec(reader, alias, changed).unwrap();
    assert!(reader
        .world
        .vehicle_route_settings(guid)
        .unwrap()
        .group
        .members
        .is_empty());
    let after = &reader.routes.followers[&guid];
    assert_eq!(after.run, run);
    assert_eq!(after.motion.distance(), distance);
    assert!(Arc::ptr_eq(&old_paths, &after.paths));
    assert_eq!(after.animation.spec()[0], 17);
    assert_eq!(
        reader
            .world
            .vehicle_route_settings(guid)
            .unwrap()
            .animation_spec[0],
        17
    );
    let follower = &reader.routes.followers[&guid];
    assert_eq!(follower.body, Body::Bicycle);
    let settings = reader.world.vehicle_route_settings(guid).unwrap();
    assert_eq!(follower.animation.speed, settings.speed);
    assert_eq!(follower.animation.acceleration, settings.acceleration);
    assert_eq!(follower.flags, 4);
    assert_eq!(follower.stop.mode, Some(0));
    assert_eq!(follower.index, 0);
    assert_eq!(
        follower.paths[follower.index].end_point(),
        Some([4., 1., 1.])
    );
    assert!(active(reader, slot));

    // Assign a path with an interior corner to the next controller.
    let Some(SavedPayload::Route(current)) = &mut reader.payloads[slot] else {
        unreachable!()
    };
    let (plan, _) = current.get_mut().prepare_start(spec);
    let mut path = segment();
    path.nodes.push(PathNode {
        point: [1., 0., 0., 1.],
        start_distance: 2.,
        ..Default::default()
    });
    plan.subpaths = Arc::from([path]);
    plan.end = Some(RouteEnd {
        position: [1., 0., 0.],
        forward: None,
    });

    // A new start consumes no pending stop from the replaced body.
    assert_eq!(start(reader, alias, [0; 16], 0), Ok(true));
    assert_eq!(reader.routes.followers[&guid].stop.mode, None);
    assert_eq!(reader.routes.followers[&guid].flags, 0);
    assert_eq!(segment_before(reader, handle, None, 1., false), 0);
    assert_eq!(segment_before(reader, handle, None, 1., true), 1);
    assert_eq!(reader.routes.followers[&guid].paths[0].nodes[1].segment, 1);
    // Replanning can clear the caller's points while Steering still owns
    // its path. A stop still reaches that body through the follower GUID.
    let Some(SavedPayload::Route(current)) = &mut reader.payloads[slot] else {
        unreachable!()
    };
    let (plan, _) = current.get_mut().prepare_start(spec);
    plan.subpaths = Arc::default();
    plan.following = None;
    plan.end = None;
    assert_eq!(segment_before(reader, alias, None, 1., true), 0);
    assert_eq!(reader.routes.followers[&guid].paths[0].nodes[1].segment, 1);
    assert_eq!(start(reader, alias, spec, 0), Ok(false));
    assert!(stop(reader, handle, -1));
    assert_eq!(reader.routes.followers[&guid].stop.mode, Some(-1));
    reader.world = previous_world;
    assert!(!stop(reader, alias, 2));
    assert!(!active(reader, slot));
    assert!(!reader.routes.followers.contains_key(&guid));
    reader.payloads[slot] = previous_route;
}

fn segment() -> RoutingPath {
    RoutingPath {
        nodes: vec![
            PathNode {
                point: [0., 0., -1., 0.],
                direction: [0., 0., 1., 0.],
                length: 1.,
                ..PathNode::default()
            },
            PathNode {
                point: [0.; 4],
                direction: [1., 0., 0., 1.],
                length: 1.,
                start_distance: 1.,
                ..PathNode::default()
            },
        ],
        length: 2.,
        ..RoutingPath::default()
    }
}

#[test]
fn aligns_the_terminal_segment_and_leaves_a_coincident_endpoint_untouched() {
    let end = RouteEnd {
        position: [0., 3., 4.],
        forward: Some([0., 0., 1.]),
    };
    let mut path = segment();
    align_end(&mut path, end, |_| unreachable!()).unwrap();
    assert!((path.length - 6.).abs() < EPSILON);
    assert_eq!(path.nodes[1].start_distance, 1.);
    assert_eq!(path.rotation, [0., 0., 0., 1.]);
    assert!(close(path.end_point().unwrap(), end.position));
    let mut preserved = path.clone();
    preserved.rotation = [0.; 4];
    for position in [[0.; 3], [0., 3., 4. + EPSILON / 2.]] {
        align_end(
            &mut path,
            RouteEnd {
                position,
                forward: None,
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(path, preserved);
    }
}

#[test]
fn surface_paths_recover_the_floor_or_propagate_a_missing_surface() {
    let mut path = segment();
    path.hash = 0xE99B_65D5;
    let end = RouteEnd {
        position: [0., -1., 4.],
        forward: None,
    };
    let prior = path.clone();
    assert_eq!(
        align_end(&mut path, end, |_| Err(Unsupported)),
        Err(Unsupported)
    );
    assert_eq!(path, prior);
    align_end(&mut path, end, |xz| {
        assert_eq!(xz, [0., 4.]);
        Ok(3.)
    })
    .unwrap();
    assert!((path.length - 6.).abs() < EPSILON);
    assert!(close(path.end_point().unwrap(), [0., 3., 4.]));
}

#[test]
fn camera_visibility_only_changes_the_sim_body() {
    assert_eq!(Body::select(1, false), Body::Simple);
    assert_eq!(Body::select(1, true), Body::Animated);
    for (kind, expected) in [
        (0, Body::Simple),
        (2, Body::Car),
        (3, Body::Bicycle),
        (4, Body::Paddleboat),
        (5, Body::Rail),
    ] {
        assert_eq!(Body::select(kind, true), expected);
        assert_eq!(Body::select(kind, false), expected);
    }
}

/// Stage a catalog vehicle from its OBJK and hand it a one-subpath route,
/// as a vehicle action does after the walking subpath of a trip.
fn hand_route_to_catalog_vehicle(objk: &[u8], catalog: oh_dbpf::Tgi) -> anyhow::Result<(u32, u64)> {
    use super::super::super::{add_object_to_managers, stage_catalog_object, with_route};
    let (model, _, animation) = crate::object_factory::catalog_parts(objk, false, false, None)?;
    let car = stage_catalog_object(catalog, model, animation)?.guid;
    assert_eq!(
        add_object_to_managers(car, 59, [0., 0., -1.], [0., 0., 1.]),
        1
    );
    let handle = super::super::create::create(0x10003, 0);
    with_route(handle, |route| {
        route.set_follower(car);
        let plan = route.prepare_start([0; 16]).0;
        plan.subpaths = Arc::from([segment()]);
        plan.end = Some(RouteEnd {
            position: [1., 0., 0.],
            forward: None,
        });
    })
    .ok_or_else(|| anyhow::anyhow!("route handle"))?;
    Ok((handle, car))
}

fn mount_empty() -> anyhow::Result<super::super::super::SavedNativeReader> {
    super::super::super::SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        59,
        vec![],
        Default::default(),
        None,
    )
}

/// A walk-or-drive route hands its vehicle subpath to a car the script has
/// just created. Its catalog Steering component must pass the start check.
#[test]
fn a_created_car_has_the_steering_type_of_its_catalog_component() -> anyhow::Result<()> {
    let _guard = super::super::super::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount_empty()?;
    // No installation has this car, so nothing resolves its rig.
    let catalog = oh_dbpf::Tgi {
        type_id: oh_formats::types::OBJD,
        group: u32::MAX,
        instance: 0xAA2,
    };
    let objk = crate::object_factory::tests::steering_objk(Some("Car"));
    let (handle, car) = hand_route_to_catalog_vehicle(&objk, catalog)?;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let object = reader.world.get(reader.world.handle_for_guid(car).unwrap());
    let spatial = &object.unwrap().spatial;
    assert!(spatial.steering);
    assert_eq!(spatial.steering_kind, 2);
    assert!(reader.world.vehicle_route_settings(car).is_some());
    // The start passes every precondition, including Steering. Without its
    // catalog entry the vehicle body cannot resolve its rig and reports
    // the gap; the ignored installed test below covers the started body.
    assert_eq!(launch(reader, handle, [0; 16], 0), Err(Unsupported));
    Ok(())
}

/// The original taxi from the installed catalog follows the vehicle subpath.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with the base game catalog"]
fn installed_taxi_follows_a_route_handed_to_it() -> anyhow::Result<()> {
    assert_eq!(start_installed(0, 0xAA2)?, Body::Car);
    Ok(())
}

/// Both paddle boats of the expansion start with their own body.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with EP10"]
fn installed_paddle_boats_follow_a_route_handed_to_them() -> anyhow::Result<()> {
    for instance in [0x98_B28A, 0x98_B46D] {
        assert_eq!(start_installed(0x9000_0000, instance)?, Body::Paddleboat);
    }
    Ok(())
}

/// Creates the vehicle of an installed catalog entry, starts its route and
/// returns the body that follows it.
fn start_installed(group: u32, instance: u64) -> anyhow::Result<Body> {
    use anyhow::Context;
    let _guard = super::super::super::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount_empty()?;
    let catalog = oh_dbpf::Tgi {
        type_id: oh_formats::types::OBJD,
        group,
        instance,
    };
    let definition =
        crate::object_factory::saved_or_catalog(catalog)?.context("missing vehicle definition")?;
    let link = oh_formats::objd::parse(&definition)?
        .model_link
        .context("missing vehicle object key")?;
    let objk = crate::object_factory::saved_or_catalog(link)?.context("missing vehicle OBJK")?;
    let (handle, car) = hand_route_to_catalog_vehicle(&objk, catalog)?;
    assert!(start_route(handle, [0; 16], 0));
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    Ok(reader.routes.followers[&car].body)
}
