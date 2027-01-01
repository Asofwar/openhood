use super::*;
use crate::saved_camera::ManualCameraView;
use crate::saved_native_reader::{
    camera::{
        self, object_on_screen, openhood_set_manual_camera_v1, openhood_set_manual_camera_v3,
        set_position_and_target, tests::object,
    },
    can_post_load, SavedNativeReader, SavedPlacedLocation, READERS, TEST_WORLD,
};
use oh_world::native_objects::{NativeGroupFrame, NativeLocation, NativeObjects};

const RULES: &str = "option DrawDistance
    setting $High
    prop $ConfigGroup ClipPlaneDistances 1, 2, 500, 900
    prop $ConfigGroup ClipPlaneExponent 2
    prop $ConfigGroup ClipPlaneZoomClose 10
    prop $ConfigGroup ClipPlaneZoomDistant 20
    prop $ConfigGroup ClipPlaneMapViewDistances 8, 1200
end";
const CAMERA: SavedCameraView = SavedCameraView {
    eye: [0.; 3],
    target: [0., 0., -10.],
};

pub(super) fn projection() -> Projection {
    Projection::parse(
        "[options]\nresolution=1600 800 60\ndrawdistance=3",
        "",
        RULES,
    )
    .unwrap()
}

#[test]
fn cas_frustum_preserves_roll_and_uses_its_own_clip_planes() {
    let camera = projection()
        .frustum_lens(
            CAMERA,
            true,
            [0.; 2],
            std::f32::consts::FRAC_PI_2,
            Some(([1., 0., 0.], [0.5, 7.])),
        )
        .unwrap();
    let sees = |center| {
        Sphere {
            center,
            radius: 0.01,
        }
        .intersects(camera)
    };
    assert!(sees([0., 1.5, -2.]));
    assert!(!sees([1.5, 0., -2.]));
    assert!(!sees([0., 0., -0.25]));
    assert!(!sees([0., 0., -8.]));
}

fn mount(
    objects: impl IntoIterator<Item = NativeObjectState>,
) -> anyhow::Result<SavedNativeReader> {
    let world = NativeObjects::from_saved(objects)?;
    let mounted = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .camera_visibility
        .projection = Some(projection());
    Ok(mounted)
}

fn steering(guid: u64) -> Result<bool, Unsupported> {
    camera::steering_visible(READERS.lock().unwrap().active.as_ref().unwrap(), guid)
}

#[test]
fn all_six_tangent_planes_include_the_sphere() {
    let view = ScreenCameraPlanes {
        planes: [
            [1., 0., 0., 4.],
            [-1., 0., 0., 4.],
            [0., 1., 0., 4.],
            [0., -1., 0., 4.],
            [0., 0., 1., 4.],
            [0., 0., -1., 4.],
        ],
    };
    for axis in 0..3 {
        for sign in [-1., 1.] {
            let mut sphere = Sphere {
                center: [0.; 3],
                radius: 1.,
            };
            sphere.center[axis] = sign * 5.;
            assert!(sphere.intersects(view));
            sphere.center[axis] = sign * 5.001;
            assert!(!sphere.intersects(view));
        }
    }
}

#[test]
fn bounds_use_the_midpoint_and_only_nonnegative_half_extents() {
    let sphere = Sphere::from_bounds([10., 20., 30.], [[-2., 5., 2.], [4., -1., 10.]]);
    assert_eq!(sphere.center, [11., 22., 36.]);
    assert_eq!(sphere.radius, 5.);
    // The box of a model without geometry leaves the object's own point.
    let empty = Sphere::from_bounds([10., 20., 30.], [[f32::MAX; 3], [f32::MIN; 3]]);
    assert_eq!((empty.center, empty.radius), ([10., 20., 30.], 0.));
    let mut unit = Sphere {
        center: [1., 0., 0.],
        radius: 0.01,
    };
    assert!(unit.in_steering_range([0.; 3]));
    unit.center[0] += 0.001;
    assert!(!unit.in_steering_range([0.; 3]));
    unit.radius = 0.009;
    assert!(!unit.in_steering_range(unit.center));
}

#[test]
fn projection_offset_moves_both_side_planes_at_unit_depth() {
    let shifted = projection().frustum(CAMERA, false, [0.1, -0.05]).unwrap();
    for (center, expected) in [
        ([5., 0., -10.], true),
        ([-4., 0., -10.], false),
        ([0., -2.5, -10.], true),
        ([0., 2., -10.], false),
    ] {
        assert_eq!(Sphere { center, radius: 0. }.intersects(shifted), expected);
    }
}

