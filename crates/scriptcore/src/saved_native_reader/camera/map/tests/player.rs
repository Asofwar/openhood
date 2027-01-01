//! The view that the player moved in the window and the commands after it.
use super::*;
use crate::saved_camera::SavedCameraView;
use camera::tests::{object, publish};

const YAW_RIGHT: u32 = 8;
const ZOOM_IN: u32 = 1;
const ZOOM_OUT: u32 = 2;

/// The window shows the view of the player and publishes it.
fn show(eye: [f32; 3], target: [f32; 3]) {
    publish(Some(SavedCameraView { eye, target }));
}

/// What the window reads of the game's camera.
fn game() -> SavedCameraView {
    camera::view().unwrap()
}

fn requests() -> u32 {
    reader(|r| r.camera_requests)
}

fn tuned() -> Vec<f32> {
    let mut values = profile();
    values[14] = -20.;
    values[22] = 20.;
    values[30] = 0.7;
    values[38] = 1.5;
    values[41] = 0.01;
    values[42] = 0.01;
    values[44] = 1.;
    values[78] = 1000.;
    values
}

fn start() {
    camera::load_tuning(0, Some(Some(tuned())), 1);
    camera::set_position_and_target([0., 0., 8.], [0.; 3]);
}

fn assert_near(a: [f32; 3], b: [f32; 3], limit: f32) {
    let apart = transition::separation(a, b);
    assert!(apart <= limit, "{a:?} and {b:?} are {apart} apart");
}

#[test]
fn the_listener_and_the_particles_follow_the_view_the_player_sees() {
    mounted(|| {
        start();
        // A voice at the place is out of reach of who is 50 m away.
        let hears = |place: [f32; 3]| {
            let spatial = oh_audio::Spatial::new(1., 50., 1., false);
            let place = crate::object_audio::audio_position(place);
            reader(|r| !r.sounds.culls(&spatial, place))
        };
        let (home, away) = ([0.; 3], [500., 0., 0.]);
        let at = |place| {
            let particles = reader(|r| r.particle_scene.eye()).unwrap();
            assert_near(particles, place, 20.);
            hears(place)
        };
        assert!(at(home) && !hears(away));
        show([500., 0., 8.], away);
        assert!(at(away) && !hears(home));
        // The scripts move their camera beside the view of the player.
        reader(|r| assert!(camera::apply_pose(r, [0., 0., 9.], home)));
        assert!(at(away) && !hears(home));
        camera::controller::select(camera::cas::CONTROLLER);
        assert!(at(home) && !hears(away));
        camera::controller::select(1);
        assert!(at(away) && !hears(home));
        publish(None);
        assert!(at(home) && !hears(away));
    });
}

#[test]
fn a_key_turns_the_view_the_player_sees() {
    mounted(|| {
        start();
        let before = (game(), requests());
        let eye = [-6., 8., 0.];
        show(eye, [0.; 3]);
        frame(0.1);
        assert_eq!((game(), requests()), before, "a view alone is no command");
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.01);
        assert_near(game().eye, eye, 0.5);
        assert_eq!(game().target, [0.; 3]);
        assert_ne!(requests(), before.1, "the window yields");
        // The window has not published since. The turn goes on all the same.
        let count = requests();
        for _ in 0..10 {
            frame(0.1);
        }
        assert_eq!(requests(), count);
        assert!(transition::separation(game().eye, eye) > 5.);
        // The player turns once more while the key's turn runs out.
        camera::motion::set(YAW_RIGHT, 0);
        show(eye, [0.; 3]);
        frame(0.01);
        assert_near(game().eye, eye, 0.5);
    });
}

#[test]
fn a_key_goes_on_from_a_view_of_the_sky() {
    mounted(|| {
        start();
        // The eye has stopped at the horizon and looks up beside the centre.
        let up = 20_f32.to_radians();
        let target = [0., 8. * up.sin(), 8. - 8. * up.cos()];
        show([0., 0., 8.], target);
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.01);
        assert_near(game().eye, [0., 0., 8.], 0.5);
        assert_near(game().target, target, 0.5);
        let centre = reader(|r| r.camera_transition.centre(r.applied_camera.unwrap()));
        assert_near(centre, [0.; 3], 1e-3);
    });
}

