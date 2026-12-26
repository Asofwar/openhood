use super::*;
use crate::saved_native_reader::{
    camera, process_sound_completions, SavedNativeReader, TEST_WORLD,
};
use oh_world::native_objects::NativeObjects;
use std::cell::{Cell, RefCell};
use std::sync::Once;
use std::time::{Duration, Instant};

thread_local! {
    // Event id, payload and state visible to a listener re-entering the camera.
    static EVENTS: RefCell<Vec<(u32, u32, i8)>> = const { RefCell::new(Vec::new()) };
    static REENTER: Cell<Option<fn()>> = const { Cell::new(None) };
    static RESULT: Cell<i32> = const { Cell::new(1) };
}

extern "system" fn listener(kind: u32, value: u32) -> i32 {
    let mode = camera::is_map_view_mode_enabled();
    EVENTS.with_borrow_mut(|events| events.push((kind, value, mode)));
    if let Some(action) = REENTER.take() {
        action();
    }
    RESULT.get()
}

fn events() -> Vec<(u32, u32, i8)> {
    EVENTS.take()
}

fn mounted(test: impl FnOnce()) {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        assert_eq!(oh_camera_enable_map_events(None), 0);
        assert_eq!(oh_camera_enable_map_events(Some(listener)), 1);
        assert_eq!(oh_camera_enable_map_events(Some(listener)), 0);
    });
    let world = NativeObjects::from_saved([]).unwrap();
    let _mount =
        SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None).unwrap();
    EVENTS.take();
    REENTER.take();
    test();
}

fn profile() -> Vec<f32> {
    let mut values = vec![0.; 95];
    values[49..53].copy_from_slice(&[2., 6., 16., 80.]);
    values[57..61].fill(45.);
    values[61..65].fill(-80.);
    values
}

fn scene(zoom: f32) {
    camera::load_tuning(0, Some(Some(profile())), 1);
    camera::set_position_and_target([0., 0., zoom], [0.; 3]);
}

fn reader<T>(read: impl FnOnce(&mut Reader) -> T) -> T {
    read(READERS.lock().unwrap().active.as_mut().unwrap())
}

fn tick() {
    reader(|r| r.scene_clock = Instant::now() - Duration::from_secs(2));
    process_sound_completions();
}

#[test]
fn a_script_fault_in_a_map_handler_is_no_unsupported_call() {
    mounted(|| {
        RESULT.set(crate::callback::SCRIPT_FAULT);
        notify_mode(true);
        RESULT.set(1);
        assert!(reader(|r| r.unimplemented.is_empty()));
    });
}

#[test]
fn a_failed_map_handler_delivery_is_unsupported() {
    mounted(|| {
        RESULT.set(0);
        notify_mode(true);
        RESULT.set(1);
        assert!(reader(|r| r
            .unimplemented
            .contains_key("OnCameraMapViewEnabled")));
    });
}

#[test]
fn guard_precedes_argument_validation_and_repeated_requests_leave_the_curve_running() {
    mounted(|| {
        disable(f32::NAN, f32::NAN, f32::NAN);
        scene(8.);
        camera::load_tuning(3, Some(None), 0);
        enable(1.);
        enable(f32::NAN);
        assert_eq!(events(), [(3, 1, 1)]);
        assert_eq!(camera::zoom(), 8.);
        assert_eq!(reader(|r| advance(r, 0.5)), None);
        assert_eq!(camera::zoom(), 71.);
        enable(42.);
        tick();
        assert_eq!(camera::zoom(), 80.);
        assert!(reader(|r| r.camera_transition.active()));
        tick();
        assert!(!reader(|r| r.camera_transition.active()));
        assert!(events().is_empty());
        assert!(reader(|r| r.unimplemented.is_empty()));
    });
}

#[test]
fn max_zoom_events_run_on_the_scene_tick_after_the_new_pose_is_applied() {
    mounted(|| {
        scene(16.);
        enable(1.);
        tick();
        tick();
        assert_eq!(events(), [(3, 1, 1), (4, 0, 1)]);
        assert_eq!(camera::position(), [0., 0., 80.]);
        disable(3., -40., 1.);
        tick();
        tick();
        assert_eq!(events(), [(3, 0, 0), (4, 1, 0)]);
        assert_eq!(camera::position(), [0., 0., 16.]);
    });
}