#[test]
fn projection_tracks_focus_aspect_and_explicit_map_mode() {
    let projection = projection();
    let visible = |camera, map, center| {
        let frustum = projection.frustum(camera, map, [0.; 2]).unwrap();
        Sphere { center, radius: 0. }.intersects(frustum)
    };
    for center in [
        [4.14, 0., -10.],
        [-4.14, 0., -10.],
        [0., 2.07, -10.],
        [0., -2.07, -10.],
    ] {
        assert!(visible(CAMERA, false, center));
        assert!(!visible(CAMERA, false, [center[0], center[1], -9.9]));
    }
    assert!(visible(CAMERA, false, [0., 0., -1.]));
    assert!(!visible(CAMERA, true, [0., 0., -1.]));
    assert!(visible(CAMERA, false, [0., 0., -500.]));
    assert!(!visible(CAMERA, false, [0., 0., -501.]));
    assert!(visible(CAMERA, true, [0., 0., -1200.]));
    let mut overhead = SavedCameraView {
        eye: [12., 30., 2.],
        target: [12., 15., 2.],
    };
    assert!(visible(overhead, false, [12., -570., 2.]));
    assert!(!visible(overhead, false, [12., -571., 2.]));
    overhead.target = overhead.eye;
    assert!(projection.frustum(overhead, false, [0.; 2]).is_none());
}

#[test]
fn world_points_use_the_screen_frustum_without_the_steering_cutoff() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let _mounted = mount([])?;
    let query = |center, radius| {
        let readers = READERS.lock().unwrap();
        camera::sphere_on_screen(readers.active.as_ref().unwrap(), center, radius)
    };
    assert_eq!(query([0., 0., -400.], 1.), Ok(false));
    set_position_and_target(CAMERA.eye, CAMERA.target);
    assert_eq!(query([0., 0., -400.], 1.), Ok(true));
    assert_eq!(query([0., 0., -501.], 1.), Ok(true));
    assert_eq!(query([0., 0., -501.], 0.), Ok(false));
    // The body of a model without geometry reaches infinitely far: every
    // place is on screen, even one behind the camera.
    assert_eq!(query([0., 0., 900.], f32::INFINITY), Ok(true));
    assert_eq!(query([0., 0., -501.], f32::NAN), Err(Unsupported));
    assert_eq!(query([0., 0., -501.], -1.), Err(Unsupported));
    assert_eq!(query([0., f32::NAN, -400.], 1.), Err(Unsupported));
    Ok(())
}

#[test]
fn the_two_queries_use_different_radii_and_distance_filters() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut model = object(15, Some([0., 0., -260.]));
    model.spatial.model = true;
    let mounted = mount([
        object(11, Some([6., 0., -10.])),
        object(12, Some([0., 0., -300.])),
        object(13, Some([0., 0., -301.])),
        object(14, Some([0., 0., -260.])),
        model,
    ])?;
    assert_eq!(steering(11), Ok(false));
    set_position_and_target(CAMERA.eye, CAMERA.target);
    assert_eq!(object_on_screen(11), 0);
    assert_eq!(steering(11), Ok(true));
    assert_eq!(steering(12), Ok(true));
    assert_eq!(steering(13), Ok(false));
    assert_eq!(object_on_screen(13), 1);
    assert_eq!(steering(14), Ok(true));
    assert_eq!(steering(15), Ok(false));
    assert_eq!(object_on_screen(15), 1);
    assert_eq!(steering(16), Ok(false));
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
#[allow(unsafe_code)]
fn manual_view_changes_screen_only_and_clears_to_the_updated_pose() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mounted = mount([
        object(11, Some([0., 0., -10.])),
        object(12, Some([0., 0., 10.])),
        object(13, Some([10., 0., 0.])),
    ])?;
    set_position_and_target(CAMERA.eye, CAMERA.target);
    let manual = projection()
        .frustum(
            SavedCameraView {
                eye: [0.; 3],
                target: [0., 0., 1.],
            },
            false,
            [0.; 2],
        )
        .unwrap();
    assert_eq!(object_on_screen(11), 1);
    assert_eq!(object_on_screen(12), 0);
    assert_eq!(unsafe { openhood_set_manual_camera_v1(&manual) }, 1);
    assert_eq!(camera::target(), CAMERA.target);
    let mut invalid = manual;
    invalid.planes[0][0] = f32::NAN;
    assert_eq!(unsafe { openhood_set_manual_camera_v1(&invalid) }, 0);
    assert_eq!(object_on_screen(11), 0);
    assert_eq!(object_on_screen(12), 1);
    assert_eq!(steering(11), Ok(true));
    assert_eq!(steering(12), Ok(false));
    set_position_and_target(CAMERA.eye, [10., 0., 0.]);
    assert_eq!(steering(13), Ok(true));
    assert_eq!(object_on_screen(13), 0);
    assert_eq!(
        unsafe { openhood_set_manual_camera_v1(std::ptr::null()) },
        1
    );
    assert_eq!(object_on_screen(13), 1);
    assert_eq!(object_on_screen(12), 0);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
