use super::*;
use crate::saved_native_reader::{
    camera,
    component_queries::SavedComponents,
    route_animation::{use_test_events, Timeline},
    routes::follow::motion::Motion,
    SavedNativeReader, SavedPlacedLocation, TEST_WORLD,
};
use oh_world::native_objects::{NativeLocation, NativeObjectState};
use std::sync::Arc;

/// A steering Sim standing at `origin` in the test group.
pub(super) fn walker(guid: u64, origin: [f32; 3]) -> NativeObjectState {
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
    object
}

/// Mounts a Sim that walks along a route with synthetic clips.
fn walking(guid: u64, origin: [f32; 3]) -> anyhow::Result<SavedNativeReader> {
    let object = walker(guid, origin);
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
    let mount = SavedNativeReader::mount(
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
    Ok(mount)
}

#[test]
fn the_camera_switches_bodies_without_restarting_a_live_clip() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 213;
    let origin = [1000., 0., 0.];
    let _mount = walking(guid, origin)?;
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

#[test]
fn destroying_a_followed_script_route_detaches_its_follower() -> anyhow::Result<()> {
    use crate::saved_native_reader::{release_object, routes::create::create};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 214;
    let world = NativeObjects::from_saved([walker(guid, [1000., 0., 0.])])?;
    let routing = crate::saved_world_routing::routing_fixture(7, false);
    let _mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    let handle = create(guid, 0);
    assert_ne!(handle, 0);
    {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        let slot = r.object_handles[&handle];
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
        r.payloads[slot] = Some(route);
        r.routes.followers.insert(
            guid,
            Follower {
                slot,
                run: 1,
                motion: Motion::synthetic(3),
                segments: Segments::new(false, None),
                paths,
                index: 0,
                body: Body::Simple,
                animation: Timeline::test_animation(3),
                flags: 0,
                options: 0,
                stop: Default::default(),
            },
        );
    }
    // Managed Dispose can follow a queued stop before the next tick.
    assert!(crate::saved_native_reader::stop_route(handle, 2));
    release_object(handle, 0x25);
    assert!(runs().unwrap().is_empty());
    assert!(advance_routes(1, 1. / 30.));
    let unimplemented = READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .unimplemented
        .len();
    assert_eq!(unimplemented, 0);
    Ok(())
}

#[test]
fn a_failed_camera_test_keeps_the_current_body_and_the_tick() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 215;
    let origin = [1000., 0., 0.];
    let world = NativeObjects::from_saved([walker(guid, origin)])?;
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
        // No projection: the script view cannot be built.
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
    camera::set_position_and_target([1000., 0., -10.], origin);
    let advanced = runs().unwrap()[0].play(1, 0.125, &mut |_| Ok(())).is_ok();
    let (unimplemented, body, position) = {
        let readers = READERS.lock().unwrap();
        let r = readers.active.as_ref().unwrap();
        (
            r.unimplemented.keys().copied().collect::<Vec<_>>(),
            r.routes.followers.get(&guid).map(|f| f.body),
            transform(r, guid).map(|t| t.position),
        )
    };
    assert!(advanced);
    assert_eq!(unimplemented, Vec::<&str>::new());
    assert_eq!(body, Some(Body::Animated));
    assert!(position.is_ok_and(|p| p[2] > 0.));
    Ok(())
}

#[test]
fn a_follower_without_an_object_does_not_stop_the_other_routes() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        None,
    )?;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .routes
        .followers
        .insert(
            216,
            Follower {
                slot: 0,
                run: 1,
                motion: Motion::synthetic(3),
                segments: Segments::new(false, None),
                paths: Arc::from([]),
                index: 0,
                body: Body::Simple,
                animation: Timeline::test_animation(3),
                flags: 0,
                options: 0,
                stop: Default::default(),
            },
        );
    assert!(runs().unwrap().is_empty());
    assert!(advance_routes(1, 1. / 30.));
    let left = READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .routes
        .followers
        .len();
    assert_eq!(left, 0);
    Ok(())
}

