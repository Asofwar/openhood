use super::*;
use crate::saved_camera::{
    CameraBoundsV5, CameraRaise, ManualCameraView, SavedCameraScene, SavedCameraView,
    ScreenCameraPlanes,
};
use crate::{
    resources::managed_key_bytes,
    route_search::{geometry::tests::Fixture, world_lot::tests::lot_package},
    save_resource_scope::{active_package, mount_saved_world},
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{display_level, SavedNativeReader, TEST_WORLD},
    saved_world_routing::routing_fixture,
};
use oh_dbpf::PackageWriter;
use oh_world::native_objects::NativeObjects;

const ID: u64 = 0x77;

mod removal;

fn words(input: &[u32]) -> Vec<u8> {
    input.iter().flat_map(|n| n.to_le_bytes()).collect()
}

fn package(kind: u32) -> Result<Package> {
    let source = lot_package(0., [0; 2]);
    let mut data = PackageWriter::new();
    for entry in source.entries() {
        data.add(entry.tgi, &source.read(entry)?, false)?;
    }
    let style = key(ID, types::ROOF_STYLE);
    let mut keys = vec![3, 0, 0];
    keys.extend(2_u32.to_le_bytes());
    for (index, item) in [(0_u16, key(0, 0)), (2, style)] {
        keys.extend(managed_key_bytes(Some(item)));
        keys.extend(index.to_le_bytes());
    }
    keys.extend([4, 3, 2, 1]);
    data.add(key(ID, types::LOT_KEYS), &keys, false)?;
    let product = words(&[2, 24, 0, kind, 0, 0, 0.5_f32.to_bits(), 0]);
    data.add(style, &product, false)?;
    let mut roof = words(&[4, 0, 0.5_f32.to_bits(), 0x9876_5432]);
    roof.push(1);
    roof.extend(words(&[
        1,
        73,
        1_f32.to_bits(),
        0,
        1,
        2_f32.to_bits(),
        1_f32.to_bits(),
        1,
    ]));
    roof.extend(2_u16.to_le_bytes());
    roof.extend(0.5_f32.to_le_bytes());
    data.add(key(ID, types::LOT_ROOF), &roof, true)?;
    Ok(Package::from_bytes(data.finish()?)?)
}

fn with_world(kind: u32, test: impl FnOnce(&Package) -> Result<()>) -> Result<()> {
    with_package(package(kind)?, test)
}