#[test]
fn the_keys_turn_the_map_and_do_not_bring_it_nearer() {
    mounted(|| {
        start();
        enable(1.);
        tick();
        let far = || transition::separation(game().eye, game().target);
        assert!((far() - 80.).abs() < 1e-3);
        camera::motion::set(ZOOM_IN, 1);
        for _ in 0..10 {
            frame(0.1);
        }
        assert!((far() - 80.).abs() < 1e-3);
        camera::motion::set(ZOOM_IN, 0);
        let before = game().eye;
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.1);
        assert_ne!(game().eye, before);
        assert!((far() - 80.).abs() < 1e-3);
        assert!(reader(|r| r.camera_map));
    });
}

#[test]
fn a_key_does_not_throw_a_view_near_the_ground_back_to_the_map() {
    mounted(|| {
        start();
        enable(1.);
        tick();
        // The window went to the selected Sim, and the player walked on.
        show([0., 0., 12.], [0.; 3]);
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.01);
        frame(0.01);
        assert_near(game().eye, [0., 0., 12.], 2.);
        camera::motion::set(YAW_RIGHT, 0);
        camera::motion::set(ZOOM_IN, 1);
        frame(0.1);
        assert!(transition::separation(game().eye, [0.; 3]) < 11.);
    });
}

/// The payloads of the map events since the last call.
fn map_events() -> Vec<u32> {
    let told = events().into_iter().filter(|event| event.0 == 3);
    told.map(|event| event.1).collect()
}

#[test]
fn the_map_closes_when_the_window_shows_a_sim() {
    mounted(|| {
        start();
        enable(1.);
        // An opening map is not closed by a view from before it.
        show([0., 2.75, 4.5], [0.; 3]);
        frame(0.1);
        assert!(reader(|r| r.camera_map));
        // The window yields to the scripts' camera, then the player moves
        // over the map.
        reader(|r| r.camera_visibility.forget_player());
        tick();
        show([5., 0., 80.], [5., 0., 0.]);
        frame(0.1);
        assert!(reader(|r| r.camera_map));
        assert_eq!(map_events(), [1]);
        let sim = [30., 2., -20.];
        let eye = [30., 4.75, -15.5];
        show(eye, sim);
        let before = requests();
        frame(0.1);
        assert!(!reader(|r| r.camera_map));
        assert_eq!(map_events(), [0]);
        // The scripts' camera is at the Sim too, so nothing goes back up.
        assert_near(game().eye, eye, 1e-3);
        assert_near(game().target, sim, 1e-3);
        assert_ne!(requests(), before);
        show(eye, sim);
        frame(0.1);
        assert_eq!(map_events(), [0; 0]);
    });
}

#[test]
fn placing_lots_near_the_ground_keeps_the_map() {
    mounted(|| {
        start();
        enable(1.);
        tick();
        camera::controller::plop(true);
        show([0., 0., 30.], [0.; 3]);
        frame(0.1);
        assert!(reader(|r| r.camera_map));
    });
}

#[test]
fn a_script_leaves_the_map_only_with_a_view_below_it() {
    mounted(|| {
        start();
        enable(1.);
        tick();
        // A click on a portrait moves the target and keeps the distance.
        camera::travel::request(None, [30., 0., -20.], 1., true);
        tick();
        assert_eq!(map_events(), [1]);
        assert!((camera::zoom() - 80.).abs() < 0.01);
        camera::set_position_and_target([0., 0., 80.], [0.; 3]);
        assert_eq!(map_events(), [0; 0]);
        camera::set_position_and_target([0., 0., 8.], [0.; 3]);
        assert_eq!(map_events(), [0]);
        assert!(!reader(|r| r.camera_map));
    });
}

/// The distances between which the wheel moves the window's camera.
fn reach() -> [f32; 2] {
    reach_from(game())
}

fn reach_from(view: SavedCameraView) -> [f32; 2] {
    bounds_from(view).distances
}