const LOCOMOTION: &[u8] = br#"<LocomotionConfig><Defaults><Variant start="x_start" cycle="x_cycle" stop="x_stop" turn="x_turn" step="x_step"/><Variant direction="up" oneStep="x_step"/></Defaults></LocomotionConfig>"#;

/// Mount `guid` as a steering Sim with a saved 16 m route; returns its handle.
fn mount_sim(guid: u64, visible: bool) -> anyhow::Result<(SavedNativeReader, u32)> {
    let origin = [1000., 0., 0.];
    let world = NativeObjects::from_saved([walker(guid, origin)])?;
    let mount = SavedNativeReader::mount(
        world,
        [],
        vec![Some(bicycle_route(guid))],
        99,
        vec![],
        Default::default(),
        Some(crate::saved_world_routing::routing_fixture(7, false)),
    )?;
    if visible {
        let mut readers = READERS.lock().unwrap();
        readers
            .active
            .as_mut()
            .unwrap()
            .camera_visibility
            .test_view();
    }
    camera::set_position_and_target([1000., 0., -10.], origin);
    let handle = crate::saved_native_reader::load_object(mount.handle(), 0);
    Ok((mount, handle))
}

/// The started body, the stopping calls and the fallback counts.
fn begin_outcome(guid: u64) -> (Option<Body>, usize, Vec<(&'static str, u64)>) {
    let readers = READERS.lock().unwrap();
    let r = readers.active.as_ref().unwrap();
    let fallbacks = r
        .routes
        .fallbacks
        .borrow()
        .iter()
        .map(|(&k, &v)| (k, v))
        .collect();
    (
        r.routes.followers.get(&guid).map(|f| f.body),
        r.unimplemented.len(),
        fallbacks,
    )
}

#[test]
fn a_visible_sim_without_tracks_starts_with_the_simple_body() -> anyhow::Result<()> {
    use crate::saved_native_reader::{route_animation::use_test_table, start_route};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_test_table(Some(LOCOMOTION));
    let guid = 217;
    let (_mount, handle) = mount_sim(guid, true)?;
    // No animation component: the animated body cannot be set up.
    let started = start_route(handle, [0; 16], 0);
    use_test_table(None);
    assert!(started);
    assert_eq!(
        begin_outcome(guid),
        (Some(Body::Simple), 0, vec![("begin-animated", 1)])
    );
    Ok(())
}

#[test]
fn a_failed_camera_test_at_start_uses_the_simple_body() -> anyhow::Result<()> {
    use crate::saved_native_reader::{route_animation::use_test_table, start_route};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_test_table(Some(LOCOMOTION));
    let guid = 218;
    // No projection: the script view cannot be built.
    let (_mount, handle) = mount_sim(guid, false)?;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .camera_visibility
        .test_no_view();
    let started = start_route(handle, [0; 16], 0);
    use_test_table(None);
    assert!(started);
    assert_eq!(
        begin_outcome(guid),
        (Some(Body::Simple), 0, vec![("begin-camera", 1)])
    );
    Ok(())
}

#[test]
fn a_sim_entering_the_view_keeps_the_simple_body_when_tracks_are_missing() -> anyhow::Result<()> {
    use crate::saved_native_reader::route_animation::use_test_table;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_test_table(Some(LOCOMOTION));
    let guid = 219;
    let (_mount, _) = mount_sim(guid, true)?;
    {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        let paths = {
            let Some(SavedPayload::Route(payload)) = &r.payloads[0] else {
                unreachable!()
            };
            let mut payload = payload.borrow_mut();
            let (plan, _) = payload.prepare_start([0; 16]);
            plan.active = true;
            plan.following = Some(0);
            Arc::clone(&plan.subpaths)
        };
        let animation = Timeline::test_animation(0);
        let mut motion = Motion::new(Body::Simple, &animation, 0).unwrap();
        motion.setup(r, guid).unwrap();
        r.routes.followers.insert(
            guid,
            Follower {
                slot: 0,
                run: 1,
                motion,
                segments: Segments::new(false, None),
                paths,
                index: 0,
                body: Body::Simple,
                animation,
                flags: 0,
                options: 0,
                stop: Default::default(),
            },
        );
    }
    let played = runs().unwrap()[0].play(1, 0.125, &mut |_| Ok(())).is_ok();
    use_test_table(None);
    assert!(played);
    assert_eq!(
        begin_outcome(guid),
        (Some(Body::Simple), 0, vec![("visibility-show", 1)])
    );
    Ok(())
}

#[test]
fn destroying_an_object_forgets_its_follower_stairs_and_clock() -> anyhow::Result<()> {
    use crate::saved_native_reader::{destroy_saved, route_animation::use_test_table};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_test_table(Some(LOCOMOTION));
    let guid = 220;
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved([walker(guid, [1000., 0., 0.])])?,
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        None,
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        r.pending_adds_started = true;
        super::super::super::stairs::test_traverse(r, guid);
        r.routes.followers.insert(
            guid,
            Follower {
                slot: 0,
                run: 2,
                motion: Motion::synthetic(3),
                segments: Segments::new(false, None),
                paths: Arc::from([]),
                index: 0,
                body: Body::Simple,
                animation: Timeline::test_animation(3),
                flags: 0,
                options: 0,
                stop: Default::default(),
            },
        );
    }
    set_travel_interval(guid, 0.25);
    use_test_table(None);
    // Some(false): destroyed, with no managed proxy to remove.
    assert_eq!(destroy_saved(guid)?, Some(false));
    let left = {
        let readers = READERS.lock().unwrap();
        let routes = &readers.active.as_ref().unwrap().routes;
        [
            routes.followers.len(),
            routes.stairs.len(),
            routes.intervals.len(),
        ]
    };
    assert_eq!(left, [0; 3]);
    Ok(())
}