fn with_package(package: Package, test: impl FnOnce(&Package) -> Result<()>) -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let original = Arc::new(package);
    let _mount = mount_saved_world(original.clone(), None, None)?;
    let mut routing = routing_fixture(0, false);
    routing.extents = Some([0., 0., 16., 16.]);
    let mut location = Fixture::on_floor(0).bytes();
    location[20..28].copy_from_slice(&ID.to_le_bytes());
    routing
        .lots
        .push(oh_formats::lot_routing::parse(&location)?.placement());
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![SavedLotBinding {
            id: ID,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        Some(routing),
    )?;
    // Another test may have left levels of the same lot; a load drops them.
    display_levels::reset();
    display_levels::set_active(ID);
    let result = test(&original);
    display_levels::reset();
    result?;
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_hidden_mesh_still_has_a_surface_and_does_not_change_another_lot() -> Result<()> {
    with_world(5, |_| {
        assert!(visible(ID));
        assert!(!visible(999));
        assert!(has_any(ID));
        assert!(adjustable(ID));
        assert!(!has_fixed());
        assert!(!has_pagoda());
        show(ID, false);
        assert!(!visible(ID));
        assert_eq!(oh_lot_roof_draw_v1(ID), 0);
        assert!(at_position([0.5, 200., 0.5]));
        assert!(!at_position([0.49, 0., 0.5]));
        assert!(at_position([1., -100., 0.5]));
        show(ID, true);
        assert_eq!(oh_lot_roof_draw_v1(ID), 1);
        display_levels::set_active(999);
        edit::set_angle(69);
        edit::set_curve(7);
        assert_eq!((edit::angle(), edit::curve()), (45, 2));
        assert_eq!(edit::style(999, true), [0; 16]);
        assert!(!has_any(999));
        assert!(!allowed(999, false));
        assert!(!allowed(999, true));
        display_levels::set_active(ID);
        assert_eq!((edit::angle(), edit::curve()), (45, 0));
        Ok(())
    })
}

#[test]
fn a_roof_whose_product_is_missing_is_a_gable() -> Result<()> {
    let source = package(5)?;
    let mut data = PackageWriter::new();
    for entry in source.entries() {
        let mut tgi = entry.tgi;
        if tgi.type_id == types::ROOF_STYLE {
            tgi.instance = u64::MAX;
        }
        data.add(tgi, &source.read(entry)?, false)?;
    }
    let gable = words(&[2, 24, 0, 1, 0, 0, 0.5_f32.to_bits(), 0]);
    data.add(key(0xA4A4_0594_A5F2_C200, types::ROOF_STYLE), &gable, false)?;
    let package = Package::from_bytes(data.finish()?)?;
    let roof = read(&package, ID)?.context("roof")?;
    let kinds: Vec<_> = shapes(&package, ID, &roof)
        .iter()
        .map(|shape| shape.kind)
        .collect();
    assert_eq!(kinds, [1]);
    Ok(())
}

#[test]
fn auto_style_uses_a_distinct_ordinal_and_never_rewrites_a_piece_key() -> Result<()> {
    with_world(5, |original| {
        let default = edit::style(ID, true);
        assert_eq!(
            crate::resources::managed_key(default).type_id,
            types::ROOF_STYLE
        );
        assert_eq!(edit::style(ID, false), [0; 16]);
        let custom = managed_key_bytes(Some(Tgi {
            type_id: types::ROOF_STYLE,
            group: 7,
            instance: u64::MAX,
        }));
        edit::set_style(ID, custom);
        auto_roof(ID);
        assert_eq!(edit::style(ID, false), custom);
        assert_eq!(edit::style(ID, true), default);
        let snapshot = active_package()?.unwrap();
        let roof = read(&snapshot, ID)?.unwrap();
        assert_eq!(roof.pieces.len(), 1);
        assert_eq!(roof.pieces[0].shape_ref, 2);
        let bytes = saved_resource(&snapshot, key(ID, types::LOT_KEYS))?.unwrap();
        let table = lot::parse_key_table(&bytes)?;
        assert_eq!(table.keys.len(), 3);
        assert_eq!(table.keys[&2], key(ID, types::ROOF_STYLE));
        assert_eq!(table.tail, &[4, 3, 2, 1]);
        assert_eq!(read(original, ID)?.unwrap().material_refs[1], 0);
        edit::set_style(ID, [0; 16]);
        assert_eq!(edit::style(ID, false), [0; 16]);
        Ok(())
    })
}

#[test]
fn pitch_and_curve_edit_the_active_construction_and_remove_updates_the_top_level() -> Result<()> {
    with_world(5, |original| {
        let copy = |revision: u64, rises: &mut [f32; 2], curve: &mut u32| {
            let ids = [73_u32, 999];
            let mut erased = [0; 1];
            let tiles = [[1, 0, 0]];
            let target = crate::lot_focus::RoofBuffersV1 {
                count: ids.len(),
                ids: ids.as_ptr(),
                rises: rises.as_mut_ptr(),
                curve,
                floor_count: tiles.len(),
                floor_tiles: tiles.as_ptr(),
                erased: erased.as_mut_ptr(),
            };
            // SAFETY: both arrays are disjoint, live and equally sized.
            // The separate ordinal is exclusively borrowed for this call.
            #[allow(unsafe_code)]
            unsafe {
                oh_copy_roof_rises_v1(ID, revision, &target)
            }
        };
        let mut heights = [-1.; 2];
        let mut curve = 9;
        assert_eq!(copy(0, &mut heights, &mut curve), 0);
        assert_eq!(curve, 9);
        assert_eq!(heights, [-1.; 2]);
        let peak = highest_point(ID).unwrap();
        edit::set_angle(80);
        assert_eq!(edit::angle(), 75);
        assert!(highest_point(ID).unwrap() > peak);
        let first = copy(0, &mut heights, &mut curve);
        assert_eq!(curve, 0);
        assert!((1..u64::MAX).contains(&first));
        assert!(heights[0] > 0.5);
        assert_eq!(heights[1], -1.);
        heights.fill(-1.);
        assert_eq!(copy(first, &mut heights, &mut curve), first);
        assert_eq!(heights, [-1.; 2]);
        edit::set_angle(1);
        assert_eq!(edit::angle(), 15);
        edit::set_curve(3);
        assert_eq!(edit::curve(), 3);
        let snap = active_package()?.unwrap();
        let raw = saved_resource(&snap, key(ID, types::LOT_ROOF))?.unwrap();
        assert_eq!(&raw[..4], &5_u32.to_le_bytes());
        assert_eq!(&raw[16..20], &0x9876_5432_u32.to_le_bytes());
        assert_eq!(read(&snap, ID)?.unwrap().pieces[0].id, 73);
        display_level::roof_up(ID);
        assert_eq!(
            &display_level::display_level_info(ID)[..4],
            &2_i32.to_le_bytes()
        );
        edit::remove_all(ID);
        assert!((first + 1..u64::MAX).contains(&copy(first, &mut heights, &mut curve)));
        assert_eq!(curve, 3);
        assert_eq!(heights, [-1.; 2]);
        assert!(!has_any(ID));
        assert!(!at_position([1., 0., 0.5]));
        assert_eq!(highest_point(ID), None);
        assert_eq!(oh_lot_roof_draw_v1(ID), 0);
        assert!(visible(ID));
        assert_eq!(
            &display_level::display_level_info(ID)[..4],
            &1_i32.to_le_bytes()
        );
        assert_eq!(read(original, ID)?.unwrap().pieces.len(), 1);
        assert_eq!(read(&snap, ID)?.unwrap().pieces.len(), 1);
        assert_eq!(edit::curve(), 3);
        assert_eq!(points::random_values(ID, 3)?, Some(Vec::new()));
        Ok(())
    })
}

#[test]
fn a_shown_level_is_announced_as_the_original_does() -> Result<()> {
    use crate::script_events::take_lot_events;
    let changed = [(68, ID, 0)];
    with_world(0, |_| {
        display_level::set_display_level(ID, 0);
        take_lot_events();
        display_level::set_display_level(ID, 0);
        assert!(take_lot_events().is_empty(), "the level is already shown");
        display_level::set_display_level(ID, 1);
        assert_eq!(take_lot_events(), changed);
        display_level::roof_up(ID);
        assert_eq!(take_lot_events(), changed);
        display_level::roof_up(ID);
        assert!(take_lot_events().is_empty(), "everything is already shown");
        display_level::change_display_level(ID, false);
        assert_eq!(take_lot_events(), changed);
        // A step past the end leaves the level and is still announced.
        display_level::change_display_level(ID, true);
        display_level::change_display_level(ID, true);
        assert_eq!(take_lot_events(), [changed[0]; 2]);
        // An unknown lot has no level to change.
        display_level::set_display_level(999, 1);
        display_level::change_display_level(999, true);
        display_level::roof_up(999);
        assert!(take_lot_events().is_empty());
        Ok(())
    })
}

#[test]
fn request_status_is_distinct_from_the_number_of_returned_triples() -> Result<()> {
    with_world(5, |_| {
        assert_eq!(points::random_values(ID, 0)?, Some(Vec::new()));
        assert_eq!(points::random_values(999, 4)?, None);
        assert_eq!(points::projected_values(ID, &[])?, None);
        let values = points::random_values(ID, 8)?.unwrap();
        assert_eq!(values.len(), 24);
        for p in values.chunks_exact(3) {
            let [x, y, z] = [p[0], p[1], p[2]].map(f32::from_bits);
            assert!((0.5..=2.).contains(&x));
            assert!((0.0..=1.5).contains(&z));
            assert!(y.is_finite() && y >= 8.);
        }
        let input = [1., 0., 0.5, 1., 20., 0.5, 0.25, 1., 0.25, 3., 0., 0., 99.];
        let output = points::projected_values(ID, &input)?
            .unwrap()
            .into_iter()
            .map(f32::from_bits)
            .collect::<Vec<_>>();
        assert_eq!(output.len(), 12);
        assert!((output[1] - 8.08).abs() < 1e-5);
        assert_eq!(&output[3..6], &input[3..6]);
        assert_eq!(&output[6..9], &[0.25, 8., 0.25]);
        assert_eq!(&output[9..12], &input[9..12]);
        Ok(())
    })
}

#[test]
fn fixed_and_curved_kinds_overlapping_groups_are_not_interchangeable() -> Result<()> {
    assert!(fixed(29) && pagoda(29));
    assert!(fixed(30) && !pagoda(30));
    assert!(!fixed(18) && pagoda(18));
    with_world(8, |_| {
        assert!(has_fixed());
        assert!(!adjustable(ID));
        assert!(!has_pagoda());
        Ok(())
    })?;
    with_world(18, |_| {
        assert!(!has_fixed());
        assert!(has_pagoda());
        assert!(adjustable(ID));
        Ok(())
    })
}

#[test]
#[allow(unsafe_code)]
fn original_array_exports_borrow_seeds_and_replace_only_a_produced_result() -> Result<()> {
    use crate::native::safearray;
    use std::ffi::c_void;

    struct Slot(*mut c_void);
    impl Slot {
        fn address(&mut self) -> *mut c_void {
            std::ptr::addr_of_mut!(self.0).cast()
        }
        fn values(&self) -> Vec<f32> {
            // SAFETY: fixtures allocate live VT_R4 descriptors.
            unsafe { safearray::read::<f32>(self.0) }.unwrap().unwrap()
        }
    }
    impl Drop for Slot {
        fn drop(&mut self) {
            // SAFETY: the slot still owns its latest descriptor.
            unsafe { safearray::destroy(self.0) };
        }
    }

    with_world(5, |_| {
        let mut input = Slot(safearray::allocate(&[1_f32, 0., 0.5])?);
        let mut output = Slot(safearray::allocate(&[99_f32])?);
        let old = output.0;
        // SAFETY: all calls below use live ref slots of the declared type.
        unsafe {
            assert_eq!(points::raw_random(ID, 0, output.address()), 1);
            assert_eq!(output.0, old);
            assert_eq!(points::raw_above(999, input.address(), output.address()), 0);
            assert_eq!(output.0, old);
            assert_eq!(points::raw_above(ID, input.address(), output.address()), 1);
            assert_eq!(input.values(), [1., 0., 0.5]);
            let result = output.values();
            assert_eq!(result.len(), 3);
            assert!((result[1] - 8.08).abs() < 1e-5);
            assert_eq!(points::raw_random(ID, 4, output.address()), 1);
            assert_eq!(output.values().len(), 12);
            let same_slot = input.address();
            assert_eq!(points::raw_above(ID, same_slot, same_slot), 1);
            assert_eq!(input.values(), result);
            let mut tail = Slot(safearray::allocate(&[1_f32, 0.])?);
            assert_eq!(points::raw_above(ID, tail.address(), output.address()), 1);
            assert!(output.values().is_empty());
            let mut bad = Slot(safearray::allocate(&[1_u32, 0, 0])?);
            assert_eq!(points::raw_above(ID, bad.address(), output.address()), 0);
            assert!(output.values().is_empty());
        }
        Ok(())
    })
}

/// The time portal stands beside a house: the scripts name only its place, and
/// the camera comes to rest where the roof is.
#[test]
fn a_camera_that_ends_in_a_shown_roof_goes_up_above_it() -> Result<()> {
    use crate::saved_native_reader::camera;
    with_world(5, |_| {
        tune_camera();
        let step = |millis: u16| camera_step(f32::from(millis) / 1000.);
        let above_roof = |eye: [f32; 3]| {
            let readers = READERS.read().unwrap();
            let roof = camera::roof::under(readers.active.as_ref().unwrap(), eye);
            roof.map(|roof| roof - eye[1])
        };
        display_level::set_display_level(ID, 0);
        camera::set_position_and_target([9., 0.7, 1.], [12., 0., 1.]);
        // The lot shows its ground floor, so the roof is not in the way.
        camera::travel::request(None, [4., 0., 1.], 0.2, true);
        step(100);
        step(200);
        let low = camera::position();
        assert!((low[0] - 1.).abs() < 0.01, "{low:?}");
        assert_eq!(above_roof(low), None);

        display_level::roof_up(ID);
        assert!(above_roof(low).unwrap() > 0., "the eye is in the roof");
        step(20);
        let first = camera::position();
        assert!(above_roof(first).unwrap() + 0.5 < 0.001, "{first:?}");
        for _ in 0..500 {
            step(20);
        }
        let (eye, target) = (camera::position(), camera::target());
        // On a lot the target itself keeps the distance to the roof.
        assert!((above_roof(target_over(eye, target)).unwrap() + 0.5).abs() < 0.001);
        assert_eq!([eye[0], eye[2]], [low[0], low[2]]);
        assert!((eye[1] - target[1] - 0.7).abs() < 0.001);

        // The same order again leads to the same view.
        camera::travel::request(None, [4., 0., 1.], 0.2, true);
        step(100);
        step(200);
        assert!((camera::position()[1] - eye[1]).abs() < 0.001);

        display_level::set_display_level(ID, 0);
        for _ in 0..500 {
            step(20);
        }
        assert!((camera::position()[1] - low[1]).abs() < 0.001);
        Ok(())
    })
}

fn tune_camera() {
    let mut tuning = vec![0.; 95];
    tuning[46] = 0.5;
    tuning[49..53].copy_from_slice(&[2., 6., 16., 80.]);
    tuning[57..61].fill(45.);
    tuning[61..65].fill(-80.);
    (tuning[71], tuning[72], tuning[90]) = (30., 10., 0.3);
    tuning[78] = 1000.;
    (tuning[88], tuning[89]) = (0.6, 1.);
    crate::saved_native_reader::camera::load_tuning(0, Some(Some(tuning)), 1);
}

fn camera_step(seconds: f32) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    crate::saved_native_reader::camera::controller::advance(reader, seconds, [0.; 2]);
}

