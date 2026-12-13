use super::*;
use crate::{
    footprints::SavedFootprint,
    native::write_footprint_extents,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{SavedNativeReader, SavedPlacedLocation, TEST_WORLD},
};
use anyhow::Result;
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{footprint, lot::PlantInstance};
use oh_world::native_objects::{
    NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects, NativeParent,
    NativeSpatialComponents,
};

const KEY: Tgi = Tgi {
    type_id: footprint::TYPE_ID,
    group: 0,
    instance: 19,
};

fn resource() -> Vec<u8> {
    fn area(block: &mut Vec<u8>, name: u32, level: i8, points: &[[f32; 2]]) {
        block.extend(name.to_le_bytes());
        block.extend([0; 5]); // Priority and flags, all areas disabled.
        block.push(points.len() as u8);
        block.extend(points.iter().flatten().copied().flat_map(f32::to_le_bytes));
        block.extend([0; 12]);
        block.push(level as u8);
        block.extend([0; 16]); // Cached bounds deliberately disagree with the vertices.
    }
    let mut block = b"FTPT".to_vec();
    block.extend(6_u32.to_le_bytes());
    block.push(4);
    area(&mut block, 7, 1, &[[0., 0.], [4., 0.], [0., 4.]]);
    area(&mut block, 7, 2, &[[-8., 0.]]);
    area(&mut block, 0, -2, &[[100., 100.]]);
    area(&mut block, 11, -6, &[]);
    block.push(1);
    area(&mut block, 7, -3, &[[0., -6.]]);
    let header = [3, 1, 0, 0, 1, 19, 0, KEY.type_id, 0, 44, block.len() as u32];
    header
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(block)
        .collect()
}

fn saved() -> SavedFootprint {
    SavedFootprint {
        registered: false,
        angle: Some(1.),
        resources: [Some(KEY); 2],
        states: [vec![0; 4], vec![0]],
    }
}

fn state() -> FootprintState {
    let resource = footprint::parse(&resource()).unwrap();
    FootprintState::new(saved(), [Some(&resource); 2]).unwrap()
}

fn transform() -> NativeTransform {
    NativeTransform {
        position: [10., 3., 20.],
        rotation: [0., 0., 0., 1.],
        parent: None,
    }
}

#[test]
fn combines_named_vertices_and_uses_the_last_floor_even_for_disabled_areas() {
    let mut pose = transform();
    pose.rotation = [0., 0.5, 0., 0.5];
    let state = state();
    let result = bounds(&state, 7, pose, -126, &[]);
    assert_eq!((result.min, result.max), ([6., 17.], [12., 24.]));
    assert_eq!(result.level, 127);
    assert!(result.found);
    pose.rotation = [0.5; 4];
    let tilted = bounds(&state, 7, pose, i32::MAX, &[]);
    assert_eq!(
        (tilted.min, tilted.max, tilted.level),
        ([4., 20.], [14., 20.], -3)
    );
}

#[test]
fn a_zero_name_is_literal_and_an_empty_matching_area_still_succeeds() {
    let state = state();
    let zero = bounds(&state, 0, transform(), 5, &[]);
    assert_eq!(
        (zero.min, zero.max, zero.level),
        ([110., 120.], [110., 120.], 3)
    );
    let empty = bounds(&state, 11, transform(), i32::MAX, &[]);
    assert!(empty.found);
    assert_eq!(
        (empty.min, empty.max, empty.level),
        ([f32::MAX; 2], [f32::MIN; 2], -6)
    );
}

#[test]
fn groups_scale_and_turn_each_instance_in_the_first_plants_frame() {
    let plant = |[x, z]: [f32; 2], [a, b]: [f32; 2], scale| PlantInstance {
        columns: [
            [a, 0., b, 0.],
            [0., 1., 0., 0.],
            [-b, 0., a, 0.],
            [x, 0., z, 1.],
        ],
        instance_factor: scale,
    };
    let mut group = PlantGroup {
        model: KEY,
        object_id_low: 4,
        instances: vec![plant([2., 6.], [0., -1.], 0.5)],
    };
    assert!(PlantFrame::group(&group).unwrap().is_empty());
    group.instances.push(plant([6., 9.], [1., 0.], 2.));
    let frames = PlantFrame::group(&group).unwrap();
    let result = bounds(&state(), 7, transform(), 2, &frames);
    assert_eq!(
        (result.min, result.max, result.level),
        ([-1., 8.], [19., 32.], -1)
    );
    group.instances[0].columns[0] = [0.; 4];
    assert!(PlantFrame::group(&group).is_none());
}

pub(in crate::saved_native_reader::footprints) fn object(guid: u64) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: 42,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            footprint: true,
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
        transform: Some(transform()),
        location: Some(NativeLocation {
            flags: 0,
            x: 0.,
            z: 0.,
            level: i32::MAX,
        }),
    }
}