static ENDED: std::sync::Mutex<Vec<(u64, u8)>> = std::sync::Mutex::new(Vec::new());

extern "system" fn portal_ended(_: u64, actor: u64, success: u8) -> i32 {
    ENDED.lock().unwrap().push((actor, success));
    1
}

/// The callback is registered once per process, by whichever test is first.
fn hear_portals() {
    let _ = super::super::super::stairs::oh_stair_callback_v1(Some(portal_ended));
}

fn ended(guid: u64) -> Vec<u8> {
    let ended = ENDED.lock().unwrap();
    ended
        .iter()
        .filter(|(id, _)| *id == guid)
        .map(|&(_, success)| success)
        .collect()
}

/// The scripts leave the rotation of both ends at identity.
fn portal(direction: u32, from: [f32; 3], to: [f32; 3]) -> [u8; 80] {
    let mut data = [0; 80];
    data[8..12].copy_from_slice(&direction.to_le_bytes());
    for (i, value) in [0., 0., 0., 1., 0., 0., 0., 1.]
        .into_iter()
        .chain(from)
        .chain(to)
        .enumerate()
    {
        data[24 + i * 4..28 + i * 4].copy_from_slice(&f32::to_le_bytes(value));
    }
    data
}

#[test]
fn a_stair_pass_reports_a_refused_start_and_keeps_the_facing_of_the_flight() -> anyhow::Result<()> {
    use super::super::super::stairs::begin;
    use crate::saved_native_reader::{
        component_queries::SavedComponents, route_animation::use_test_table,
    };
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 231;
    let (from, to) = ([1000., 0., 0.], [1000.5, 1., 0.]);
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved([walker(guid, from)])?,
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        Some(crate::saved_world_routing::routing_fixture(7, false)),
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.camera_visibility.test_view();
    }
    camera::set_position_and_target([1000., 0., -10.], from);
    let sim = |present: bool| {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        if present {
            let key = oh_dbpf::Tgi {
                type_id: 0,
                group: 0,
                instance: 1,
            };
            r.components
                .insert(guid, SavedComponents::created_sim(key, true));
        } else {
            r.components.remove(&guid);
        }
    };
    let refusals = || {
        let readers = READERS.lock().unwrap();
        let calls = &readers.active.as_ref().unwrap().unimplemented;
        calls.get("RouteManager_BeginPortalRouting").copied()
    };
    let pose = || {
        let readers = READERS.lock().unwrap();
        let pose = transform(readers.active.as_ref().unwrap(), guid).unwrap();
        (pose.position, rotate_vector(pose.rotation, [0., 0., 1.]))
    };
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
    let mut anim = [0; 16];
    for (i, word) in [0_u32, 32, 4096, 0x100].into_iter().enumerate() {
        anim[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    hear_portals();
    sim(true);
    use_test_table(Some(LOCOMOTION));
    // Code 0 would leave the script waiting for the end of a pass.
    assert_eq!(begin(999, portal(1, from, to), anim), 1);
    assert_eq!(begin(guid, portal(1, from, [f32::NAN; 3]), anim), 1);
    assert_eq!(refusals(), Some(2));
    // The table has no flight down: the Sim is moved and the gap counted once.
    for _ in 0..2 {
        assert_eq!(begin(guid, portal(0, to, from), anim), 2);
        assert_eq!(pose(), (from, [0., 0., 1.]));
    }
    assert_eq!(refusals(), Some(3));
    // A pass that breaks off leaves the Sim where it began, facing the flight.
    assert_eq!(begin(guid, portal(1, from, to), anim), 0);
    sim(false);
    assert!(advance_with(1, 0.125, &mut |_| Ok(())));
    assert_eq!(ended(guid), [0]);
    assert!(near(pose().0, from) && near(pose().1, [1., 0., 0.]));
    // A finished one leaves it at the far end, still facing the same way.
    sim(true);
    assert_eq!(begin(guid, portal(1, from, to), anim), 0);
    for time in 2..20 {
        assert!(advance_with(time, 0.125, &mut |_| Ok(())));
    }
    use_test_table(None);
    assert_eq!(ended(guid), [0, 1]);
    assert!(near(pose().0, to) && near(pose().1, [1., 0., 0.]));
    assert_eq!(refusals(), Some(4));
    Ok(())
}

#[test]
fn a_stair_pass_that_cannot_be_stepped_ends_as_a_failed_portal() -> anyhow::Result<()> {
    use super::super::super::stairs;
    use crate::saved_native_reader::route_animation::use_test_table;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 230;
    // The Sim has no Animation component, so its first step is refused.
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved([walker(guid, [1000., 0., 0.])])?,
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        None,
    )?;
    use_test_table(Some(LOCOMOTION));
    stairs::test_traverse(READERS.lock().unwrap().active.as_mut().unwrap(), guid);
    use_test_table(None);
    hear_portals();
    for time in 1..=2 {
        assert!(advance_with(time, 0.125, &mut |_| Ok(())));
    }
    assert_eq!(ended(guid), [0]);
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    assert!(reader.routes.stairs.is_empty());
    assert_eq!(
        reader.unimplemented.get("RouteManager_BeginPortalRouting"),
        Some(&1)
    );
    Ok(())
}