#[allow(unsafe_code)]
fn camera_scene() -> SavedCameraScene {
    let mut scene = SavedCameraScene::default();
    // SAFETY: the getter writes one scene.
    let status =
        unsafe { crate::saved_native_reader::camera::openhood_get_saved_camera_v10(&mut scene) };
    assert_eq!(status, 1);
    scene
}

/// The pose without the height that the roof added, as the window takes it.
fn rest(scene: &SavedCameraScene) -> SavedCameraView {
    let mut pose = scene.view.optics.pose;
    pose.eye[1] -= scene.raised.height;
    pose.target[1] -= scene.raised.height;
    pose
}

/// The window takes the view over, during the move too, and gives it back.
#[test]
#[allow(unsafe_code)]
fn the_height_for_a_roof_stays_apart_from_the_view_of_the_player() -> Result<()> {
    use crate::saved_native_reader::{ambience::openhood_camera_bounds_v5, camera};
    with_world(5, |_| {
        tune_camera();
        let go = || {
            camera::set_position_and_target([1., 0.7, 1.], [4., 0., 1.]);
            assert_eq!(camera_scene().raised, CameraRaise::default());
            camera::travel::request(None, [4.5, 0., 1.], 0.2, true);
            [(); 200].map(|()| {
                camera_step(0.02);
                rest(&camera_scene()).target[1]
            })
        };
        display_level::set_display_level(ID, 0);
        let plain = go();
        assert_eq!(camera_scene().raised, CameraRaise::default());
        display_level::roof_up(ID);
        // The move itself is the same with the roof and without it.
        for (roofed, plain) in go().into_iter().zip(plain) {
            assert!((roofed - plain).abs() < 0.002, "{roofed} {plain}");
        }
        let scene = camera_scene();
        let low = rest(&scene);
        let ground = low.target[1];
        assert!(scene.raised.height > 0.1, "{scene:?}");
        // The window asks for the same height, so nothing jumps.
        let mut bounds = CameraBoundsV5::default();
        assert_eq!(openhood_camera_bounds_v5(Some(&low), Some(&mut bounds)), 1);
        assert!((bounds.roof - scene.raised.height).abs() < 0.002);

        // The player turned the view, and a command of the scripts goes on
        // from it. The height still ends together with the roof.
        let mut pose = scene.view.optics.pose;
        pose.target[2] += 0.5;
        let manual = ManualCameraView {
            frustum: ScreenCameraPlanes {
                planes: [[0., 0., -1., 0.]; 6],
            },
            pose,
            raised: scene.raised,
        };
        // SAFETY: the setter borrows the view for this call only.
        unsafe { camera::openhood_set_manual_camera_v3(&manual) };
        camera::travel::request(None, [5., 0., 1.], 0.2, true);
        // SAFETY: a null view ends the camera of the window.
        unsafe { camera::openhood_set_manual_camera_v3(std::ptr::null()) };
        camera_step(0.02);
        let height = rest(&camera_scene()).target[1];
        assert!((height - ground).abs() < 0.002, "{height} {ground}");
        display_level::set_display_level(ID, 0);
        for _ in 0..500 {
            camera_step(0.02);
        }
        assert_eq!(camera_scene().raised, CameraRaise::default());
        let height = camera::target()[1];
        assert!((height - ground).abs() < 0.002, "{height} {ground}");
        Ok(())
    })
}

