//! What the scripts are told at the end of a run of a visible Sim.

use super::animated::walker;
use super::*;
use crate::route_event_bridge::tests::handle;
use crate::saved_native_reader::{
    component_queries::SavedComponents, route_animation::Timeline, routes::follow::motion::Motion,
    SavedNativeReader, TEST_WORLD,
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, MutexGuard},
};

const SIM: u64 = 213;
const STEP: f32 = 0.125;

struct Scene {
    _mount: SavedNativeReader,
    _guard: MutexGuard<'static, ()>,
}

/// A visible Sim at `x` on a straight path of `length` metres along Z.
fn scene(length: f32, x: f32) -> Scene {
    // The camera and obstruction queries need a mounted package. They belong
    // to the Sim kind alone, while the body is chosen below.
    scene_of(length, x, 0)
}

/// A walk whose destination cannot be tested: without a package the
/// obstruction check of the last metres cannot give an answer.
fn untested_destination() -> Scene {
    scene_of(4., 1000., 1)
}

/// A walk under way whose next step cannot be played: the Sim has lost its
/// animation tracks.
fn undecidable() -> Scene {
    let scene = scene(4., 1000.);
    for frame in 1..=12 {
        assert!(advance_with(frame, STEP, &mut |_| Ok(())));
    }
    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().components.remove(&SIM);
    scene
}