fn bounds_from(view: SavedCameraView) -> crate::saved_camera::CameraBoundsV5 {
    let mut bounds = crate::saved_camera::CameraBoundsV5::default();
    let status = crate::saved_native_reader::ambience::openhood_camera_bounds_v5(
        Some(&view),
        Some(&mut bounds),
    );
    assert_eq!(status, 1);
    bounds
}

#[test]
fn only_the_edge_of_the_screen_follows_its_option() {
    use crate::device_config::state::set_property;
    mounted(|| {
        let mut tuning = profile();
        (tuning[0], tuning[1]) = (3.5, 10.);
        (tuning[6], tuning[7]) = (2.5, 5.);
        (tuning[40], tuning[43]) = (0.015, 50.);
        camera::load_tuning(0, Some(Some(tuning)), 1);
        let near = SavedCameraView {
            eye: [0., 0., 2.],
            target: [0.; 3],
        };
        let walk = || {
            let bounds = bounds_from(near);
            (bounds.walk, bounds.main, bounds.edge)
        };
        let main = [3.5, 10., 1., 0.015];
        for (option, edge) in [(0, [0.; 2]), (1, [2.5, 5.]), (0, [0.; 2])] {
            set_property(Some("EdgeScrolling".into()), option);
            assert_eq!(walk(), (main, 1, edge));
        }
        // The rule is one of the main camera. The ones of a photo and a flight
        // are unknown: the keys keep our speeds there, and the edge has none.
        set_property(Some("EdgeScrolling".into()), 1);
        let walks = [5, 6, camera::MAIN_CONTROLLER].map(|kind| {
            camera::controller::select(kind);
            walk()
        });
        set_property(Some("EdgeScrolling".into()), 0);
        let ours = ([6., 16., 1., 0.], 0, [0.; 2]);
        assert_eq!(walks, [ours, ours, (main, 1, [2.5, 5.])]);
    });
}

#[test]
fn the_wheel_works_at_a_sim_the_window_shows_while_the_map_is_open() {
    mounted(|| {
        start();
        enable(1.);
        tick();
        // The place from which the window looks at the selected Sim.
        let sim = SavedCameraView {
            eye: [0., 2.75, 4.5],
            target: [0.; 3],
        };
        assert_eq!(reach_from(sim), [2., 16.]);
        assert_eq!(reach(), [80., 80.]);
    });
}

#[test]
fn the_wheel_stays_at_the_distance_of_the_map_until_the_scripts_close_it() {
    mounted(|| {
        start();
        assert_eq!(reach(), [2., 16.]);
        // The key and the button of the map close it with a view of their own.
        enable(1.);
        assert_eq!(reach(), [80., 80.]);
        tick();
        assert_eq!(reach(), [80., 80.]);
        disable(3., -40., 1.);
        assert_eq!(reach(), [2., 16.]);
        tick();
        assert_eq!(reach(), [2., 16.]);
        // A click on a place asks for a view near it.
        enable(1.);
        tick();
        lerp(5., -30., 60., 1.);
        assert_eq!(reach(), [2., 16.]);
        let told = events().into_iter().filter(|event| event.0 == 3);
        assert_eq!(told.map(|event| event.1).collect::<Vec<_>>(), [1, 0, 1, 0]);
        // While lots are placed in the town the wheel has the whole way.
        camera::controller::plop(true);
        assert_eq!(reach(), [2., 80.]);
        enable(1.);
        assert_eq!(reach(), [2., 80.]);
    });
}

#[test]
fn a_scripted_move_starts_at_the_view_of_the_player_and_ends_where_it_did() {
    let travel = |player: bool| {
        start();
        let eye = [-6., 8., 0.];
        if player {
            show(eye, [0.; 3]);
        }
        let sim = [30., 2., -20.];
        camera::travel::request(None, sim, 1., true);
        lerp(5., -30., 60., 1.);
        if player {
            assert_eq!(game().eye, eye);
        }
        tick();
        tick();
        assert_near(game().target, sim, 1e-3);
        game()
    };
    mounted(|| {
        let alone = travel(false);
        let after = travel(true);
        assert_near(after.eye, alone.eye, 1e-3);
        // A pose of the scripts replaces the player's. No key brings it back.
        show([-6., 8., 0.], [0.; 3]);
        start();
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.01);
        assert_near(game().eye, [0., 0., 8.], 0.5);
    });
}

