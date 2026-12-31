use super::*;
use crate::{
    route_search::world_lot::tests::lot_package,
    save_resource_scope::{mount_saved_world, SavedWorldMount},
    saved_native_reader::{can_post_load, SavedLotBinding, SavedNativeReader, TEST_WORLD},
};
use oh_world::native_objects::{
    NativeGroupFrame, NativeObjectState, NativeObjects, NativeSpatialComponents, NativeTransform,
};

const LOT: u64 = 0x77;
const SIM: u64 = 0xabcd_0000_0000_0002;
const PROXY: Tgi = Tgi {
    type_id: oh_formats::types::VPXY,
    group: 0,
    instance: 12,
};

fn object(guid: u64) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: 1,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            sim: guid == SIM,
            model: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        transform: Some(NativeTransform {
            position: [12., 4., -8.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: None,
    }
}

fn mount(objects: Vec<NativeObjectState>) -> anyhow::Result<SavedNativeReader> {
    SavedNativeReader::mount(
        NativeObjects::from_saved(objects)?,
        [],
        vec![],
        1,
        vec![SavedLotBinding {
            id: LOT,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        None,
    )
}

fn query(guid: u64) -> (i8, Bounds) {
    let mut data = [0x7f; 27];
    // Both 12-byte slots have intentionally unaligned starts and guard bytes.
    let result = unsafe {
        info(
            guid,
            data[1..].as_mut_ptr().cast(),
            data[14..].as_mut_ptr().cast(),
        )
    };
    assert_eq!([data[0], data[13], data[26]], [0x7f; 3]);
    let vectors = [1, 14].map(|start| {
        std::array::from_fn(|i| {
            let offset = start + 4 * i;
            f32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap())
        })
    });
    (result, vectors)
}

#[test]
fn objects_move_both_corners_and_only_sims_gain_headroom() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let reader = mount(vec![object(3), object(SIM)])?;
    assert_eq!(query(3), (1, [[11.5, 4., -8.5], [12.5, 5., -7.5]]));
    assert_eq!(query(SIM), (1, [[11.5, 4., -8.5], [12.5, 6., -7.5]]));
    assert!(can_post_load(reader.handle()));
    Ok(())
}

#[test]
fn missing_components_never_fall_through_to_a_lot_or_write_either_vector() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let mut invisible = object(LOT);
    invisible.spatial.model = false;
    let mut unplaced = object(SIM);
    unplaced.transform = None;
    let reader = mount(vec![invisible, unplaced, object(4)])?;
    for id in [LOT, SIM, 0, u64::MAX] {
        assert_eq!(query(id), (0, [[f32::from_ne_bytes([0x7f; 4]); 3]; 2]));
    }
    let mut untouched = [0x55_u8; 12];
    assert_eq!(
        unsafe { info(4, untouched.as_mut_ptr().cast(), std::ptr::null_mut()) },
        0
    );
    assert_eq!(untouched, [0x55; 12]);
    assert!(can_post_load(reader.handle()));
    Ok(())
}

fn mount_proxy(bounds: [f32; 6]) -> Result<SavedWorldMount> {
    let mut proxy = b"VPXY".to_vec();
    proxy.extend([4_u32, 30, 0].into_iter().flat_map(u32::to_le_bytes));
    proxy.extend([0, 2]);
    proxy.extend(bounds.into_iter().flat_map(f32::to_le_bytes));
    let mut writer = oh_dbpf::PackageWriter::new();
    writer.add(PROXY, &proxy, false)?;
    mount_saved_world(
        oh_dbpf::Package::from_bytes(writer.finish()?)?.into(),
        None,
        None,
    )
}

#[test]
fn a_sim_is_not_measured_by_the_model_its_catalog_names() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let _resources = mount_proxy([0.; 6])?;
    let mut sim = object(SIM);
    sim.visual = Some(PROXY);
    let reader = mount(vec![sim])?;
    assert_eq!(query(SIM), (1, [[11.5, 4., -8.5], [12.5, 6., -7.5]]));
    assert_eq!(measured_box(SIM), Some(sight::INITIAL_MODEL_BOUNDS));
    let own = [[-1., 0., -0.5], [1., 1.5, 0.5]];
    restore_sim(0, None, own);
    assert_eq!(measured_box(SIM), Some(own));
    assert!(can_post_load(reader.handle()));
    Ok(())
}

