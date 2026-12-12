use super::*;

fn actor(guid: u64, parent: Option<u64>) -> NativeObjectState {
    let mut state = object(guid, parent);
    state.spatial.steering = parent.is_none();
    if let Some(parent) = &mut state.transform.as_mut().unwrap().parent {
        parent.flags = [1, 0];
    }
    state.location = Some(NativeLocation {
        flags: 0x11,
        x: 1.,
        z: 3.,
        level: 0,
    });
    state
}

fn locate(object: &NativeObjectState, [x, _, z]: [f32; 3]) -> Option<(u64, NativeLocation)> {
    Some((
        20,
        NativeLocation {
            x,
            z,
            level: 1,
            ..object.location?
        },
    ))
}

fn slot() -> Affine {
    [[1., 0., 0., 2.], [0., 1., 0., 0.], [0., 0., 1., 1.]]
}

#[test]
fn detached_rider_keeps_its_children_when_the_vehicle_moves_again() -> Result<()> {
    let mut objects = NativeObjects::from_saved_with_slots(
        [actor(1, None), actor(2, Some(1)), actor(3, Some(2))],
        [((1, 4), slot()), ((2, 4), slot())],
    )?;
    let mut pose = objects.saved_world_transform(2).unwrap();
    pose.position = [20., 3., 8.];
    pose.parent = None;
    objects.replace_saved_transform(2, pose, pose).unwrap();
    let rider = objects.world_pose(2);
    let child = objects.world_pose(3);
    let location = objects
        .get(objects.handle_for_guid(2).unwrap())
        .unwrap()
        .location;
    assert_eq!(
        objects.set_route_pose(1, [4., 9., 15.], [0., 0., 0., 1.], locate),
        Some(true)
    );
    assert_eq!(objects.world_pose(2), rider);
    assert_eq!(objects.world_pose(3), child);
    assert_eq!(
        objects
            .get(objects.handle_for_guid(2).unwrap())
            .unwrap()
            .location,
        location
    );
    Ok(())
}

#[test]
fn saved_rider_and_attached_children_move_once_in_their_parent_frame() -> Result<()> {
    let mut objects = NativeObjects::from_saved_with_slots(
        [
            actor(3, Some(2)),
            actor(1, None),
            actor(2, Some(1)),
            actor(4, None),
        ],
        [((1, 4), slot()), ((2, 4), slot())],
    )?;
    let old = objects.world_pose(4);
    let local = objects
        .get(objects.handle_for_guid(2).unwrap())
        .unwrap()
        .transform;
    let revision = objects.revision();
    assert_eq!(
        objects.set_route_pose(1, [10., 1., 20.], [0., 1., 0., 0.], locate),
        Some(true)
    );
    assert_eq!(objects.revision(), revision + 1);
    for (guid, position) in [(1, [10., 1., 20.]), (2, [7., 3., 16.]), (3, [4., 5., 12.])] {
        let state = objects.get(objects.handle_for_guid(guid).unwrap()).unwrap();
        assert_eq!(
            objects.saved_world_transform(guid).unwrap().position,
            position
        );
        assert_eq!(objects.world_pose(guid).unwrap().position, position);
        assert_eq!(state.group, 20);
        assert_eq!(
            state.location,
            Some(NativeLocation {
                x: position[0],
                z: position[2],
                level: 1,
                flags: 0x11
            })
        );
    }
    assert_eq!(
        objects
            .get(objects.handle_for_guid(2).unwrap())
            .unwrap()
            .transform,
        local
    );
    assert_eq!(objects.world_pose(4), old);
    Ok(())
}

#[test]
fn missing_child_location_rejects_the_whole_change() -> Result<()> {
    let mut objects = NativeObjects::from_saved_with_slots(
        [actor(1, None), actor(2, Some(1))],
        [((1, 4), slot())],
    )?;
    let before = (
        objects.world_pose(1),
        objects.world_pose(2),
        objects.revision(),
    );
    let turn = [0., 1., 0., 0.];
    assert_eq!(
        objects.set_route_pose(1, [0.; 3], turn, |object, pos| {
            (object.guid == 1).then(|| locate(object, pos)).flatten()
        }),
        None
    );
    assert_eq!(objects.set_route_pose(2, [0.; 3], turn, locate), None);
    assert_eq!(objects.set_route_pose(1, [f32::NAN; 3], turn, locate), None);
    assert_eq!(
        (
            objects.world_pose(1),
            objects.world_pose(2),
            objects.revision()
        ),
        before
    );
    Ok(())
}

#[test]
fn route_pose_compares_each_axis_including_the_quaternion_sign() -> Result<()> {
    let mut objects = NativeObjects::from_saved([])?;
    objects.insert_dynamic(actor(1, None))?;
    let epsilon = 1. / 65536.;
    let revision = objects.revision();
    assert_eq!(
        objects.set_route_pose(
            1,
            [1. + epsilon, 2., 3.],
            [epsilon, epsilon, 0., 1.],
            |_, _| unreachable!()
        ),
        Some(false)
    );
    assert_eq!(objects.revision(), revision);
    assert_eq!(
        objects.set_route_pose(1, [1., 2., 3.], [0., 0., 0., -1.], locate),
        Some(true)
    );
    assert_eq!(objects.revision(), revision + 1);
    Ok(())
}