#[test]
fn the_map_opens_around_the_place_the_player_looks_at() {
    mounted(|| {
        start();
        show([100., 0., 66.], [100., 0., 50.]);
        enable(1.);
        tick();
        assert_near(game().target, [100., 0., 50.], 1e-3);
        assert_near(game().eye, [100., 0., 130.], 1e-3);
        disable(3., -40., 1.);
        tick();
        assert_near(game().eye, [100., 0., 66.], 1e-3);
    });
}

#[test]
fn a_key_keeps_a_followed_object_until_the_player_walks_away() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let world = NativeObjects::from_saved([object(11, Some([7., 2., 1.]))])?;
    let _mount = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    start();
    camera::enable_object_follow(11, [0.; 3]);
    tick();
    let walk = |z: f32| reader(|r| r.camera_follow.as_mut().unwrap().offset[2] = z);
    show([1., 10., 1.], [7., 2., 1.]);
    walk(0.5);
    camera::motion::set(YAW_RIGHT, 1);
    frame(0.01);
    assert_eq!(camera::object_follow_id(), 11);
    assert_near(game().eye, [1., 10., 1.5], 0.5);
    assert_near(game().target, [7., 2., 1.5], 1e-3);
    // The same with a view of the sky above the object.
    camera::motion::set(YAW_RIGHT, 0);
    show([7., 2., 9.5], [7., 5., 2.1]);
    camera::motion::set(YAW_RIGHT, 1);
    for z in [0.6, 0.7, 0.8] {
        walk(z);
        frame(0.01);
        assert_near(game().eye, [7., 2., 9.], 1.);
        assert_near(game().target, [7., 5., 1.6], 1.);
    }
    show([30., 4., 8.], [30., 0., 0.]);
    frame(0.01);
    frame(0.01);
    assert_eq!(camera::object_follow_id(), 0);
    assert_near(game().target, [30., 0., 0.], 1e-3);
    Ok(())
}

#[test]
fn the_limit_of_the_wheel_is_told_once_for_each_arrival() {
    mounted(|| {
        start();
        // Far from the origin of the world, as the towns are.
        let place = [1201.3, 71.7, 933.1];
        let see = |distance: f32, turn: f32| {
            let (sin, cos) = turn.sin_cos();
            let [x, y, z] = place;
            show([x + distance * sin, y, z + distance * cos], place);
            frame(0.01);
        };
        see(10., 0.);
        assert!(events().is_empty());
        see(16., 0.);
        assert_eq!(events(), [(4, 1, 0)]);
        // More clicks at the limit, turns and frames without a new view.
        see(16., 0.);
        see(16., 1.);
        second();
        assert!(events().is_empty());
        see(12., 1.);
        assert_eq!(events(), [(4, 0, 0)]);
        see(16., 1.);
        assert_eq!(events(), [(4, 1, 0)]);
        // A key takes the view over at the limit and then leaves it.
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.01);
        camera::motion::set(YAW_RIGHT, 0);
        assert!(events().is_empty());
        camera::motion::set(ZOOM_IN, 1);
        frame(0.1);
        camera::motion::set(ZOOM_IN, 0);
        assert_eq!(events(), [(4, 0, 0)]);
        // An arrival while the turn of the key still runs out counts too.
        assert_ne!(reader(|r| r.camera_controls.motion.running()), [0.; 3]);
        // A new pose of the scripts ends the player's stay at the limit.
        see(16., 0.);
        assert_eq!(events(), [(4, 1, 0)]);
        start();
        frame(0.01);
        assert_eq!(events(), [(4, 0, 0)]);
        // The button opens the map around the place and the limit is left.
        see(16., 0.);
        enable(1.);
        tick();
        assert_eq!(events(), [(4, 1, 0), (3, 1, 1), (4, 0, 1)]);
        assert_near(game().target, place, 1e-3);
        assert!((transition::separation(game().eye, place) - 80.).abs() < 1e-2);
    });
}