#[test]
fn exit_near_the_map_limit_exposes_both_flags_in_order() {
    mounted(|| {
        scene(32.);
        enable(1.);
        disable(79., 0., 1.);
        assert_eq!(events(), [(3, 1, 1), (3, 0, 0), (3, 1, 1)]);
        tick();
        tick();
        assert_eq!(camera::zoom(), 80.);
        disable(78., 0., 1.);
        assert_eq!(events(), [(3, 0, 0)]);
        tick();
        tick();
        assert_eq!(camera::zoom(), 16.);
    });
}

#[test]
fn a_listener_can_reverse_direction_and_a_new_pose_cancels_pending_reentry() {
    mounted(|| {
        scene(32.);
        REENTER.set(Some(|| disable(12., 0., 1.)));
        enable(1.);
        assert_eq!(events(), [(3, 1, 1), (3, 0, 0)]);
        tick();
        assert_eq!(camera::zoom(), 12.);
        scene(32.);
        enable(1.);
        REENTER.set(Some(|| {
            camera::set_position_and_target([0., 0., 5.], [0.; 3])
        }));
        disable(79., 0., 1.);
        tick();
        assert_eq!(events(), [(3, 1, 1), (3, 0, 0)]);
        assert_eq!(camera::zoom(), 5.);
    });
}

#[test]
fn only_an_accepted_external_pose_discards_the_sky_centre_and_curve() {
    mounted(|| {
        scene(8.);
        camera::set_position_and_target([0., -3., 4.], [0.; 3]);
        enable(1.);
        tick();
        assert_ne!(camera::lod_interest_position(), [0.; 3]);
        assert_eq!(camera::target(), [0.; 3]);
        let view = camera::view();
        camera::set_position_and_target([0.; 3], [0.; 3]);
        assert_eq!(camera::view(), view);
        assert!(reader(|r| r.camera_transition.active()));
        camera::set_position_and_target([0., 0., 9.], [0.; 3]);
        tick();
        assert_eq!(camera::zoom(), 9.);
        assert!(!reader(|r| r.camera_transition.active()));
        assert_eq!(camera::is_map_view_mode_enabled(), 1);
    });
}

#[test]
fn missing_pose_or_tuning_reports_the_native_and_cannot_publish_a_false_success() {
    mounted(|| {
        enable(1.);
        camera::set_position_and_target([0., 0., 9.], [0.; 3]);
        camera::load_tuning(0, Some(None), 0);
        enable(1.);
        assert_eq!(reader(|r| r.unimplemented["Camera_EnableMapViewMode"]), 2);
        assert_eq!(camera::is_map_view_mode_enabled(), 0);
        assert!(events().is_empty());
    });
}

#[test]
fn entering_live_mode_uses_the_reapplied_pose_and_the_main_controller_profile() {
    mounted(|| {
        camera::set_position_and_target([8., 5., 10.], [8., 5., 0.]);
        camera::load_tuning(0, Some(Some(profile())), 1);
        for mode in 1..=3 {
            let mut alternate = profile();
            alternate[49..53].copy_from_slice(&[12., 15., 20., 90.]);
            camera::load_tuning(mode, Some(Some(alternate)), 0);
        }
        let target = [100., 12., 200.];
        camera::set_position_and_target([88., 12., 200.], target);
        lerp(6., -30., -100., 1.);
        assert_eq!(camera::zoom(), 12.);
        tick();
        let [x, y, z] = camera::position();
        assert!((x - (100. - 6. * 30_f32.to_radians().cos())).abs() < 1e-5);
        assert!((y - 15.).abs() < 1e-5);
        assert_eq!(z, 200.);
        assert_eq!(camera::lod_interest_position(), target);
        assert_eq!(camera::target(), target);
        assert!((camera::zoom() - 6.).abs() < 1e-5);
        assert!(events().is_empty());
        assert!(reader(|r| r.unimplemented.is_empty()));
    });
}