fn restore_sim(proxy_state: u8, model_source: Option<Tgi>, corners: Bounds) {
    use oh_world::native_objects::appearance::Appearance;

    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().world.restore_appearance(
        SIM,
        Appearance {
            saved_model_bounds: Some(ModelBounds {
                proxy_state,
                corners,
            }),
            model_source,
            ..Appearance::from_saved(Some(0), None)
        },
    );
}

#[test]
fn restored_model_bounds_survive_a_null_key_and_a_failed_model_change() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let _resources = mount_proxy([0.; 6])?;
    let mut sim = object(SIM);
    sim.visual = Some(PROXY);
    let reader = mount(vec![sim])?;
    let bounds = [[-1., 0., -0.5], [1., 1.5, 0.5]];
    restore_sim(0, None, bounds);
    let change = |instance, loaded| {
        let model = Tgi {
            type_id: oh_formats::types::MODL,
            instance,
            ..PROXY
        };
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        assert_eq!(world.set_model_source(SIM, model, loaded), Some(true));
    };
    let restored = (1, [[11., 4., -8.5], [13., 6.5, -7.5]]);
    assert_eq!(query(SIM), restored);
    change(27, None);
    assert_eq!(query(SIM), restored);
    change(PROXY.instance, Some(PROXY));
    assert_eq!(query(SIM), (1, [[12., 4., -8.], [12., 5., -8.]]));
    assert!(can_post_load(reader.handle()));
    Ok(())
}

/// The catalog of a saved object can name another model than the object has.
#[test]
fn scene_queries_measure_the_box_of_the_placement() -> Result<()> {
    use super::super::{placement::mounted, sight};
    use oh_world::native_objects::appearance::Appearance;

    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let _resources = mount_proxy([-3., 0., -3., 3., 3., 3.])?;
    const OBJECT: u64 = 5;
    let known = Tgi {
        instance: 0x84_0001,
        ..PROXY
    };
    let absent = Tgi {
        instance: 0x84_0002,
        ..PROXY
    };
    let catalog = [[-1., 0., -2.], [1., 3., 2.]];
    sight::bridge::remember_bounds(known, catalog);
    let model = |key: Tgi| Tgi {
        type_id: oh_formats::types::MODL,
        ..key
    };
    let initial = sight::INITIAL_MODEL_BOUNDS;
    let stored = [[-4., 0., -1.], [4., 2., 1.]];
    let reread = [[-3., 0., -3.], [3., 3., 3.]];
    // Model key, stored state and box, catalog model, measured box.
    let cases = [
        // A bunk bed helper has no model. Its catalog entry names the bed.
        (None, 0, initial, known, initial),
        (Some(model(PROXY)), 0, stored, known, stored),
        (Some(model(PROXY)), 1, stored, known, stored),
        (Some(model(absent)), 0, stored, absent, stored),
        (Some(model(PROXY)), 0xff, stored, known, reread),
    ];
    for (model_source, proxy_state, corners, visual, expected) in cases {
        let mut saved = object(OBJECT);
        saved.visual = Some(visual);
        saved.spatial.physics_visible_for_los = Some(true);
        let world = mount(vec![saved])?;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.world.restore_appearance(
            OBJECT,
            Appearance {
                model_source,
                saved_model_bounds: Some(ModelBounds {
                    proxy_state,
                    corners,
                }),
                ..Appearance::from_saved(Some(0), None)
            },
        );
        let object = reader
            .world
            .get(reader.world.handle_for_guid(OBJECT).unwrap())
            .unwrap();
        let at = [12., 4., -8.];
        let centre: Point =
            std::array::from_fn(|i| at[i] + (expected[0][i] + expected[1][i]) * 0.5);
        assert_eq!(
            mounted::model_bounds(reader, object).ok().flatten(),
            Some(expected)
        );
        let width = expected[1][0] - expected[0][0];
        assert_eq!(reader.route_model_width(OBJECT).ok(), Some(width));
        let ray = reader.shape_for_ray(OBJECT).ok().flatten().unwrap();
        assert_eq!(ray.center, centre);
        let record = sight::bridge::model_box_record(reader, OBJECT).unwrap();
        assert_eq!(record.0, centre);
        assert_eq!(
            sight::bridge::unshaped_reach(reader, OBJECT),
            sight::UnshapedReach::Point(centre, 0.)
        );
        drop(readers);
        assert!(can_post_load(world.handle()));
    }
    // The same holds for a Sim.
    let mut sim = object(SIM);
    sim.visual = Some(known);
    let _world = mount(vec![sim])?;
    restore_sim(0, None, initial);
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let sim = reader
        .world
        .get(reader.world.handle_for_guid(SIM).unwrap())
        .unwrap();
    assert_eq!(
        mounted::model_bounds(reader, sim).ok().flatten(),
        Some(initial)
    );
    Ok(())
}