/// A world with the object 11, seen from 8 m beside another place.
fn beside_an_object(test: impl FnOnce()) -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let world = NativeObjects::from_saved([object(11, Some([7., 2., 1.]))])?;
    let _mount = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    start();
    test();
    Ok(())
}

fn followed() -> u64 {
    seen().followed
}

fn seen() -> crate::saved_camera::SavedCameraScene {
    let mut scene = crate::saved_camera::SavedCameraScene::default();
    // SAFETY: the output lives through the call.
    #[allow(unsafe_code)]
    let status = unsafe { camera::openhood_get_saved_camera_v10(&mut scene) };
    assert_eq!(status, 1);
    scene
}

#[test]
fn the_window_hears_which_travel_gives_way_to_the_player() {
    use crate::saved_camera::{CAMERA_CARRIES_EYE, CAMERA_STAYS, CAMERA_TRAVELS};
    mounted(|| {
        let after = |ask: &dyn Fn()| {
            start();
            ask();
            frame(0.1);
            seen().travel
        };
        let target = [30., 0., 0.];
        assert_eq!(after(&|| ()), CAMERA_STAYS);
        let plain = || camera::travel::request(None, target, 1., true);
        assert_eq!(after(&plain), CAMERA_TRAVELS);
        tick();
        assert_eq!(seen().travel, CAMERA_STAYS, "the move is over");
        assert_eq!(after(&|| lerp(5., -30., 60., 1.)), CAMERA_TRAVELS);
        tick();
        let placed = || camera::travel::request(Some([30., 4., 9.]), target, 1., true);
        assert_eq!(after(&placed), CAMERA_CARRIES_EYE);
        reader(|r| r.camera_controls.locked = true);
        assert_eq!(seen().travel, CAMERA_STAYS, "a locked camera");
        reader(|r| r.camera_controls.locked = false);
        tick();
        assert_eq!(after(&|| enable(1.)), CAMERA_STAYS, "the way to the map");
    });
}

#[test]
fn a_key_during_a_travel_takes_its_part_and_the_target_goes_on() {
    use crate::saved_camera::CAMERA_TRAVELS;
    let target = [30., 0., 0.];
    let plain = || camera::travel::request(None, target, 1., true);
    let placed = || camera::travel::request(Some([30., 4., 9.]), target, 1., true);
    let curved = || {
        plain();
        lerp(5., -30., 60., 1.);
    };
    // The distance and the angles at the end, after a key held for 0.3 s.
    let after = |ask: &dyn Fn(), key: u32| {
        start();
        ask();
        camera::motion::set(key, 1);
        for _ in 0..3 {
            frame(0.1);
        }
        camera::motion::set(key, 0);
        assert_eq!(seen().travel, CAMERA_TRAVELS);
        tick();
        assert_near(game().target, target, 1e-3);
        let angles = transition::orientation(game(), target).unwrap();
        (transition::separation(game().eye, target), angles)
    };
    let near = |a: f32, b: f32| (a - b).abs() < 1e-2;
    mounted(|| {
        let (distance, still) = after(&plain, 0);
        assert!(near(distance, 8.));
        let (distance, [pitch, yaw]) = after(&plain, YAW_RIGHT);
        assert!(near(distance, 8.) && near(pitch, still[0]), "{distance}");
        let turned = game().eye[0] - target[0];
        assert!((turned / 8.).abs() > 0.43, "{turned}, {yaw}");
        let (distance, angles) = after(&plain, ZOOM_IN);
        assert!(distance < 7.5, "{distance}");
        assert!((0..2).all(|i| near(angles[i], still[i])), "{angles:?}");

        after(&placed, YAW_RIGHT);
        assert!(transition::separation(game().eye, [30., 4., 9.]) > 1.);

        let (_, scripted) = after(&curved, 0);
        let (distance, [_, yaw]) = after(&curved, YAW_RIGHT);
        assert!(near(distance, 5.) && !near(yaw, scripted[1]), "{distance}");
        let (distance, angles) = after(&curved, ZOOM_IN);
        assert!(!near(distance, 5.), "{distance}");
        assert!((0..2).all(|i| near(angles[i], scripted[i])), "{angles:?}");

        // A locked camera goes where the scripts send it.
        start();
        placed();
        reader(|r| r.camera_controls.locked = true);
        camera::motion::set(YAW_RIGHT, 1);
        tick();
        camera::motion::set(YAW_RIGHT, 0);
        reader(|r| r.camera_controls.locked = false);
        assert_near(game().eye, [30., 4., 9.], 1e-3);
    });
}

