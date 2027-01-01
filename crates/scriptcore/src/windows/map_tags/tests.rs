use super::*;
use bindings::{refresh_with, Binding, ObjectPose, Target};

fn view(x: f32) -> SavedCameraView {
    SavedCameraView {
        eye: [x, 4., 6.],
        target: [x, 4., 5.],
    }
}

fn registry() -> WindowRegistry {
    let mut windows = WindowRegistry::new();
    windows.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 160., 90.]);
    windows
}

fn settings() -> Settings {
    Settings {
        offset: [1., -2.],
        margin: 20.,
        radius: 4.,
        push: 1.,
        collision_damping: 0.,
        mass: 1.,
        pull_damping: 0.,
        pull: 0.,
        step: 1.,
        separation: 10.,
        border: [0.; 4],
        fade: [2., 35.],
        alpha: 31,
    }
}

fn tag(handle: u32, at: Point) -> Tag {
    Tag {
        handle,
        initialized: true,
        start: at,
        end: at,
        position: at,
        velocity: [0.; 2],
        displacement: [0.; 2],
        sticky: false,
    }
}

#[test]
fn setup_preserves_all_scalar_and_aggregate_arguments() {
    let [x, y] = [1.25f32, -2.5].map(f32::to_le_bytes);
    let offset = [x, y].concat().try_into().unwrap();
    let border = [2.25f32, 3.5, 7., 11.]
        .map(f32::to_le_bytes)
        .concat()
        .try_into()
        .unwrap();
    let actual = Settings::decode(
        offset,
        [3., 5., 7., 9., 11., 13., 15., 0.125, 19.],
        border,
        [21., 23.],
        0x1234,
    );
    assert_eq!(
        actual,
        Settings {
            offset: [1.25, -2.5],
            margin: 3.,
            radius: 5.,
            push: 7.,
            collision_damping: 9.,
            mass: 11.,
            pull_damping: 13.,
            pull: 15.,
            step: 0.125,
            separation: 19.,
            border: [2.25, 3.5, 7., 11.],
            fade: [21., 23.],
            alpha: 0x1234,
        }
    );
}

#[test]
fn only_the_first_init_invalidates_the_scene_and_reinit_preserves_motion() {
    let mut windows = registry();
    windows.add_native(0, 123, false).unwrap();
    let scene = windows.add_native(123, SCENE_WINDOW_ID, false).unwrap();
    assert!(windows.step_tags());
    windows.set_tag_camera(Some(view(0.)));
    assert!(windows.map_tags.is_none());
    assert_eq!(
        windows.configure_tags(settings(), Some(view(1.))),
        Some(scene)
    );
    let manager = windows.map_tags.as_mut().unwrap();
    let mut marker = tag(27, [60., 10.]);
    marker.velocity = [3., 8.];
    manager.tags.push(marker);
    let camera = manager.camera;
    assert_eq!(camera.frame.unwrap().eye, view(1.).eye);
    assert_eq!(camera.half_width, (WORLD_FOV * 0.5).tan() * 1.25);
    let mut changed = settings();
    changed.push = 200.;
    assert_eq!(windows.configure_tags(changed, Some(view(2.))), None);
    let manager = windows.map_tags.as_ref().unwrap();
    assert_eq!(manager.camera, camera);
    assert_eq!(manager.settings, changed);
    assert_eq!(manager.tags, [marker]);
    changed.margin = 0.;
    windows.configure_tags(changed, Some(view(3.)));
    let manager = windows.map_tags.as_ref().unwrap();
    assert_eq!(manager.camera.half_width, (WORLD_FOV * 0.5).tan());
    assert_eq!(manager.camera.frame.unwrap().eye, view(3.).eye);
}

#[test]
fn updating_pose_keeps_the_projection_and_a_missing_view_keeps_the_pose() {
    let mut windows = registry();
    windows.configure_tags(settings(), Some(view(1.)));
    windows.set_tag_camera(Some(view(3.)));
    windows.set_tag_camera(None);
    let camera = windows.map_tags.unwrap().camera;
    let frame = camera.frame.unwrap();
    assert_eq!(frame.eye, view(3.).eye);
    assert_eq!(frame.forward, [0., 0., -1.]);
    assert_eq!(frame.right, [1., 0., 0.]);
    assert_eq!(frame.up, [0., 1., 0.]);
    assert_eq!(camera.half_width, (WORLD_FOV * 0.5).tan() * 1.25);
}