fn scene_of(length: f32, x: f32, steering_kind: u32) -> Scene {
    let guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut route = saved_routes::tests::fixture(None);
    saved_routes::tests::assign_follower(&mut route, SIM);
    let plan = route.prepare_start([0; 16]).0;
    plan.subpaths = Arc::from([RoutingPath {
        nodes: vec![PathNode {
            point: [1000., 0., 0., 1000.],
            direction: [0., 0., 1., 0.],
            length,
            flags: 8,
            ..Default::default()
        }],
        length,
        ..Default::default()
    }]);
    plan.end = Some(RouteEnd {
        position: [1000., 0., length],
        forward: None,
    });
    plan.active = true;
    plan.following = Some(0);
    let paths = Arc::clone(&plan.subpaths);
    let mut sim = walker(SIM, [x, 0., 0.]);
    sim.spatial.steering_kind = steering_kind;
    let mount = SavedNativeReader::mount(
        NativeObjects::from_saved([sim]).unwrap(),
        [],
        vec![Some(SavedPayload::Route(Box::new(route).into()))],
        99,
        vec![],
        Default::default(),
        Some(crate::saved_world_routing::routing_fixture(7, false)),
    )
    .unwrap();
    let mut readers = READERS.lock().unwrap();
    let r = readers.active.as_mut().unwrap();
    r.components.insert(
        SIM,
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
        SIM,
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
    drop(readers);
    Scene {
        _mount: mount,
        _guard: guard,
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        handle(None);
    }
}

fn actor<T>(edit: impl FnOnce(&mut Follower) -> T) -> T {
    let mut readers = READERS.lock().unwrap();
    let r = readers.active.as_mut().unwrap();
    edit(r.routes.followers.get_mut(&SIM).unwrap())
}

/// Record the questions and give each the same answer.
fn listen(allowed: bool, mut then: impl FnMut() + 'static) -> Rc<RefCell<Vec<Question>>> {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&asked);
    handle(Some(Box::new(move |question| {
        // A handler may use the reader at once.
        assert!(READERS.try_lock().is_ok());
        log.borrow_mut().push(question.clone());
        then();
        allowed
    })));
    asked
}

/// Play frames until the follower is gone and return every event's kind and
/// first data word.
fn finish(mut each: impl FnMut(u64, &Event)) -> Vec<(u16, u32)> {
    let mut seen = Vec::new();
    for frame in 1..200 {
        let Some(&run) = runs().unwrap().first() else {
            return seen;
        };
        run.play(frame, STEP, &mut |event| {
            seen.push((event.kind, event.data[0]));
            each(frame, &event);
            Ok(())
        })
        .unwrap();
    }
    panic!("the follower never finished: {seen:?}");
}

/// Kind 6 has no sender in the original engine, and a stop reason 1 belongs
/// to a refused turn or to a step that cannot be made.
fn assert_no_failure(seen: &[(u16, u32)]) {
    assert!(
        seen.iter()
            .all(|&(kind, data)| kind != 6 && (kind, data) != (3, 1)),
        "{seen:?}"
    );
}

#[test]
fn an_undisturbed_route_ends_with_an_arrival_and_no_failure() {
    let _scene = scene(3., 1000.);
    let asked = listen(false, || ());
    let seen = finish(|_, _| ());
    assert_no_failure(&seen);
    assert_eq!(seen, [(15, u32::MAX), (3, 6), (5, 0)]);
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_cancelled_route_reports_the_stop_alone() {
    let _scene = scene(6., 1000.);
    let asked = listen(false, || ());
    // The request arrives between two frames, as a script would send it.
    let run = runs().unwrap()[0];
    run.play(1, STEP, &mut |_| Ok(())).unwrap();
    actor(|a| assert!(a.request().is_some()));
    actor(|a| a.stop.mode = Some(0));
    let seen = finish(|_, _| ());
    assert_no_failure(&seen);
    assert_eq!(seen, [(3, 2)]);
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_route_replaced_from_a_callback_reports_nothing_more_of_the_old_run() {
    let _scene = scene(3., 1000.);
    let mut after = Vec::new();
    let run = runs().unwrap()[0];
    run.play(1, STEP, &mut |event| {
        after.push((event.kind, event.data[0]));
        actor(|a| a.run = 2);
        Ok(())
    })
    .unwrap();
    assert_eq!(after, [(15, u32::MAX)]);
    let seen = finish(|_, _| ());
    assert_no_failure(&seen);
    assert_eq!(seen.last(), Some(&(5, 0)));
}

#[test]
fn a_sim_left_beside_its_path_is_reported_once_before_the_stop() {
    let _scene = scene(0.5, 1002.);
    let asked = listen(true, || ());
    let seen = finish(|_, event| {
        if event.kind == 3 {
            assert_eq!(event.position[0], 1000., "the end is still taken");
        }
    });
    assert_eq!(*asked.borrow(), [Question::OffPath { follower: SIM }]);
    assert_no_failure(&seen);
    assert_eq!(seen, [(15, u32::MAX), (3, 6), (5, 0)]);
}

#[test]
fn a_sim_that_does_not_handle_obstructions_takes_the_long_step() {
    use oh_world::native_objects::vehicle::VehicleRouteUpdate;
    let _scene = scene(0.5, 1002.);
    let asked = listen(true, || ());
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .world
        .update_vehicle_route(SIM, VehicleRouteUpdate::HandleObstructions(false));
    let seen = finish(|_, _| ());
    assert!(asked.borrow().is_empty());
    assert_eq!(seen.last(), Some(&(5, 0)));
}

#[test]
fn a_route_stopped_or_replaced_by_the_off_path_handler_does_not_arrive() {
    let _scene = scene(0.5, 1002.);
    let asked = listen(true, || actor(|a| a.stop.mode = Some(0)));
    let seen = finish(|_, _| ());
    assert_eq!(asked.borrow().len(), 1);
    assert_eq!(seen, [(15, u32::MAX), (3, 2)]);
    drop(_scene);

    let _scene = scene(0.5, 1002.);
    let asked = listen(true, || actor(|a| a.run += 1));
    let run = runs().unwrap()[0];
    let mut seen = Vec::new();
    run.play(1, STEP, &mut |event| {
        seen.push(event.kind);
        Ok(())
    })
    .unwrap();
    assert_eq!((seen, asked.borrow().len()), (vec![15], 1));
}

#[test]
fn a_sim_destroyed_by_the_handler_reports_nothing_more() {
    let destroy = || {
        let destroyed = crate::saved_native_reader::destroy_saved(SIM).unwrap();
        assert!(destroyed.is_some());
    };
    for beside in [true, false] {
        let _scene = scene(0.5, if beside { 1002. } else { 1000. });
        if !beside {
            horse(false);
        }
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .pending_adds_started = true;
        let asked = listen(false, destroy);
        assert_eq!(finish(|_, _| ()), [(15, u32::MAX)], "beside={beside}");
        let asked = asked.borrow();
        assert_eq!(asked.len(), 1);
        assert_eq!(matches!(asked[0], Question::OffPath { .. }), beside);
    }
}

/// Turn the walker into a horse whose path prescribes a quarter turn.
fn horse(quarter: bool) -> [f32; 4] {
    let side = std::f32::consts::FRAC_1_SQRT_2;
    let rotation = if quarter {
        [0., side, 0., side]
    } else {
        [0.; 4]
    };
    actor(|a| {
        a.motion.set_species(0x200);
        let mut paths = a.paths.to_vec();
        paths[0].rotation = rotation;
        a.paths = paths.into();
    });
    let mut readers = READERS.lock().unwrap();
    let r = readers.active.as_mut().unwrap();
    let Some(SavedPayload::Route(route)) = r.payloads[0].as_mut() else {
        unreachable!()
    };
    let paths = Arc::clone(&r.routes.followers[&SIM].paths);
    route.get_mut().prepare_start([0; 16]).0.subpaths = paths;
    rotation
}

fn turned() -> f32 {
    let readers = READERS.lock().unwrap();
    let pose = transform(readers.active.as_ref().unwrap(), SIM).unwrap();
    pose.rotation[1].abs()
}

/// The turn clip of the fixture carries the horse to the very limit of one
/// step, so whether it is also asked about that is left to the rounding.
fn turns(asked: &[Question]) -> usize {
    asked
        .iter()
        .filter(|question| matches!(question, Question::Turn { .. }))
        .count()
}

#[test]
fn a_refused_final_turn_fails_the_route_and_leaves_the_horse_as_it_stands() {
    let _scene = scene(3., 1000.);
    let rotation = horse(true);
    let asked = listen(false, || ());
    let seen = finish(|_, _| ());
    assert_eq!(seen, [(15, u32::MAX), (3, 1), (5, 0)]);
    assert_eq!(
        *asked.borrow(),
        [Question::Turn {
            follower: SIM,
            target: 0,
            position: [1000., 0., 3.],
            rotation,
            ignored: [vec![7], vec![23]],
            whole: false,
        }]
    );
    assert!(turned() < 1e-3);
}

#[test]
fn a_refusal_that_rests_on_an_unsupported_native_call_does_not_fail_the_route() {
    let _scene = scene(3., 1000.);
    horse(true);
    let asked = listen(false, || {
        crate::saved_native_reader::record_unimplemented("World_TestObjectPlacementPQEI");
    });
    let seen = finish(|_, _| ());
    assert_no_failure(&seen);
    assert_eq!(seen.last(), Some(&(5, 0)));
    assert_eq!(turns(&asked.borrow()), 1);
}

#[test]
fn a_permitted_final_turn_is_played_and_the_route_succeeds() {
    let _scene = scene(3., 1000.);
    horse(true);
    let asked = listen(true, || ());
    let seen = finish(|_, _| ());
    assert_no_failure(&seen);
    assert_eq!(seen, [(15, u32::MAX), (3, 6), (5, 0)]);
    assert_eq!(turns(&asked.borrow()), 1);
    assert!((turned() - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
}

#[test]
fn a_step_without_a_final_orientation_is_tested_with_the_whole_body() {
    let _scene = scene(0.5, 1000.);
    horse(false);
    let asked = listen(false, || ());
    let seen = finish(|_, _| ());
    assert_eq!(seen, [(15, u32::MAX), (3, 1), (5, 0)]);
    let asked = asked.borrow();
    let [Question::Turn {
        position,
        rotation,
        whole: true,
        ..
    }] = asked[..]
    else {
        panic!("{asked:?}")
    };
    assert_eq!((position, rotation), ([1000., 0., 0.5], [0., 0., 0., 1.]));
}

#[test]
fn a_stop_requested_while_the_turn_is_refused_stays_a_cancellation() {
    let _scene = scene(3., 1000.);
    horse(true);
    let asked = listen(false, || actor(|a| a.stop.mode = Some(0)));
    let seen = finish(|_, _| ());
    assert_eq!(seen, [(15, u32::MAX), (3, 2)]);
    assert_eq!(asked.borrow().len(), 1);
}

/// Advance the frames as the game does until no follower is left or the
/// limit is reached. Return the events and whether the last frame passed.
fn dispatch(frames: u64, mut each: impl FnMut(&Event)) -> (Vec<(u16, u32)>, bool) {
    let mut seen = Vec::new();
    for frame in 1..=frames {
        let passed = advance_with(frame, STEP, &mut |event| {
            seen.push((event.kind, event.data[0]));
            each(&event);
            Ok(())
        });
        if !passed || runs().unwrap().is_empty() {
            return (seen, passed);
        }
    }
    (seen, true)
}

fn refusals() -> usize {
    let readers = READERS.lock().unwrap();
    let calls = &readers.active.as_ref().unwrap().unimplemented;
    calls
        .get("Route_AdvanceFollowingRoute")
        .copied()
        .unwrap_or(0)
}

/// Whoever stands there may leave in the next frame, and the check only
/// tells the scripts about them.
#[test]
fn a_destination_that_cannot_be_tested_does_not_end_the_walk() {
    let _scene = untested_destination();
    let (seen, passed) = dispatch(200, |_| ());
    assert_eq!(seen, [(15, u32::MAX), (15, 0), (3, 3), (5, 0)]);
    assert!(passed);
    assert_eq!(refusals(), 1);
}

#[test]
fn a_step_that_cannot_be_decided_fails_the_route_where_the_sim_stands() {
    let _scene = undecidable();
    let (seen, passed) = dispatch(200, |_| ());
    assert_eq!(seen, [(3, 1), (5, 0)]);
    assert!(passed);
    assert!(runs().unwrap().is_empty());
    assert_eq!(refusals(), 1);
    let readers = READERS.lock().unwrap();
    let z = transform(readers.active.as_ref().unwrap(), SIM)
        .unwrap()
        .position[2];
    assert!(z > 1. && z < 3.9, "{z}");
}

#[test]
fn a_cancelled_route_whose_step_cannot_be_decided_stays_a_cancellation() {
    let _scene = undecidable();
    actor(|a| a.stop.mode = Some(0));
    let mut seen = Vec::new();
    let given_up = runs().unwrap()[0].give_up(&mut |event| {
        seen.push((event.kind, event.data[0]));
        Ok(())
    });
    assert!(given_up.is_ok());
    assert_eq!(seen, [(3, 2)]);
    assert!(runs().unwrap().is_empty());
}

#[test]
fn a_route_begun_by_the_failure_handler_keeps_its_own_run() {
    let _scene = undecidable();
    let mut events = Vec::new();
    for frame in 1..200 {
        assert!(advance_with(frame, STEP, &mut |event| {
            events.push((event.kind, event.data[0]));
            if event.kind == 3 {
                actor(|a| a.run = 2);
            }
            Ok(())
        }));
        if events.last() == Some(&(3, 1)) {
            break;
        }
    }
    assert_eq!(events, [(3, 1)]);
    assert_eq!(runs().unwrap()[0].id, 2);
}

#[test]
fn a_failure_that_cannot_be_delivered_stops_the_pass() {
    let _scene = undecidable();
    let mut lost = false;
    for frame in 1..200 {
        let passed = advance_with(frame, STEP, &mut |event| {
            lost = event.kind == 3;
            if lost {
                Err(Unsupported)
            } else {
                Ok(())
            }
        });
        assert_eq!(passed, !lost);
        if lost {
            return;
        }
    }
    panic!("the failure was never sent");
}