#[allow(unsafe_code)]
fn manual_frame_is_atomic_and_preserves_the_script_pose() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mounted = mount([object(11, Some([0., 0., -10.]))])?;
    let pose = SavedCameraView {
        eye: [3., 2., 1.],
        target: [3., 2., 18.],
    };
    let manual = ManualCameraView {
        pose,
        frustum: projection().frustum(pose, false, [0.; 2]).unwrap(),
        raised: Default::default(),
    };
    // SAFETY: the setter borrows these stack values for this call only.
    let publish = |view: &ManualCameraView| unsafe { openhood_set_manual_camera_v3(view) };
    assert_eq!(publish(&manual), 1);
    assert_eq!(camera::target(), pose.target);
    assert_eq!(camera::view(), None);
    set_position_and_target(CAMERA.eye, CAMERA.target);
    assert_eq!(camera::view(), Some(CAMERA));
    assert_eq!(camera::position(), pose.eye);
    assert_eq!(camera::zoom(), 17.);
    assert_eq!(camera::lod_interest_position(), pose.target);
    assert_eq!(object_on_screen(11), 0);
    let mut invalid = manual;
    invalid.pose.target = invalid.pose.eye;
    assert_eq!(publish(&invalid), 0);
    invalid.pose.target[0] = f32::INFINITY;
    assert_eq!(publish(&invalid), 0);
    invalid.pose = CAMERA;
    invalid.frustum.planes[0][0] = f32::NAN;
    assert_eq!(publish(&invalid), 0);
    assert_eq!(camera::target(), pose.target);
    assert_eq!(object_on_screen(11), 0);
    assert_eq!(
        unsafe { openhood_set_manual_camera_v3(std::ptr::null()) },
        1
    );
    assert_eq!(camera::target(), CAMERA.target);
    assert_eq!(object_on_screen(11), 1);
    assert!(can_post_load(mounted.handle()));
    drop(mounted);
    assert_eq!(publish(&manual), 0);
    assert_eq!(camera::target(), [0.; 3]);
    Ok(())
}

#[test]
fn flagged_locations_use_their_lot_frame_only_for_steering() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = object(11, Some([10., 0., 0.]));
    state.group = 2;
    state.group_heading = std::f32::consts::FRAC_PI_2;
    state.group_origin = [0., 1., 0.];
    state.destination_frame = Some(NativeGroupFrame {
        origin: state.group_origin,
        heading: state.group_heading,
    });
    state.location = Some(NativeLocation {
        flags: 0x1000,
        x: 10.,
        z: 0.,
        level: 0,
    });
    let mounted = mount([state])?;
    set_position_and_target(CAMERA.eye, CAMERA.target);
    assert_eq!(steering(11), Ok(false));
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .locations
        .insert(
            11,
            SavedPlacedLocation {
                lot: 2,
                level: 0,
                room: None,
            },
        );
    assert_eq!(steering(11), Ok(true));
    assert_eq!(object_on_screen(11), 0);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn tag_camera_uses_ordinary_distant_planes_before_a_pose_and_in_map_mode() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let mounted = mount([])?;
    assert_eq!(camera::distant_clip_planes(), Some([2., 900.]));
    set_position_and_target(CAMERA.eye, CAMERA.target);
    READERS.lock().unwrap().active.as_mut().unwrap().camera_map = true;
    assert_eq!(camera::distant_clip_planes(), Some([2., 900.]));
    drop(mounted);
    assert_eq!(camera::distant_clip_planes(), None);
    Ok(())
}

#[test]
fn missing_projection_is_unsupported_only_when_a_real_view_is_needed() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        Projection::parse("[options]\nresolution=800 0 60\ndrawdistance=3", "", RULES).is_none()
    );
    assert!(Projection::parse("[options]\nresolution=800 600 60", "", RULES).is_none());
    let mounted = mount([object(11, Some([0., 0., -4.]))])?;
    set_position_and_target(CAMERA.eye, CAMERA.target);
    assert_eq!(object_on_screen(11), 1);
    READERS.lock().unwrap().active.as_mut().unwrap().camera_map = true;
    assert_eq!(object_on_screen(11), 0);
    assert_eq!(steering(11), Ok(false));
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .camera_visibility
        .projection = None;
    assert_eq!(object_on_screen(12), 0);
    assert!(can_post_load(mounted.handle()));
    assert_eq!(steering(11), Err(Unsupported));
    assert_eq!(object_on_screen(11), 0);
    assert!(!can_post_load(mounted.handle()));
    Ok(())
}

impl Visibility {
    pub(in crate::saved_native_reader) fn test_view(&mut self) {
        self.projection = Some(projection());
    }

    /// The options of a player folder can supply a projection at the mount.
    pub(in crate::saved_native_reader) fn test_no_view(&mut self) {
        self.projection = None;
    }
}