#[test]
fn an_empty_manager_can_be_initialized_before_the_scene_or_camera() {
    let mut windows = registry();
    assert_eq!(windows.configure_tags(settings(), None), None);
    assert!(windows.step_tags());
    assert!(windows.map_tags.as_ref().unwrap().camera.frame.is_none());
    windows.set_tag_camera(Some(view(4.)));
    assert_eq!(
        windows.map_tags.unwrap().camera.frame.unwrap().eye,
        view(4.).eye
    );
}

#[test]
fn half_step_visits_zero_half_and_one_and_keeps_velocity() {
    let mut windows = registry();
    let mut params = settings();
    params.step = 0.5;
    params.pull_damping = 1.;
    windows.configure_tags(params, Some(view(0.)));
    let mut marker = tag(6, [0., 0.]);
    marker.end = [10., 4.];
    marker.velocity = [4., 0.];
    windows.map_tags.as_mut().unwrap().tags.push(marker);
    assert!(windows.step_tags());
    let done = windows.map_tags.unwrap().tags[0];
    assert_eq!(done.velocity, [0.5, 0.]);
    assert_eq!(done.displacement, [0.25, 0.]);
    assert_eq!(done.position, [10.25, 4.]);
}

#[test]
fn each_neighbour_sees_earlier_movements_in_registration_order() {
    let mut windows = registry();
    windows.configure_tags(settings(), None);
    windows
        .map_tags
        .as_mut()
        .unwrap()
        .tags
        .extend([tag(2, [10., 10.]), tag(1, [14., 10.])]);
    assert!(windows.step_tags());
    let done = windows.map_tags.unwrap().tags;
    assert_eq!(done[0].position, [4., 10.]);
    assert_eq!(done[1].position, [14., 10.]);
    assert_eq!(done[1].velocity, [0.; 2]);
}

#[test]
fn coincident_tags_choose_the_nearest_edge_with_stable_ties() {
    let mut params = settings();
    params.border = [0., 0., 16., 16.];
    for (point, expected) in [
        ([8., 8.], [10., 0.]),
        ([15., 4.], [-10., 0.]),
        ([5., 2.], [0., 10.]),
        ([10., 14.], [0., -10.]),
    ] {
        let a = tag(9, point);
        assert_eq!(params.repulsion(a, tag(5, point), point), expected);
    }
}

#[test]
fn damping_never_turns_repulsion_into_attraction() {
    let mut params = settings();
    params.collision_damping = 2.;
    let mut left = tag(1, [1., 2.]);
    let right = tag(2, [6., 2.]);
    left.velocity = [-3., 0.];
    assert_eq!(params.repulsion(left, right, left.position), [0.; 2]);
    left.velocity = [1., 0.];
    assert_eq!(params.repulsion(left, right, left.position), [-7., 0.]);
}

#[test]
fn sticky_bounds_keep_the_direction_from_the_usable_centre() {
    let mut params = settings();
    params.border = [4., 2., 8., 6.];
    let screen = [0., 0., 100., 56.];
    // Usable corners (4, 2) and (84, 42) give centre (44, 22).
    assert_eq!(params.constrain([124., 42.], screen), [84., 32.]);
    assert_eq!(params.constrain([124., 102.], screen), [64., 42.]);
    assert_eq!(params.constrain([24., -18.], screen), [34., 2.]);
    assert_eq!(params.constrain([24., 10.], screen), [24., 10.]);
}

#[test]
fn a_nonadvancing_step_never_spins_the_ui_thread() {
    let mut windows = registry();
    windows.configure_tags(
        Settings {
            step: 0.,
            ..settings()
        },
        None,
    );
    windows
        .map_tags
        .as_mut()
        .unwrap()
        .tags
        .push(tag(1, [3., 5.]));
    assert!(!windows.step_tags());
}

fn world_point(at: Vector) -> Binding {
    Binding {
        target: Target::World(at),
        offset: [8., -5.],
        map_tag: true,
        sticky: false,
        round: false,
    }
}

