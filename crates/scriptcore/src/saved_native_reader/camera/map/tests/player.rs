//! The view that the player moved in the window and the commands after it.
use super::*;
use crate::saved_camera::{ManualCameraView, SavedCameraView, ScreenCameraPlanes};
use camera::tests::object;

const YAW_RIGHT: u32 = 8;
const ZOOM_IN: u32 = 1;

/// The window shows the view of the player and publishes it.
#[allow(unsafe_code)]
fn show(eye: [f32; 3], target: [f32; 3]) {
    let view = ManualCameraView {
        frustum: ScreenCameraPlanes {
            planes: [[0., 0., -1., 0.]; 6],
        },
        pose: SavedCameraView { eye, target },
    };
    // SAFETY: the setter borrows the view for this call only.
    let status = unsafe { camera::openhood_set_manual_camera_v2(&view) };
    assert_eq!(status, 1);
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
fn a_key_does_not_throw_a_view_near_the_ground_back_to_the_map() {
    mounted(|| {
        start();
        camera::set_position_and_target([0., 0., 80.], [0.; 3]);
        reader(|r| r.camera_map = true);
        show([0., 0., 30.], [0.; 3]);
        camera::motion::set(YAW_RIGHT, 1);
        frame(0.01);
        frame(0.01);
        assert_near(game().eye, [0., 0., 30.], 2.);
        camera::motion::set(YAW_RIGHT, 0);
        camera::motion::set(ZOOM_IN, 1);
        frame(0.1);
        assert!(transition::separation(game().eye, [0.; 3]) < 29.);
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
