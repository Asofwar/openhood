use super::*;
use crate::saved_native_reader::{
    camera, component_queries::SavedComponents, route_animation::Timeline,
    routes::follow::motion::Motion, SavedNativeReader, TEST_WORLD,
};
use oh_world::native_objects::{NativeLocation, NativeObjectState};
use std::sync::Arc;

#[test]
fn the_camera_switches_bodies_without_restarting_a_live_clip() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 213;
    let origin = [1000., 0., 0.];
    let mut object = NativeObjectState {
        guid,
        group: 99,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(Default::default()),
        spatial: Default::default(),
        sacs: true,
        audio: false,
        lighting_dimmer: None,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: Some(NativeLocation {
            flags: 0,
            x: origin[0],
            z: origin[2],
            level: 0,
        }),
        transform: Some(NativeTransform {
            position: origin,
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
    };
    object.spatial.steering = true;
    object.spatial.steering_kind = 1;
    let world = NativeObjects::from_saved([object])?;
    let route = bicycle_route(guid);
    let SavedPayload::Route(payload) = &route else {
        unreachable!()
    };
    let paths = {
        let mut payload = payload.borrow_mut();
        let (plan, _) = payload.prepare_start([0; 16]);
        plan.active = true;
        plan.following = Some(0);
        Arc::clone(&plan.subpaths)
    };
    let routing = crate::saved_world_routing::routing_fixture(7, false);
    let _mount = SavedNativeReader::mount(
        world,
        [],
        vec![Some(route)],
        99,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        r.camera_visibility.test_view();
        r.components.insert(
            guid,
            SavedComponents::created_sim(
                oh_dbpf::Tgi {
                    type_id: 0,
                    group: 0,
                    instance: 1,
                },
                true,
            ),
        );
        r.routes.followers.insert(
            guid,
            Follower {
                slot: 0,
                run: 1,
                motion: Motion::synthetic(3),
                segments: Segments::new(false, None),
                paths,
                index: 0,
                body: Body::Animated,
                animation: Timeline::test_animation(3),
                flags: 3,
                options: 0,
                stop: Default::default(),
            },
        );
    }
    let mut frames = Vec::new();
    let run = runs().unwrap()[0];
    for (frame, eye) in [[1000., 0., -10.], [0., 0., -10.], [1000., 0., -10.]]
        .into_iter()
        .enumerate()
    {
        camera::set_position_and_target(eye, origin);
        run.play((frame + 1) as u64, 0.125, &mut |_| Ok(()))
            .unwrap();
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        r.components
            .get_mut(&guid)
            .unwrap()
            .animation_mut()
            .unwrap()
            .advance(0.125);
        let samples = r.components[&guid].samples().unwrap();
        let actor = &r.routes.followers[&guid];
        frames.push((actor.body, samples[0], transform(r, guid).unwrap().position));
    }
    let [(first, a, start), (second, b, hidden), (third, c, end)] = frames[..] else {
        unreachable!()
    };
    assert_eq!(
        [first, second, third],
        [Body::Animated, Body::Simple, Body::Animated]
    );
    assert_eq!(a.clip_instance, b.clip_instance);
    assert_eq!(b.clip_instance, c.clip_instance);
    assert_eq!([a.seconds, b.seconds, c.seconds], [0.125, 0.25, 0.375]);
    assert!(start[2] > 0. && hidden[2] > start[2] && end[2] > hidden[2]);

    // Reset is addressed by the owner GUID and does not stop the Route payload.
    use crate::saved_native_reader::reset_steering;
    set_travel_interval(guid, 0.25);
    reset_steering(0);
    reset_steering(guid + 1);
    assert_eq!(runs().unwrap()[0].id, run.id);
    reset_steering(guid);
    reset_steering(guid);
    assert!(runs().unwrap().is_empty());
    run.play(4, 0.125, &mut |_| panic!("detached run emitted an event"))
        .unwrap();
    let mut readers = READERS.lock().unwrap();
    let r = readers.active.as_mut().unwrap();
    assert_eq!(transform(r, guid).unwrap().position, end);
    assert_eq!(r.routes.intervals[&guid].interval, 0.25);
    let Some(SavedPayload::Route(payload)) = r.payloads[0].as_ref() else {
        unreachable!()
    };
    assert!(payload.borrow().is_active());
    let tracks = r
        .components
        .get_mut(&guid)
        .unwrap()
        .animation_mut()
        .unwrap();
    assert!(!tracks.owns_route(run.id));
    Ok(())
}