fn with_window() -> (WindowRegistry, u32) {
    let mut windows = registry();
    let handle = windows.add_native(0, 24, false).unwrap();
    windows.windows.get_mut(&handle).unwrap().actual = Some([5., 6., 25., 16.]);
    windows.configure_tags(settings(), Some(view(0.)));
    (windows, handle)
}

#[test]
fn culling_checks_the_inclusive_expanded_bounds_and_both_depth_limits() {
    let mut windows = registry();
    let clip = Some([1., 30.]);
    assert_eq!(windows.tag_visible([0.; 3], clip), Some(false));
    windows.configure_tags(settings(), Some(view(0.)));
    assert_eq!(windows.tag_visible([0.; 3], None), None);
    for (point, expected) in [
        ([0., 4., 5.], true),
        ([0., 4., -24.], true),
        ([0., 4., 5.1], false),
        ([0., 4., -25.], false),
        ([5., 4., -4.], true),
        ([5.2, 4., -4.], false),
        ([0., 7.8, -4.], true),
        ([0., 8., -4.], false),
        ([0., 4., 7.], false),
    ] {
        assert_eq!(
            windows.tag_visible(point, clip),
            Some(expected),
            "{point:?}"
        );
    }
    windows.shutdown_tags();
    assert_eq!(windows.tag_visible([0., 4., 0.], clip), Some(false));
}

#[test]
fn world_anchors_keep_the_scene_projection_on_a_differently_sized_ui() {
    let frame = Frame::from_view(view(0.)).unwrap();
    let point = [1., 5., 0.];
    let ui = [0., 0., 800., 600.];
    let wide = [0., 0., 1280., 720.];
    let projected = frame.project(point, ui, Some(1280. / 720.));
    let actual = [projected[0] * 1280. / 800., projected[1] * 720. / 600.];
    let expected = frame.project(point, wide, None);
    for (a, e) in actual.into_iter().zip(expected) {
        assert!((a - e).abs() < 1e-4, "{actual:?} vs {expected:?}");
    }
    assert_eq!(
        frame.project(point, ui, Some(4. / 3.)),
        frame.project(point, ui, None)
    );
    assert_eq!(frame.project([0., 4., 0.], ui, Some(2.)), [400., 300.]);
}

#[test]
fn a_fixed_binding_translates_the_window_and_preserves_layout_coordinates() {
    let (mut windows, handle) = with_window();
    let binding = world_point([0., 4., 0.]);
    let frame = Frame::from_view(view(0.)).unwrap();
    windows.bind(handle, true, Some(binding));
    windows.project_binding(handle, true, [80., 45.]).unwrap();
    assert_eq!(
        frame.project([0., 4., 0.], windows.screen().unwrap(), None),
        [80., 45.]
    );
    assert_eq!(windows.windows[&handle].actual, Some([5., 6., 25., 16.]));
    assert_eq!(windows.window_to_screen(handle, [0.; 2]), Some([81., 43.]));
    assert_eq!(
        windows.screen_to_window(handle, [83., 44.]),
        Some((true, [2., 1.]))
    );
    let manager = windows.map_tags.as_ref().unwrap();
    assert_eq!(manager.tags.len(), 1);
    assert_eq!(manager.tags[0].start, [81., 43.]);
    assert_eq!(manager.tags[0].end, [81., 43.]);
    windows.project_binding(handle, true, [90., 47.]).unwrap();
    let marker = windows.map_tags.as_ref().unwrap().tags[0];
    assert_eq!(marker.start, [81., 43.]);
    assert_eq!(marker.end, [91., 45.]);
}

#[test]
fn rebinding_one_side_and_detaching_does_not_drop_the_other() {
    let (mut windows, handle) = with_window();
    let first = world_point([0., 4., 0.]);
    let changed = world_point([3., 4., 0.]);
    windows.bind(handle, false, Some(first));
    windows.bind(handle, true, Some(first));
    windows.bind(handle, true, Some(changed));
    assert_eq!(windows.anchors[&handle].simulation, Some(changed));
    assert_eq!(windows.anchors[&handle].renderer, Some(first));
    assert_eq!(windows.map_tags.as_ref().unwrap().tags.len(), 1);
    windows.bind(handle, true, None);
    windows.bind(handle, true, None);
    assert_eq!(windows.anchors[&handle].renderer, Some(first));
    assert!(windows.map_tags.as_ref().unwrap().tags.is_empty());
    windows.bind(handle, false, None);
    windows.bind(u32::MAX, false, Some(first));
    assert!(windows.anchors.is_empty());
}