#[test]
fn a_followed_object_takes_the_camera_over_the_edge_of_a_roof_without_a_jump() -> Result<()> {
    use crate::saved_native_reader::camera;
    with_world(5, |_| {
        tune_camera();
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.world = NativeObjects::from_saved([camera::tests::object(11, Some([0.; 3]))])?;
        }
        let walk = |x: f32| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.camera_follow.as_mut().unwrap().offset = [x, 0., 1.];
        };
        let go = || {
            camera::set_position_and_target([-5., 0.7, 1.], [-2., 0., 1.]);
            camera::enable_object_follow(11, [-2., 0., 1.]);
            for _ in 0..100 {
                camera_step(0.02);
            }
            // The eye goes under the roof and back out while it is still high.
            let steps = (0..160).chain((0..160).rev()).chain(0..160);
            let steps = steps.chain([159; 300]).chain((0..160).rev());
            let seen = steps.chain([0; 300]).map(|step| {
                walk(-2. + step as f32 * 0.04);
                camera_step(0.02);
                let scene = camera_scene();
                (rest(&scene).eye[1], scene.raised.height)
            });
            let seen = seen.collect::<Vec<_>>();
            camera::disable_object_follow();
            seen
        };
        display_level::set_display_level(ID, 0);
        let plain = go();
        assert!(plain.iter().all(|(_, raised)| *raised == 0.));
        display_level::roof_up(ID);
        let (mut highest, mut last) = (0_f32, 0.);
        for (step, ((eye, raised), (plain, _))) in go().into_iter().zip(plain).enumerate() {
            assert!((eye - plain).abs() < 0.002, "step {step}: {eye} {plain}");
            assert!((raised - last).abs() < 0.6, "step {step}: {last} {raised}");
            highest = highest.max(raised);
            last = raised;
        }
        assert!(highest > 5., "{highest}");
        assert_eq!(last, 0.);
        Ok(())
    })
}