/// A long travel lifts the eye far beyond the regular distance.
#[test]
fn a_key_high_above_a_long_travel_does_not_jump_to_the_regular_distance() {
    let target = [100., 0., 0.];
    let far = tuned()[51];
    let distance = || reader(|r| r.camera_transition.zoom(r.applied_camera.unwrap()));
    let high = || {
        let mut values = tuned();
        // The second key leads outward.
        values[22] = -20.;
        values[78] = 50.;
        values[79] = 1.;
        (values[81], values[83]) = (40., 40.);
        (values[84], values[85]) = (200., 200.);
        (values[86], values[87]) = (1., 1.);
        camera::load_tuning(0, Some(Some(values)), 1);
        camera::set_position_and_target([0., 0., 8.], [0.; 3]);
        camera::travel::request(None, target, 1., true);
        frame(0.5);
        let before = distance();
        assert!(before > 2. * far, "{before}");
        EVENTS.take();
        before
    };
    mounted(|| {
        let before = high();
        camera::motion::set(YAW_RIGHT, 1);
        // The key is held beyond the end of the travel.
        for _ in 0..10 {
            frame(0.1);
            assert!((distance() - before).abs() < 1e-2, "{}", distance());
        }
        camera::motion::set(YAW_RIGHT, 0);
        tick();
        assert!((distance() - before).abs() < 1e-2, "{}", distance());
        assert_near(game().target, target, 1e-3);
        assert!(EVENTS.take().is_empty(), "the limit is not reached");

        for (key, sign) in [(ZOOM_IN, -1.), (ZOOM_OUT, 0.)] {
            let mut last = high();
            camera::motion::set(key, 1);
            for _ in 0..3 {
                frame(0.1);
                let step = distance() - last;
                // The key goes 20 m in a second.
                assert!((step - sign * 2.).abs() < 0.1, "{key}: {step}");
                last = distance();
            }
            camera::motion::set(key, 0);
        }
    });
}

/// A click on the map starts a flight down to the place. The player then turns
/// or zooms before the camera has landed.
#[test]
fn a_key_on_the_way_off_the_map_does_not_keep_the_camera_up() {
    let target = [420., 0., -260.];
    let frames = |count: usize| (0..count).for_each(|_| frame(1. / 30.));
    // The view after a click in the map and a key that is held for 0.4 s.
    let landed = |click: &dyn Fn(), key: u32| {
        let mut values = tuned();
        values[49..53].copy_from_slice(&[3.125, 30., 110., 400.]);
        values[78] = 50.;
        camera::load_tuning(0, Some(Some(values)), 1);
        camera::set_position_and_target([0., 15., 26.], [0.; 3]);
        enable(1.);
        tick();
        assert!((camera::zoom() - 400.).abs() < 0.1, "{}", camera::zoom());
        click();
        assert!(!reader(|r| r.camera_map));
        frames(9);
        camera::motion::set(key, 1);
        frames(12);
        camera::motion::set(key, 0);
        frames(75);
        game()
    };
    let place = || {
        camera::travel::request(None, target, 1., true);
        lerp(30., -30., -100., 1.);
    };
    // The button for the map leaves it without a travel.
    let button = || disable(30., -30., 1.);
    mounted(|| {
        let clicks: [&dyn Fn(); 2] = [&place, &button];
        for (i, click) in clicks.into_iter().enumerate() {
            let plain = landed(click, 0);
            let distance = transition::separation(plain.eye, plain.target);
            assert!((distance - 30.).abs() < 0.1, "{i}: {distance}");
            for key in [YAW_RIGHT, ZOOM_IN, ZOOM_OUT] {
                let view = landed(click, key);
                assert_near(view.target, plain.target, 1e-2);
                assert_near(view.eye, plain.eye, 1e-2);
            }
        }
        // After the landing the keys work again.
        camera::motion::set(YAW_RIGHT, 1);
        let before = game().eye;
        frames(3);
        camera::motion::set(YAW_RIGHT, 0);
        assert!(transition::separation(game().eye, before) > 1.);
    });
}