#[test]
fn a_requested_proxy_refresh_requires_a_model_key_and_replaces_the_saved_corners() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let _resources = mount_proxy([-1., -2., -3., 1., 2., 3.])?;
    let reader = mount(vec![object(SIM)])?;
    let model = Tgi {
        type_id: oh_formats::types::MODL,
        ..PROXY
    };
    let point = (1, [[12., 4., -8.], [12., 5., -8.]]);
    restore_sim(0xff, None, [[0.; 3]; 2]);
    assert_eq!(query(SIM), point);
    restore_sim(0xfe, Some(model), [[0.; 3]; 2]);
    assert_eq!(query(SIM), point);
    restore_sim(0xff, Some(model), [[0.; 3]; 2]);
    assert_eq!(query(SIM), (1, [[11., 2., -11.], [13., 7., -5.]]));
    assert!(can_post_load(reader.handle()));
    Ok(())
}

#[test]
fn a_catalog_refresh_uses_its_new_key_and_preserves_the_box_when_the_proxy_is_missing() -> Result<()>
{
    let saved = ModelBounds {
        proxy_state: 0,
        corners: [[-2.; 3], [3.; 3]],
    };
    let primary = Tgi {
        type_id: oh_formats::types::MODL,
        ..PROXY
    };
    let old = Tgi {
        instance: 99,
        ..primary
    };
    for loaded in [Some([[0.; 3]; 2]), None] {
        let bounds = restored_bounds(
            saved,
            Some(VisualBinding::RefreshPrimary),
            Some(old),
            || Ok(Some(primary)),
            |proxy| {
                assert_eq!(proxy, PROXY);
                Ok(loaded)
            },
        )?;
        assert_eq!(bounds, loaded.unwrap_or(saved.corners));
    }
    // A product that no package has names no proxy. One that is there but
    // names none stays an error.
    let product = Tgi {
        type_id: oh_formats::types::OBJK,
        ..PROXY
    };
    let unproductive = refreshed_proxy(product, &mut |_| Ok(Some(vec![0; 4].into())));
    assert!(unproductive.is_err());
    let bounds = restored_bounds(
        saved,
        Some(VisualBinding::RefreshPrimary),
        Some(old),
        || refreshed_proxy(product, &mut |_| Ok(None)),
        |_| unreachable!(),
    )?;
    assert_eq!(bounds, saved.corners);
    assert!(restored_bounds(
        saved,
        Some(VisualBinding::Unresolved),
        Some(old),
        || unreachable!(),
        |_| unreachable!(),
    )
    .is_err());
    Ok(())
}

#[test]
fn only_a_failure_to_read_a_model_resource_is_tried_again() {
    let parse = |read: &mut Lookup<'_>| {
        let data = read(PROXY)?.context("missing")?;
        ensure!(*data == *b"good", "corrupt");
        Ok(1)
    };
    let cache = Remembered::default();
    let failed = remember(&cache, PROXY, &mut |_| Err(anyhow!("busy")), parse);
    assert!(failed.is_err());
    let good = &mut |_| Ok(Some(Cow::Borrowed(&b"good"[..])));
    assert_eq!(remember(&cache, PROXY, good, parse).ok(), Some(1));
    assert_eq!(
        remember(&cache, PROXY, &mut |_| unreachable!(), parse).ok(),
        Some(1)
    );

    let cache = Remembered::default();
    let corrupt = &mut |_| Ok(Some(Cow::Borrowed(&b"evil"[..])));
    assert!(remember(&cache, PROXY, corrupt, parse).is_err());
    assert!(remember(&cache, PROXY, &mut |_| unreachable!(), parse).is_err());
}