/// Lets the camera come to rest above the roof, moves it by `delta` with `act`
/// and hides the roof.
fn a_moved_camera_comes_down(delta: [f32; 3], act: impl FnOnce() -> Result<()>) -> Result<()> {
    use crate::saved_native_reader::camera;
    tune_camera();
    display_level::set_display_level(ID, 0);
    display_level::roof_up(ID);
    camera::set_position_and_target([1., 0.7, 1.], [4., 0., 1.]);
    for _ in 0..500 {
        camera_step(0.02);
    }
    let before = camera_scene();
    assert!(before.raised.height > 5., "{before:?}");
    act()?;
    camera_step(0.02);
    let after = camera_scene();
    assert!(after.raised.height > 5., "{after:?}");
    // The window moves its own camera by the change of this pose.
    let (old, new) = (rest(&before), rest(&after));
    for i in 0..3 {
        for (old, new) in [(old.eye, new.eye), (old.target, new.target)] {
            let step = new[i] - old[i];
            assert!((step - delta[i]).abs() < 0.002, "{old:?} {new:?}");
        }
    }
    display_level::set_display_level(ID, 0);
    for _ in 0..500 {
        camera_step(0.02);
    }
    assert_eq!(camera_scene().raised, CameraRaise::default());
    let height = camera::target()[1];
    assert!((height - delta[1]).abs() < 0.002, "{height}");
    Ok(())
}