#[test]
fn a_key_during_a_travel_goes_on_from_the_view_the_player_sees() {
    mounted(|| {
        start();
        let target = [30., 0., 0.];
        camera::travel::request(None, target, 1., true);
        frame(0.1);
        // The player has turned the camera in the window to the side.
        let [x, y, z] = game().target;
        show([x - 8., y, z], [x, y, z]);
        let before = requests();
        camera::motion::set(ZOOM_IN, 1);
        frame(0.1);
        camera::motion::set(ZOOM_IN, 0);
        assert_ne!(requests(), before, "the window yields");
        tick();
        assert_near(game().target, target, 1e-3);
        let eye = game().eye;
        assert!(eye[0] < 29. && eye[0] > 22.5, "{eye:?}");
        assert_near([0., eye[1], eye[2]], [0.; 3], 1e-2);
    });
}

/// Above the horizon the sight line has a target of its own, which must not
/// move the place the travel goes to.
#[test]
fn a_look_at_the_sky_during_the_move_to_a_followed_object_keeps_its_centre() -> anyhow::Result<()> {
    beside_an_object(|| {
        const PITCH_UP: u32 = 16;
        camera::enable_object_follow(11, [0.; 3]);
        camera::motion::set(PITCH_UP, 1);
        let orbit = || {
            reader(|r| {
                let view = r.applied_camera.unwrap();
                (view, r.camera_transition.centre(view))
            })
        };
        for step in 0..30 {
            if step == 3 {
                camera::motion::set(PITCH_UP, 0);
            }
            frame(0.1);
            // The centre stays on the straight way to the object.
            let (_, [x, y, z]) = orbit();
            assert_near([x, y, z], [x, x * 2. / 7., x / 7.], 1e-2);
        }
        let (view, centre) = orbit();
        assert!(view.target[1] - centre[1] > 0.1, "{view:?}");
        assert_near(centre, [7., 2., 1.], 1e-2);
        assert!((transition::separation(view.eye, centre) - 8.).abs() < 1e-2);
    })
}

/// The scripts ask for the move to a Sim and then for the follow of it.
#[test]
fn a_follow_begins_with_a_move_that_goes_along_with_a_walking_object() -> anyhow::Result<()> {
    beside_an_object(|| {
        for moves_first in [false, true] {
            start();
            if moves_first {
                camera::travel::request(None, [7., 2., 1.], 1., true);
            }
            camera::enable_object_follow(11, [0.; 3]);
            assert_eq!(followed(), 11);
            assert_near(game().target, [0.; 3], 1e-3);
            let mut last = game();
            for step in 1..=20 {
                reader(|r| {
                    r.camera_follow.as_mut().unwrap().offset[2] = step as f32 * 0.05;
                    // A step of its route moves the object after the camera.
                    camera::update_follow(r);
                });
                assert_eq!(game(), last, "step {step} jumps");
                frame(0.05);
                let now = game();
                assert!(transition::separation(now.target, last.target) < 1.3);
                assert!(now.target[0] >= last.target[0]);
                last = now;
            }
            frame(0.05);
            assert_near(game().target, [7., 2., 2.], 1e-3);
            assert_near(game().eye, [7., 2., 10.], 1e-3);
        }
    })
}