#[test]
fn object_offsets_follow_motion_and_missing_targets_release_the_simulation_side() {
    let (mut windows, handle) = with_window();
    let binding = Binding {
        target: Target::Object(27, [0., -1., 1.]),
        ..world_point([0.; 3])
    };
    windows.bind(handle, false, Some(binding));
    windows.bind(handle, true, Some(binding));
    let windows = std::sync::Mutex::new(windows);
    let refresh = |position: Option<Vector>| {
        refresh_with(
            &windows,
            true,
            None,
            || Some(view(0.)),
            |guid| {
                assert_eq!(guid, 27);
                assert!(windows.try_lock().is_ok());
                Ok(position.map_or(ObjectPose::Missing, ObjectPose::At))
            },
        )
    };
    assert!(refresh(Some([0., 5., -1.])));
    assert_eq!(
        lock(&windows).window_to_screen(handle, [0.; 2]),
        Some([81., 43.])
    );
    assert!(refresh(Some([1., 5., -1.])));
    assert!(lock(&windows).window_to_screen(handle, [0.; 2]).unwrap()[0] > 81.);
    assert!(refresh_with(
        &windows,
        true,
        None,
        || Some(view(0.)),
        |_| Ok(ObjectPose::NoTransform)
    ));
    assert_eq!(
        lock(&windows).window_to_screen(handle, [0.; 2]),
        Some([1., -2.])
    );
    assert!(!refresh_with(
        &windows,
        true,
        None,
        || Some(view(0.)),
        |_| Err(())
    ));
    assert!(refresh(None));
    let windows = lock(&windows);
    assert!(windows.map_tags.as_ref().unwrap().tags.is_empty());
    assert_eq!(windows.anchors[&handle].renderer, Some(binding));
    assert_eq!(windows.window_to_screen(handle, [0.; 2]), Some([5., 6.]));
}

#[test]
fn rendering_reads_the_last_simulated_displacement_without_stepping_again() {
    let (mut windows, handle) = with_window();
    let binding = world_point([0., 4., 0.]);
    windows.bind(handle, false, Some(binding));
    windows.bind(handle, true, Some(binding));
    windows.project_binding(handle, true, [80., 45.]).unwrap();
    windows.map_tags.as_mut().unwrap().tags[0].displacement = [3.25, -2.75];
    windows.project_binding(handle, true, [80., 45.]).unwrap();
    let marker = windows.map_tags.as_ref().unwrap().tags[0];
    for _ in 0..3 {
        windows
            .project_binding(handle, false, [80.4, 45.4])
            .unwrap();
        assert_eq!(windows.anchors[&handle].origin, Some([85., 41.]));
        let window = &windows.windows[&handle];
        let drawing = windows.local_transform(handle, window, window.actual.unwrap(), None);
        assert_eq!(drawing.point([0.; 3]), [85., 41., 0.]);
        assert_eq!(windows.map_tags.as_ref().unwrap().tags[0], marker);
    }
    assert_eq!(
        windows.window_to_screen(handle, [0.; 2]),
        Some([84.25, 40.25])
    );
}

#[test]
fn rounding_precedes_simulation_displacement_and_follows_render_displacement() {
    let (mut windows, handle) = with_window();
    let binding = Binding {
        round: true,
        ..world_point([0.; 3])
    };
    windows.bind(handle, false, Some(binding));
    windows.bind(handle, true, Some(binding));
    windows.map_tags.as_mut().unwrap().tags[0].displacement = [0.25, 0.5];
    windows.project_binding(handle, true, [80.4, 46.4]).unwrap();
    assert_eq!(windows.map_tags.as_ref().unwrap().tags[0].end, [81., 44.]);
    assert_eq!(
        windows.window_to_screen(handle, [0.; 2]),
        Some([81.25, 44.5])
    );
    windows
        .project_binding(handle, false, [80.4, 46.4])
        .unwrap();
    assert_eq!(windows.anchors[&handle].origin, Some([82., 45.]));
}