fn place_object(at: [f32; 3]) -> Result<()> {
    let object = crate::saved_native_reader::camera::tests::object(11, Some(at));
    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().world = NativeObjects::from_saved([object])?;
    Ok(())
}

#[test]
fn a_tether_takes_the_height_for_a_roof_along() -> Result<()> {
    use crate::saved_native_reader::camera::tether;
    with_world(5, |_| {
        place_object([4.5, 0., 1.])?;
        a_moved_camera_comes_down([0.5, 0., 0.], || {
            tether::object(11);
            Ok(())
        })
    })
}

#[test]
fn a_houseboat_takes_the_height_for_a_roof_along() -> Result<()> {
    use crate::saved_native_reader::lot_state::houseboat;
    with_world(5, |_| {
        place_object([0.; 3])?;
        houseboat::bind(ID, 11);
        assert_eq!(houseboat::parent(ID), 11);
        houseboat::follow(ID);
        a_moved_camera_comes_down([0.5, 0.25, 0.], || place_object([0.5, 0.25, 0.]))
    })
}

/// The scripts put the position and the target of the camera into the save, and
/// a load takes them for a view without such a height.
#[test]
#[allow(unsafe_code)]
fn a_save_does_not_keep_the_height_for_a_roof() -> Result<()> {
    use crate::saved_native_reader::{camera, writer::Session};
    with_world(5, |_| {
        tune_camera();
        display_level::set_display_level(ID, 0);
        display_level::roof_up(ID);
        camera::set_position_and_target([1., 0.7, 1.], [4., 0., 1.]);
        for _ in 0..500 {
            camera_step(0.02);
        }
        let scene = camera_scene();
        let shown = scene.view.optics.pose;
        assert!(scene.raised.height > 5., "{scene:?}");
        let handle = READERS.read().unwrap().active.as_ref().unwrap().handle;
        let check = |pose: SavedCameraView| -> Result<()> {
            assert_eq!(
                (camera::position(), camera::target()),
                (pose.eye, pose.target)
            );
            let session = Session::begin(handle, None)?;
            let low = SavedCameraScene {
                view: crate::saved_camera::SavedCameraProjection {
                    optics: crate::saved_camera::SavedCameraOptics {
                        pose,
                        ..scene.view.optics
                    },
                    ..scene.view
                },
                ..scene
            };
            let low = rest(&low);
            assert_eq!(
                (camera::position(), camera::target()),
                (low.eye, low.target)
            );
            drop(session);
            assert_eq!(
                (camera::position(), camera::target()),
                (pose.eye, pose.target)
            );
            Ok(())
        };
        check(shown)?;
        // The view of the player has the same height in it.
        let mut pose = shown;
        pose.target[2] += 0.5;
        let manual = ManualCameraView {
            frustum: ScreenCameraPlanes {
                planes: [[0., 0., -1., 0.]; 6],
            },
            pose,
            raised: scene.raised,
        };
        // SAFETY: the setter borrows the view for this call only.
        unsafe { camera::openhood_set_manual_camera_v3(&manual) };
        check(pose)
    })
}