#[test]
fn a_view_request_waits_for_the_scene_clock_and_shares_the_result_with_getters() {
    mounted(|| {
        scene(8.);
        lerp(16., -30., -100., 2.);
        assert_eq!(camera::position(), [0., 0., 8.]);
        assert_eq!(camera::zoom(), 8.);
        assert!(events().is_empty());
        assert_eq!(reader(|r| advance(r, 1.)), None);
        assert!((camera::zoom() - 15.).abs() < 1e-5);
        let [x, y, z] = camera::position();
        assert_eq!(x, 0.);
        assert!((y - 15. * 26.25_f32.to_radians().sin()).abs() < 1e-5);
        assert!((z - 15. * 26.25_f32.to_radians().cos()).abs() < 1e-5);
        tick();
        assert!((camera::position()[1] - 8.).abs() < 1e-5);
        assert_eq!(camera::lod_interest_position(), [0.; 3]);
        assert_eq!(events(), [(4, 1, 0)]);
        tick();
        assert!(!reader(|r| r.camera_transition.active()));
        assert!(reader(|r| r.unimplemented.is_empty()));
    });
}

#[test]
fn direct_zoom_can_cross_both_mode_boundaries_without_a_saved_return_pose() {
    mounted(|| {
        scene(8.);
        lerp(78., -100., -100., 1.);
        tick();
        assert_eq!(camera::zoom(), 16.);
        assert_eq!(events(), [(4, 1, 0)]);
        lerp(79., -100., -100., 1.);
        assert_eq!(events(), [(3, 1, 1)]);
        tick();
        assert_eq!(camera::zoom(), 79.);
        tick();
        assert_eq!(camera::zoom(), 80.);
        assert_eq!(events(), [(4, 0, 1)]);
        lerp(5., -100., -100., 1.);
        assert_eq!(events(), [(3, 0, 0)]);
        tick();
        assert_eq!(camera::zoom(), 5.);
    });
}

#[test]
fn a_direct_zoom_callback_can_install_a_replacement_curve() {
    mounted(|| {
        scene(8.);
        REENTER.set(Some(|| lerp(3., -100., -100., 1.)));
        lerp(80., -100., -100., 1.);
        assert_eq!(events(), [(3, 1, 1), (3, 0, 0)]);
        tick();
        assert_eq!(camera::zoom(), 3.);
    });
}

#[test]
fn a_rejected_view_request_leaves_the_previous_interpolation_intact() {
    mounted(|| {
        lerp(5., 0., 0., 1.);
        scene(8.);
        lerp(4., -100., -100., 1.);
        lerp(f32::NAN, 0., 0., 1.);
        lerp(6., f32::NAN, 0., 1.);
        lerp(6., 0., f32::INFINITY, 1.);
        lerp(6., 0., 0., f32::NAN);
        tick();
        assert_eq!(camera::zoom(), 4.);
        assert_eq!(
            reader(|r| r.unimplemented["Camera_RequestLerpToZoomAndRotation"]),
            5
        );
    });
}

/// The choice of a household ends so: the camera goes from the map to the
/// Sim, and the scripts give the zoom no time of its own.
#[test]
fn a_zoom_requested_during_a_move_takes_the_time_left_of_the_move() {
    mounted(|| {
        scene(16.);
        enable(1.);
        tick();
        tick();
        camera::travel::request(None, [30., 0., 0.], 6., true);
        tick();
        disable(-100., -100., 1.);
        lerp(6., -30., -100., 0.);
        tick();
        assert!(camera::zoom() > 6., "the move is not over");
        tick();
        let ([x, y, z], zoom) = (camera::target(), camera::zoom());
        assert!((x - 30.).abs() < 0.01 && y.abs() < 0.01 && z.abs() < 0.01);
        assert!((zoom - 6.).abs() < 0.01, "{zoom}");
        assert_eq!(camera::is_map_view_mode_enabled(), 0);
    });
}

#[test]
fn a_zoom_requested_during_a_move_of_the_eye_changes_where_the_move_ends() {
    mounted(|| {
        scene(16.);
        let mut values = profile();
        values[78] = 1000.;
        camera::load_tuning(0, Some(Some(values)), 1);
        camera::travel::request(Some([30., 0., 12.]), [30., 0., 0.], 4., true);
        tick();
        lerp(6., -100., -100., 0.);
        assert!(!reader(|r| r.camera_transition.active()));
        tick();
        tick();
        let (eye, target) = (camera::position(), camera::target());
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(
            near(target, [30., 0., 0.]) && near(eye, [30., 0., 6.]),
            "{eye:?}"
        );
    });
}