#[test]
fn a_walk_of_the_player_ends_the_follow_and_the_move_to_it() -> anyhow::Result<()> {
    beside_an_object(|| {
        for frames in [2, 40] {
            start();
            camera::enable_object_follow(11, [0.; 3]);
            for _ in 0..frames {
                frame(0.05);
            }
            // A turn alone keeps the follow.
            show([1., 10., 1.], game().target);
            frame(0.05);
            assert_eq!(followed(), 11);
            camera::openhood_walk_camera_v1();
            let (view, asked) = (game(), requests());
            frame(0.05);
            assert_eq!((followed(), game()), (0, view));
            assert_eq!(requests(), asked, "the window keeps the view of the player");
            frame(0.05);
            assert_eq!(game(), view);
        }
        // A locked camera does not hear of it, nor does a later follow.
        reader(|r| r.camera_controls.locked = true);
        camera::openhood_walk_camera_v1();
        frame(0.05);
        reader(|r| r.camera_controls.locked = false);
        camera::enable_object_follow(11, [0.; 3]);
        frame(0.05);
        assert_eq!(followed(), 11);
    })
}

/// `Camera.LockToSim` on the open map.
#[test]
fn the_map_closes_for_a_follow_that_comes_near() -> anyhow::Result<()> {
    beside_an_object(|| {
        for beside in [0., 0.5] {
            start();
            enable(1.);
            tick();
            assert!(reader(|r| r.camera_map));
            camera::travel::request(None, [7. + beside, 2., 1.], 1., true);
            lerp(8., -30., -100., 1.);
            camera::enable_object_follow(11, [0.; 3]);
            tick();
            frame(0.05);
            assert!(!reader(|r| r.camera_map), "{beside}");
            assert_near(game().target, [7., 2., 1.], 1e-3);
            let distance = transition::separation(game().eye, game().target);
            assert!((distance - 8.).abs() < 0.01, "{distance}");
        }
    })
}

#[test]
fn a_walk_under_another_camera_keeps_the_follow() -> anyhow::Result<()> {
    beside_an_object(|| {
        for kind in [camera::cas::CONTROLLER, 5] {
            start();
            camera::enable_object_follow(11, [0.; 3]);
            tick();
            camera::controller::select(kind);
            camera::openhood_walk_camera_v1();
            frame(0.05);
            camera::controller::select(camera::MAIN_CONTROLLER);
            frame(0.05);
            assert_eq!(followed(), 11, "{kind}");
        }
    })
}

/// The eye stands uphill of the Sim: the ground rises by 1 m for each 4 m of x.
#[cfg(native_stubs)]
#[test]
fn a_follow_stays_above_a_slope_during_and_after_the_move() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let sim = [2., 0.5, 8.];
    let world = NativeObjects::from_saved([object(11, Some(sim))])?;
    let routing = crate::saved_world_routing::routing_fixture(0, false);
    let _mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    let mut values = tuned();
    (values[45], values[46], values[88]) = (1.75, 0.5, 0.6);
    camera::load_tuning(0, Some(Some(values)), 1);
    camera::set_position_and_target([12., 4., 8.], [4., 3.5, 8.]);
    camera::travel::request(None, sim, 1., true);
    let end = || reader(|r| camera::travel::end(r).unwrap());
    let asked = end();
    camera::enable_object_follow(11, [0.; 3]);
    frame(0.01);
    // The Sim stands still, so the follow leaves the end of the move alone.
    let heights = end();
    assert_near(heights.eye, asked.eye, 1e-3);
    // The target is 1.75 m above the Sim, and 0.55 m more for the slope.
    assert_near(heights.target, [2., 2.8, 8.], 1e-3);
    assert_near(heights.eye, [10., 3.3, 8.], 1e-3);
    tick();
    let stands = game();
    assert_near(stands.target, heights.target, 1e-3);
    assert_near(stands.eye, heights.eye, 1e-3);
    frame(0.05);
    assert_eq!(game(), stands);
    // Uphill the ground raises the view more, and the way back lowers it again.
    let walk = |x: f32| {
        reader(|r| r.camera_follow.as_mut().unwrap().offset[0] = x);
        frame(0.05);
        game()
    };
    assert_near(walk(2.).eye, [12., 3.8, 8.], 1e-3);
    assert_near(walk(0.).eye, stands.eye, 1e-3);
    Ok(())
}