fn target_over(eye: [f32; 3], target: [f32; 3]) -> [f32; 3] {
    [eye[0], target[1], eye[2]]
}

/// The ratio of the height comes from the lot under the eye, not from water.
#[test]
fn a_moved_camera_takes_its_height_from_the_lot_under_the_eye() -> Result<()> {
    use crate::saved_native_reader::camera;
    with_world(5, |_| {
        tune_camera();
        display_level::set_display_level(ID, 0);
        let (lot, street) = ([1., 1.], [14., 14.]);
        for (at, sea, ground, ratio) in [
            (lot, None, 5., 1.),
            (street, None, 3.5, 0.6),
            (street, Some(8.), 8., 0.6),
            (lot, Some(8.), 8., 1.),
        ] {
            {
                let mut readers = READERS.lock().unwrap();
                let routing = readers.active.as_mut().unwrap().routing.as_mut();
                routing.unwrap().sea_level = sea;
            }
            // The eye comes to rest over `at`, 0.7 m above the target.
            let [x, z] = at;
            camera::set_position_and_target([x + 0.5, 5.7, z], [x + 3.5, 5., z]);
            camera::travel::request(None, [x + 3., 0., z], 0.2, true);
            for _ in 0..50 {
                camera_step(0.02);
            }
            let (eye, target) = (camera::position(), camera::target());
            assert!((eye[0] - x).abs() < 0.01, "{eye:?}");
            let above = eye[1] - target[1];
            let expected = ground + 0.5 - above * (1. - ratio);
            assert!(above > 0.5, "{above}");
            assert!(
                (target[1] - expected).abs() < 0.01,
                "{at:?} {sea:?}: {target:?}"
            );
        }
        Ok(())
    })
}

#[test]
fn a_followed_object_takes_the_camera_over_the_edge_of_a_lot_without_a_jump() -> Result<()> {
    use crate::saved_native_reader::camera;
    with_world(5, |_| {
        tune_camera();
        display_level::set_display_level(ID, 0);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.world = NativeObjects::from_saved([camera::tests::object(11, Some([0.; 3]))])?;
        }
        // The eye is 3 m above the target and 3 m beside it.
        camera::set_position_and_target([14., 3., 1.], [11., 0., 1.]);
        camera::enable_object_follow(11, [11., 0., 1.]);
        let go = |x: f32, steps: usize| {
            let mut seen = vec![];
            for _ in 0..steps {
                let over = {
                    let mut readers = READERS.lock().unwrap();
                    let reader = readers.active.as_mut().unwrap();
                    let offset = &mut reader.camera_follow.as_mut().unwrap().offset;
                    offset[0] += (x - offset[0]).clamp(-0.04, 0.04);
                    let eye = [offset[0] + 3., 0., 1.];
                    let heights = &reader.routing.as_ref().unwrap().heightmap;
                    heights.sample_height(eye[0], eye[2]).unwrap()
                };
                camera_step(0.02);
                seen.push(camera::target()[1] - over - 0.5);
            }
            seen
        };
        // Over the street the target has a part of 0.6 in the height, on the lot all.
        let street = go(11., 100);
        assert!((street[99] + 1.2).abs() < 0.01, "{}", street[99]);
        let inside = go(-2., 800);
        assert!(inside[799].abs() < 0.01, "{}", inside[799]);
        let back = go(11., 800);
        assert!((back[799] + 1.2).abs() < 0.01, "{}", back[799]);
        for way in [inside, back] {
            for pair in way.windows(2) {
                assert!((pair[1] - pair[0]).abs() < 0.1, "{pair:?}");
            }
        }
        Ok(())
    })
}