fn invoke(guid: u64, name: u32) -> (i8, [f32; 2], [f32; 2], i8) {
    let mut buffer = [0x55_u8; 21];
    let ptr = buffer.as_mut_ptr();
    // SAFETY: both unaligned vector slots have eight bytes and the level has one.
    let result = unsafe {
        write_footprint_extents(
            guid,
            name,
            ptr.add(1).cast(),
            ptr.add(10).cast(),
            ptr.add(19).cast(),
        )
    };
    assert_eq!([buffer[0], buffer[9], buffer[18], buffer[20]], [0x55; 4]);
    let f = |i: usize| f32::from_ne_bytes(buffer[i..i + 4].try_into().unwrap());
    (result, [f(1), f(5)], [f(10), f(14)], buffer[19] as i8)
}

#[test]
fn saved_slot_uses_the_resolved_parent_pose_and_level_and_distinguishes_missing_inputs(
) -> Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut package = PackageWriter::new();
    package.add(KEY, &resource(), true)?;
    let _resources = mount_saved_world(Package::from_bytes(package.finish()?)?.into(), None, None)?;
    let mut parent = object(1);
    parent.spatial.footprint = false;
    parent.spatial.slots = true;
    let mut child = object(2);
    let pose = child.transform.as_mut().unwrap();
    pose.parent = Some(NativeParent {
        guid: 1,
        slot_hash: 17,
        flags: [1, 0],
    });
    pose.position = [0.; 3];
    let mut no_location = object(3);
    no_location.location = None;
    let mut no_transform = object(4);
    no_transform.transform = None;
    let frame = [[1., 0., 0., 2.], [0., 1., 0., 1.], [0., 0., 1., 3.]];
    let objects = NativeObjects::from_saved_with_slots(
        [parent, child, no_location, no_transform, object(5)],
        [((1, 17), frame)],
    )?;
    let location = SavedPlacedLocation {
        lot: 7,
        level: 4,
        room: None,
    };
    let mounted = SavedNativeReader::mount(
        objects,
        [],
        vec![],
        42,
        vec![],
        [(1, location)].into(),
        None,
    )?;
    mounted.set_footprints([(2, saved())].into())?;
    let untouched = [f32::from_ne_bytes([0x55; 4]); 2];
    for guid in [0, 1, 3, 4] {
        assert_eq!(invoke(guid, 7), (0, untouched, untouched, 0x55));
    }
    assert_eq!(invoke(2, 7), (1, [4., 17.], [16., 27.], 1));
    assert_eq!(invoke(2, 8), (0, [f32::MAX; 2], [f32::MIN; 2], -124));
    let mut alias = [0_f32; 2];
    let ptr = alias.as_mut_ptr().cast();
    // SAFETY: all three outputs address the same eight writable bytes.
    assert_eq!(unsafe { write_footprint_extents(2, 7, ptr, ptr, ptr) }, 1);
    assert_eq!(alias, [16., 27.]);
    assert!(mounted.unsupported_calls()?.is_empty());
    assert_eq!(invoke(5, 7), (0, untouched, untouched, 0x55));
    assert_eq!(mounted.unsupported_calls()?.get(ENTRY), Some(&1));
    Ok(())
}

#[test]
fn new_objects_and_saved_objects_with_wrong_flag_counts_keep_their_geometry() -> Result<()> {
    use crate::saved_native_reader as reader;
    use oh_world::native_objects::appearance::Appearance;
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut package = PackageWriter::new();
    package.add(KEY, &resource(), true)?;
    let _resources = mount_saved_world(Package::from_bytes(package.finish()?)?.into(), None, None)?;
    let native = NativeObjects::from_saved([object(1)])?;
    let mounted =
        SavedNativeReader::mount(native, [], vec![], 42, vec![], Default::default(), None)?;
    let mut stale = saved();
    stale.states[0].clear();
    mounted.set_footprints([(1, stale)].into())?;
    let staged = reader::stage_object(
        Tgi {
            type_id: oh_formats::types::OBJK,
            ..KEY
        },
        None,
        None,
        Some([Some(KEY); 2]),
        true,
        Appearance::from_catalog(false, false),
    )?;
    let guid = staged.guid;
    assert!(reader::publish_object(staged));
    assert_eq!(invoke(guid, 7), (1, [-8., -6.], [4., 4.], -3));
    assert_eq!(invoke(1, 7), (1, [2., 14.], [14., 24.], -3));
    assert!(mounted.unsupported_calls()?.is_empty());
    assert_eq!(reader::footprints::is_enabled(1, 7), 0);
    assert_eq!(invoke(1, 7), (1, [2., 14.], [14., 24.], -3));
    assert_eq!(
        mounted
            .unsupported_calls()?
            .get("World_ObjectIsFootprintEnabled"),
        Some(&1)
    );
    Ok(())
}
