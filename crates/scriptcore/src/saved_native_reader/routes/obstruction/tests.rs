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
        body.transform = Some(NativeTransform {
            position,
            rotation: [0., 0., 0., 1.],
            parent: None,
        });
        body
    };
    let scene =
        NativeObjects::from_saved([body(actor, start), body(42, end), body(7, end)]).unwrap();
    let previous_world = std::mem::replace(&mut reader.world, scene);
    let slot = reader.object_handles[&handle];
    let mut subject = fixture(None);
    crate::saved_routes::tests::assign_follower(&mut subject, actor);
    let previous = reader.payloads[slot].replace(SavedPayload::Route(Box::new(subject).into()));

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