#[test]
fn a_lost_render_target_does_not_leave_the_last_origin_on_screen() {
    let (mut windows, handle) = with_window();
    let marker = Binding {
        target: Target::Object(27, [0.; 3]),
        ..world_point([0.; 3])
    };
    windows.bind(
        handle,
        false,
        Some(Binding {
            map_tag: false,
            ..marker
        }),
    );
    let windows = std::sync::Mutex::new(windows);
    let render = |position: Option<Vector>| {
        refresh_with(
            &windows,
            false,
            None,
            || Some(view(0.)),
            |_| Ok(position.map_or(ObjectPose::Missing, ObjectPose::At)),
        )
    };
    assert!(render(Some([0., 4., 0.])));
    assert_eq!(lock(&windows).anchors[&handle].origin, Some([88., 40.]));
    assert!(render(None));
    assert_eq!(lock(&windows).anchors[&handle].origin, None);
    assert!(lock(&windows).anchors[&handle].waiting_for_origin());
    lock(&windows).bind(handle, false, Some(marker));
    assert!(render(None));
    assert_eq!(lock(&windows).anchors[&handle].origin, Some([1., -2.]));
    assert!(!lock(&windows).anchors[&handle].waiting_for_origin());
    assert!(render(Some([0., 4., 0.])));
    assert_eq!(lock(&windows).anchors[&handle].origin, Some([81., 43.]));
}

#[test]
fn an_inactive_window_keeps_its_procedures_until_it_rejoins_the_tree() {
    let (mut windows, handle) = with_window();
    windows.bind(handle, true, Some(world_point([0., 4., 0.])));
    windows.windows.get_mut(&handle).unwrap().attached = false;
    let windows = std::sync::Mutex::new(windows);
    assert!(refresh_with(
        &windows,
        true,
        None,
        || panic!("no active targets"),
        |_| unreachable!()
    ));
    lock(&windows).windows.get_mut(&handle).unwrap().attached = true;
    assert!(refresh_with(
        &windows,
        true,
        None,
        || Some(view(0.)),
        |_| unreachable!()
    ));
    assert_eq!(
        lock(&windows).window_to_screen(handle, [0.; 2]),
        Some([81., 43.])
    );
}

#[test]
fn a_forced_tick_places_a_window_that_was_never_attached_from_its_zero_area() {
    let mut windows = registry();
    windows.configure_tags(settings(), Some(view(0.)));
    let (handle, _) = windows.create(crate::windows::WINDOW_CLASS).unwrap();
    assert_eq!(windows.windows[&handle].actual, None);
    windows.bind(handle, true, Some(world_point([0., 4., 0.])));
    let windows = std::sync::Mutex::new(windows);
    assert!(refresh_with(
        &windows,
        true,
        Some(handle),
        || Some(view(0.)),
        |_| unreachable!()
    ));
    assert_eq!(lock(&windows).anchors[&handle].shift, [81., 43.]);
}

#[test]
fn projection_respects_a_parent_with_different_simulation_and_render_origins() {
    let (mut windows, parent) = with_window();
    let child = windows.add_native(24, 25, false).unwrap();
    let binding = world_point([0., 4., 0.]);
    for handle in [parent, child] {
        windows.bind(handle, true, Some(binding));
        windows.bind(handle, false, Some(binding));
    }
    windows.project_binding(parent, true, [30., 40.]).unwrap();
    windows.project_binding(child, true, [70., 60.]).unwrap();
    assert_eq!(windows.window_to_screen(child, [0.; 2]), Some([71., 58.]));
    windows.project_binding(parent, false, [32., 38.]).unwrap();
    windows.project_binding(child, false, [69., 62.]).unwrap();
    let paint = |handle, parent| {
        let window = &windows.windows[&handle];
        windows.local_transform(handle, window, window.actual.unwrap(), parent)
    };
    let world = paint(parent, None);
    let mut local = paint(child, Some(world));
    local.append(world);
    assert_eq!(local.point([0.; 3]), [70., 60., 0.]);
}

#[test]
fn ordinary_followers_use_window_size_individual_offset_and_optional_rounding() {
    let (mut windows, handle) = with_window();
    let binding = Binding {
        map_tag: false,
        sticky: true,
        round: true,
        ..world_point([0.; 3])
    };
    windows.bind(handle, true, Some(binding));
    windows.project_binding(handle, true, [150., 3.]).unwrap();
    assert_eq!(windows.window_to_screen(handle, [0.; 2]), Some([140., 0.]));
    windows
        .project_binding(handle, true, [20.5, 55.125])
        .unwrap();
    assert_eq!(windows.window_to_screen(handle, [0.; 2]), Some([29., 50.]));
}

