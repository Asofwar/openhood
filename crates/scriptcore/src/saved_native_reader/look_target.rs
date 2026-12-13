//! Resolve a LookAt task in the mounted world. The caller holds the reader lock.

use anyhow::{anyhow, ensure, Context, Result};
use oh_formats::lot::{parse_slot_table, StaticSlot};
use oh_world::native_objects::NativeWorldPose;

use super::{queried_pose_in, Reader};

fn named_slot(reader: &Reader, target: u64, name: u32) -> Result<Option<StaticSlot>> {
    if name == 0 {
        return Ok(None);
    }
    let Some(key) = reader
        .world
        .handle_for_guid(target)
        .and_then(|handle| reader.world.get(handle))
        .and_then(|object| object.slot_resource)
    else {
        return Ok(None);
    };
    // LookAt searches the full table, regardless of availability for routing.
    Ok(crate::slots::find_slot_resource(key, |bytes| {
        let table = parse_slot_table(bytes)?;
        let Some(mut slot) = table.named_slot(name).copied() else {
            return Ok(None);
        };
        // A routing row never provides an animated joint, even if it names one.
        if table.routing.iter().any(|row| row.name_hash == name) {
            slot.bone_hash = 0;
        }
        Ok(Some(slot))
    })?
    .flatten())
}

fn pose(reader: &Reader, guid: u64) -> Result<Option<NativeWorldPose>> {
    queried_pose_in(reader, guid).map_err(|()| anyhow!("unresolved LookAt pose for {guid:016X}"))
}

/// The queue uses the RSLT matrix. Joint tracking belongs to the animator.
pub(super) fn resolve(
    reader: &Reader,
    target: u64,
    slot: u32,
    offset: [f32; 3],
) -> Result<[f32; 3]> {
    let Some(owner) = pose(reader, target)? else {
        return Ok(offset);
    };
    let Some(row) = named_slot(reader, target, slot)? else {
        return Ok(owner.transform_point(offset));
    };
    let mut local = crate::route_search::world_slots::local_matrix(&row);
    if row.flags.unwrap_or_default() & 0x0080_0000 != 0 {
        let water = reader
            .routing
            .as_ref()
            .and_then(|routing| routing.sea_level)
            .context("missing water height for LookAt slot")?;
        local[3][1] = water - owner.position[1];
    }
    let frame = owner.transform_affine(std::array::from_fn(|i| local.map(|vector| vector[i])));
    ensure!(
        frame.iter().flatten().all(|v| v.is_finite()),
        "invalid LookAt slot matrix"
    );
    let [x, y, z] = offset;
    Ok(frame.map(|[right, up, forward, origin]| x * right + origin + y * up + z * forward))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{NativeObjects, SavedNativeReader, READERS, TEST_WORLD};
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_formats::lot::RSLT_TYPE;
    use oh_world::native_objects::{NativeGroupFrame, NativeObjectState, NativeTransform};

    const SLOTS: Tgi = Tgi {
        type_id: RSLT_TYPE,
        group: 0,
        instance: 7,
    };

    fn owner() -> NativeObjectState {
        NativeObjectState {
            guid: 11,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: Some(SLOTS),
            managed_record: None,
            transform: Some(NativeTransform {
                position: [10., 4., 30.],
                rotation: [0., 1., 0., 0.],
                parent: None,
            }),
            location: None,
        }
    }

    fn table() -> Vec<u8> {
        let mut chunk = b"RSLT".to_vec();
        chunk.extend(
            [4u32, 1, 1, 0, 1, 0, 9, 2]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        let matrix = [0f32, 0., -1., 4., 0., 1., 0., 2., 1., 0., 0., 1.];
        chunk.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        chunk.extend(0u32.to_le_bytes());
        chunk.extend(
            [10u32, 3, 0x0080_0000]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        chunk.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        chunk.extend(0u32.to_le_bytes());
        chunk.extend([11u32, 0].into_iter().flat_map(u32::to_le_bytes));
        chunk.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        chunk.extend([1u32, 0].into_iter().flat_map(u32::to_le_bytes));
        chunk.extend(
            [1f32, 0., 2., 0., 0., std::f32::consts::FRAC_PI_2]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        let mut data: Vec<_> = [3, 1, 0, 0, 1, 1, 0, RSLT_TYPE, 0, 44, chunk.len() as u32]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend(chunk);
        data
    }

    #[test]
    fn missing_target_is_absolute_and_missing_slot_keeps_the_owner_frame() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut package = PackageWriter::new();
        package.add(SLOTS, &table(), true)?;
        let bad = Tgi {
            instance: 8,
            ..SLOTS
        };
        package.add(bad, &[0; 12], false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let mut world = NativeObjects::from_saved([
            owner(),
            NativeObjectState {
                guid: 12,
                transform: None,
                ..owner()
            },
            NativeObjectState {
                guid: 13,
                slot_resource: Some(bad),
                ..owner()
            },
            NativeObjectState {
                guid: 14,
                slot_resource: None,
                ..owner()
            },
        ])?;
        world.set_slot_enabled(11, 9, false);
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.sea_level = Some(20.);
        let _mounted = SavedNativeReader::mount(
            world,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let offset = [1., 2., 3.];
        for target in [0, 12, 17] {
            assert_eq!(resolve(reader, target, 9, offset)?, offset);
        }
        for (target, name) in [(11, 0), (11, 99), (13, 0), (14, 9)] {
            assert_eq!(resolve(reader, target, name, offset)?, [9., 6., 27.]);
        }
        assert_eq!(resolve(reader, 11, 9, offset)?, [9., 8., 28.]);
        assert_eq!(resolve(reader, 11, 10, offset)?, [9., 22., 28.]);
        let adjusted = resolve(reader, 11, 11, offset)?;
        for (actual, expected) in adjusted.into_iter().zip([13., 5., 26.]) {
            assert!((actual - expected).abs() < 1e-5, "{adjusted:?}");
        }
        assert!(resolve(reader, 13, 9, offset).is_err());
        Ok(())
    }
}