#[test]
fn a_failing_follower_is_refused_once_and_the_others_still_move() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (moving, broken) = (216, 217);
    let origin = [1000., 0., 0.];
    let mut scripted = walker(moving, origin);
    scripted.managed_record = Some(1);
    let world = NativeObjects::from_saved([scripted, walker(broken, [1003., 0., 0.])])?;
    let route = bicycle_route(moving);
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
    // The broken follower names a payload slot that holds no route.
    let _mount = SavedNativeReader::mount(
        world,
        [],
        vec![Some(route), None],
        99,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        r.camera_visibility.test_view();
        for (guid, slot) in [(moving, 0), (broken, 1)] {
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
                    slot,
                    run: 1,
                    motion: Motion::synthetic(3),
                    segments: Segments::new(false, None),
                    paths: Arc::clone(&paths),
                    index: 0,
                    body: Body::Animated,
                    animation: Timeline::test_animation(3),
                    flags: 3,
                    options: 0,
                    stop: Default::default(),
                },
            );
        }
    }
    camera::set_position_and_target([1000., 0., -10.], origin);
    let position = || {
        let readers = READERS.lock().unwrap();
        transform(readers.active.as_ref().unwrap(), moving)
            .unwrap()
            .position
    };
    let start = position();
    let refusals = || {
        READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented["Route_AdvanceFollowingRoute"]
    };
    // A lost event is a transport failure and still stops the pass.
    assert!(!advance_with(1, 0.125, &mut |_| Err(Unsupported)));
    assert_eq!(refusals(), 3);
    assert_eq!(position(), start);
    assert!(advance_with(2, 0.125, &mut |_| Ok(())));
    let first = position();
    assert!(advance_with(3, 0.125, &mut |_| Ok(())));
    assert!(first[2] > start[2] && position()[2] > first[2]);
    // The refused follower stays queued and each of its two stages is refused once per run.
    assert_eq!(refusals(), 3);
    let broken_run = || {
        runs()
            .unwrap()
            .into_iter()
            .find(|run| run.guid == broken)
            .unwrap()
    };
    assert_eq!(
        broken_run().play(4, 0.125, &mut |_| Ok(())),
        Err(Failure::at("event"))
    );
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .routes
        .followers
        .get_mut(&broken)
        .unwrap()
        .run = 2;
    assert!(advance_with(5, 0.125, &mut |_| Ok(())));
    assert_eq!(refusals(), 5);
    // The step itself tells the scripts that the follower left its lot.
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        location_events::start(reader);
        reader.locations.insert(
            moving,
            SavedPlacedLocation {
                lot: 0x79,
                level: 0,
                room: Some(0),
            },
        );
        assert!(location_events::next(reader).is_some());
    }
    location_events::tests::listen();
    assert!(advance_with(6, 0.125, &mut |_| Ok(())));
    assert_eq!(location_events::tests::seen(), [(17, moving, 0)]);
    Ok(())
}