/// What the lot adds goes away on the map and comes back after it, both by the
/// spring. The object is so high that the ratio of the terrain adds nothing.
#[test]
fn the_map_takes_the_height_of_a_lot_from_a_follow_without_a_jump() -> Result<()> {
    use crate::saved_native_reader::camera;
    with_world(5, |_| {
        for begins_on_map in [false, true] {
            tune_camera();
            display_level::set_display_level(ID, 0);
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader.world =
                    NativeObjects::from_saved([camera::tests::object(11, Some([0.; 3]))])?;
                reader.camera_follow = None;
            }
            // Over the lot the target belongs at 0.75 and the object is at -0.25.
            camera::set_position_and_target([1., 2.75, 1.], [-2., -0.25, 1.]);
            let set_map = |map| {
                let mut readers = READERS.lock().unwrap();
                readers.active.as_mut().unwrap().camera_map = map;
            };
            // A view that is set so near the ground has closed the map.
            set_map(begins_on_map);
            camera::enable_object_follow(11, [-2., -0.25, 1.]);
            let go = |steps: usize| {
                let mut seen = vec![camera::target()[1]];
                for _ in 0..steps {
                    camera_step(0.02);
                    seen.push(camera::target()[1]);
                }
                seen
            };
            let first = go(200);
            let start = if begins_on_map { -0.25 } else { 0.75 };
            assert!((first[200] - start).abs() < 0.01, "{}", first[200]);
            let mut ways = vec![];
            for (map, end) in [(true, -0.25), (false, 0.75)] {
                // The mode changes at once, before the flight has moved the eye.
                set_map(map);
                let way = go(200);
                assert!((way[200] - end).abs() < 0.01, "{map}: {}", way[200]);
                ways.push(way);
            }
            for way in ways {
                for pair in way.windows(2) {
                    assert!((pair[1] - pair[0]).abs() < 0.1, "{pair:?}");
                }
            }
        }
        Ok(())
    })
}

/// The room under the only roof of the lot, which has no floor above it.
#[test]
fn a_room_is_outdoors_without_a_roof_or_a_style_of_the_automatic_one() -> Result<()> {
    use lot::rooms::{classification_key, resource_key, ExteriorRooms};
    const ROOM: i16 = 5;
    let source = package(5)?;
    let mut grid = saved_resource(&source, resource_key(ID))?
        .context("no rooms")?
        .into_owned();
    // The four sectors of tile (1, 0) upstairs.
    for sector in grid[16 + 2 * 24..][..8].chunks_exact_mut(2) {
        sector.copy_from_slice(&ROOM.to_le_bytes());
    }
    let mut list = 13_u16.to_le_bytes().to_vec();
    list.extend(words(&[1]));
    list.extend([0; 2]);
    list.extend(words(&[0]));
    let source = source.with_overlay([
        (resource_key(ID), Some(grid)),
        (classification_key(ID), Some(list.clone())),
    ])?;
    let style = managed_key_bytes(Some(key(u64::MAX, types::ROOF_STYLE)));
    with_package(source, |_| {
        let outdoors = || -> Result<bool> {
            let package = active_package()?.context("no package")?;
            let raw = saved_resource(&package, classification_key(ID))?.context("no list")?;
            Ok(ExteriorRooms::parse(&raw)?.contains(ROOM))
        };
        edit::set_style(ID, style);
        assert!(!outdoors()?);
        edit::remove_all(ID);
        assert!(!outdoors()?, "a style stands for a roof");
        edit::set_style(ID, [0; 16]);
        assert!(outdoors()?);
        edit::set_style(ID, style);
        assert!(!outdoors()?);
        let package = active_package()?.context("no package")?;
        let raw = saved_resource(&package, classification_key(ID))?.context("no list")?;
        assert_eq!(*raw, *list);
        Ok(())
    })
}