#[test]
fn the_object_box_is_local_and_does_not_require_a_transform() -> Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let corners = [-1., 0., -2., 3., 4., 1.];
    let _resources = mount_proxy(corners)?;
    let mut sim = object(SIM);
    sim.visual = Some(PROXY);
    sim.transform.as_mut().unwrap().rotation = [1., 0., 0., 0.];
    let mut unplaced = object(3);
    unplaced.visual = Some(PROXY);
    unplaced.transform = None;
    let mut absent = object(LOT);
    absent.spatial.model = false;
    let reader = mount(vec![sim, unplaced, absent])?;
    let packed = corners
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    assert_eq!(object_box(3).as_slice(), packed.as_slice());
    assert_eq!(object_box(LOT), [0; 24]);
    assert_eq!(object_box(u64::MAX), [0; 24]);
    let stored = [[-2., 0., -1.], [1., 2., 3.]];
    restore_sim(0, None, stored);
    let packed = stored
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    assert_eq!(object_box(SIM).as_slice(), packed.as_slice());
    assert!(can_post_load(reader.handle()));
    Ok(())
}

#[test]
fn a_saved_proxy_rotates_about_the_model_origin_before_the_sim_offset() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let _resources = mount_proxy([-1., 0., -2., 3., 4., 1.])?;
    let mut sim = object(SIM);
    sim.visual = Some(PROXY);
    sim.transform.as_mut().unwrap().rotation = [1., 0., 0., 0.];
    let mut model = object(3);
    model.visual = Some(oh_dbpf::Tgi {
        type_id: oh_formats::types::MODL,
        ..PROXY
    });
    let reader = mount(vec![sim, model])?;
    restore_sim(0, None, [[-1., 0., -2.], [3., 4., 1.]]);
    assert_eq!(query(SIM), (1, [[11., 0., -9.], [15., 5., -6.]]));
    assert_eq!(query(3), (1, [[11., 4., -10.], [15., 8., -7.]]));
    assert!(can_post_load(reader.handle()));
    Ok(())
}

#[test]
fn an_absent_proxy_keeps_initial_bounds_but_an_unreadable_proxy_is_diagnostic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("objects.package");
    let key = oh_dbpf::Tgi {
        type_id: oh_formats::types::VPXY,
        group: 1,
        instance: 4,
    };
    let mut writer = oh_dbpf::PackageWriter::new();
    writer.add(key, b"corrupt", false)?;
    std::fs::write(&file, writer.finish()?)?;
    let vfs = oh_vfs::Vfs::with_cache(
        vec![oh_vfs::Source::new(file, 0)],
        &dir.path().join("index"),
    )?;
    assert!(unresolved_proxy(&vfs, key).is_err());
    assert!(unresolved_proxy(&vfs, oh_dbpf::Tgi { group: 0, ..key }).is_err());
    let absent = oh_dbpf::Tgi { instance: 5, ..key };
    assert_eq!(unresolved_proxy(&vfs, absent)?, sight::INITIAL_MODEL_BOUNDS);
    Ok(())
}

#[test]
fn the_lot_box_tracks_the_mounted_floors_and_never_leaks_between_worlds() -> anyhow::Result<()> {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    for floor in [-2., -5.] {
        let _resources = mount_saved_world(lot_package(floor, [0, 0]).into(), None, None)?;
        let reader = mount(vec![])?;
        for _ in 0..2 {
            assert_eq!(query(LOT), (1, [[0., 5. + floor, 0.], [2., 8., 2.]]));
        }
        assert!(can_post_load(reader.handle()));
    }
    Ok(())
}

#[test]
fn transforming_opposite_corners_alone_would_clip_a_turned_box() {
    let result = transformed([[-1., 0., -2.], [1., 1., 2.]], |[x, y, z]| {
        [5. + 0.6 * x + 0.8 * z, 4. + y, 2. - 0.8 * x + 0.6 * z]
    });
    for (a, e) in result.into_iter().flatten().zip([2.8, 4., 0., 7.2, 5., 4.]) {
        assert!((a - e).abs() < 1e-5, "{a}, {e}");
    }
}

#[test]
fn an_empty_model_box_covers_the_whole_space_in_any_facing() {
    let empty = [[f32::MAX; 3], [f32::MIN; 3]];
    for step in 0..16 {
        let (s, c) = (step as f32 * std::f32::consts::FRAC_PI_8).sin_cos();
        let [low, high] = transformed(empty, |[x, y, z]| {
            [5. + c * x + s * z, 4. + y, 2. + c * z - s * x]
        });
        // A turn can carry a corner to infinity, never to NaN.
        for (low, high) in low.into_iter().zip(high) {
            assert!(low < -1e38 && high > 1e38, "{step}: {low}..{high}");
        }
    }
}
