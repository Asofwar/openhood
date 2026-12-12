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
}

extern "system" fn listener(kind: u32, value: u32) -> i32 {
    let mode = camera::is_map_view_mode_enabled();
    EVENTS.with_borrow_mut(|events| events.push((kind, value, mode)));
    if let Some(action) = REENTER.take() {
        action();
    }
    1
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

fn scene(zoom: f32) {
    let mut values = vec![0.; 95];
    values[49..53].copy_from_slice(&[2., 6., 16., 80.]);
    values[57..61].fill(45.);
    values[61..65].fill(-80.);
    camera::load_tuning(0, Some(Some(values)), 1);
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