#[test]
fn enabling_stickiness_requests_one_immediate_tick_for_both_bindings() {
    let (mut windows, handle) = with_window();
    let binding = world_point([0.; 3]);
    windows.bind(handle, false, Some(binding));
    windows.bind(handle, true, Some(binding));
    assert!(windows.change_sticky(handle, true));
    assert!(!windows.change_sticky(handle, true));
    assert!(windows.map_tags.as_ref().unwrap().tags[0].sticky);
    assert!(windows.anchors[&handle].renderer.unwrap().sticky);
    assert!(!windows.change_sticky(handle, false));
    assert!(!windows.anchors[&handle].simulation.unwrap().sticky);
}

#[test]
fn window_release_removes_both_bindings_and_the_collision_entry() {
    let (mut windows, handle) = with_window();
    let binding = world_point([0.; 3]);
    windows.bind(handle, false, Some(binding));
    windows.bind(handle, true, Some(binding));
    windows
        .windows
        .get_mut(&MAIN_WINDOW)
        .unwrap()
        .children
        .clear();
    windows.windows.get_mut(&handle).unwrap().parent = None;
    windows.release_windows(vec![handle]);
    assert!(!windows.windows.contains_key(&handle));
    assert!(windows.anchors.is_empty());
    assert!(windows.map_tags.unwrap().tags.is_empty());
}

/// The keys move the view in the window only. The scripts keep their pose.
#[test]
#[allow(unsafe_code)]
fn tags_follow_the_view_that_the_player_moves() {
    use crate::saved_camera::{ManualCameraView, ScreenCameraPlanes};
    use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
    use bindings::refresh_of;

    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let world = oh_world::native_objects::NativeObjects::from_saved([]).unwrap();
    let _mounted =
        SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None).unwrap();
    let script = view(0.);
    camera::set_position_and_target(script.eye, script.target);
    let show = |pose: Option<SavedCameraView>| {
        let shown = pose.map(|pose| ManualCameraView {
            frustum: ScreenCameraPlanes {
                planes: [[0., 0., -1., 0.]; 6],
            },
            pose,
            raised: Default::default(),
        });
        let shown = shown.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: the setter borrows the view for this call only.
        let status = unsafe { camera::openhood_set_manual_camera_v3(shown) };
        assert_eq!(status, 1);
    };

    let (mut registry, handle) = with_window();
    let place = [1., 4., 0.];
    registry.bind(handle, true, Some(world_point(place)));
    let windows = Mutex::new(registry);
    // The simulated place. The window is drawn anew only when it changes.
    let tick = || {
        update_camera_of(&windows);
        assert!(refresh_of(&windows, true, None));
        let registry = lock(&windows);
        registry.window_to_screen(handle, [0.; 2]).unwrap()
    };
    let expected = |pose| {
        let screen = lock(&windows).screen().unwrap();
        let aspect = crate::device_config::render_size().map(|[w, h]| w as f32 / h as f32);
        let point = Frame::from_view(pose)
            .unwrap()
            .project(place, screen, aspect);
        [point[0] + 1., point[1] - 2.]
    };
    let near = |a: Point, b: Point| (0..2).all(|i| (a[i] - b[i]).abs() < 1e-3);

    let start = tick();
    assert!(near(start, expected(script)), "{start:?}");
    for x in [2., 40.] {
        show(Some(view(x)));
        let moved = tick();
        assert!(near(moved, expected(view(x))), "{moved:?} at {x}");
        assert!(!near(moved, start));
        assert_eq!(tick(), moved, "a standing view moves nothing");
        assert_eq!(camera::view(), Some(script), "the scripts keep their pose");
    }
    // The camera of the tags has moved too: it decides which of them show.
    let clip = Some([1., 30.]);
    assert_eq!(lock(&windows).tag_visible([40., 4., 0.], clip), Some(true));
    assert_eq!(lock(&windows).tag_visible(place, clip), Some(false));
    show(None);
    assert_eq!(tick(), start);
}