/// The synthetic clips send 1 at once, 2 after a quarter of a second and 3 at
/// their end.
#[test]
fn a_route_hears_the_script_events_of_its_gait() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _events = use_test_events(&[(1, 0.), (2, 0.25), (3, 0.75)]);
    let guid = 233;
    let origin = [1000., 0., 0.];
    let _mount = walking(guid, origin)?;
    camera::set_position_and_target([1000., 0., -10.], origin);
    set_travel_interval(guid, 0.01);
    let run = runs().unwrap()[0];
    let mut heard = Vec::new();
    for time in 1..=2 {
        let mut listen = |event: Event| {
            // A script may destroy the Sim or start another route here.
            assert!(READERS.try_lock().is_ok(), "the reader is locked");
            heard.push((time, event.kind, event.data[0]));
            Ok(())
        };
        run.play(time, 0.125, &mut listen).unwrap();
    }
    heard.retain(|&(_, kind, _)| matches!(kind, 4 | 19));
    let travel = |time| (time, 4, 0);
    // The clip has moved on before the route reports the distance.
    assert_eq!(heard, [(1, 19, 1), travel(1), (2, 19, 2), travel(2)]);
    Ok(())
}

#[test]
fn a_listener_that_ends_the_route_ends_its_events() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _events = use_test_events(&[(1, 0.), (2, 0.25), (3, 0.75)]);
    let guid = 234;
    let origin = [1000., 0., 0.];
    let _mount = walking(guid, origin)?;
    camera::set_position_and_target([1000., 0., -10.], origin);
    let run = runs().unwrap()[0];
    let mut heard = Vec::new();
    let mut listen = |event: Event| {
        if event.kind == 19 {
            crate::saved_native_reader::reset_steering(guid);
            heard.push(event.data[0]);
        }
        Ok(())
    };
    // One long frame reaches the first two events.
    run.play(1, 0.25, &mut listen).unwrap();
    assert_eq!(heard, [1]);
    Ok(())
}
