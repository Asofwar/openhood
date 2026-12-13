//! Slot-table lookups backed by exact saved or installed resources.

use std::{
    ffi::c_void,
    io::{self, Write},
    mem::size_of,
    ptr,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::lot;
use oh_world::native_objects::{
    attachment::{resting_bone_frame, NativeSlotFrame},
    NativeParent, NativeTransform,
};

use crate::{resources, save_resource_scope, saved_native_reader};

pub(super) enum SlotCategory {
    Routing,
    Containment,
}

impl SlotCategory {
    fn entry_point(&self) -> &'static str {
        match self {
            Self::Routing => "Slots_GetRoutingSlotNamesImpl",
            Self::Containment => "Slots_GetContainmentSlotNamesImpl",
        }
    }

    fn parse_names(&self, bytes: &[u8]) -> Result<Vec<u32>> {
        Ok(match self {
            Self::Routing => lot::parse_routing_slots(bytes)?
                .into_iter()
                .map(|slot| slot.name_hash)
                .collect(),
            Self::Containment => lot::parse_containment_slot_names(bytes)?,
        })
    }
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemAlloc(bytes: usize) -> *mut c_void;
}

pub(super) fn read_slot_resource<T>(key: Tgi, decode: impl Fn(&[u8]) -> Result<T>) -> Result<T> {
    find_slot_resource(key, decode)?
        .with_context(|| format!("missing installed slot resource {key}"))
}

/// Decodes a slot table from the active save or the installed resources.
///
/// Returns `None` when neither source holds the key.
pub(crate) fn find_slot_resource<T>(
    key: Tgi,
    decode: impl Fn(&[u8]) -> Result<T>,
) -> Result<Option<T>> {
    ensure!(key.type_id == lot::RSLT_TYPE, "invalid slot key {key}");
    if let Some(table) = save_resource_scope::with_resource(&key, &decode)? {
        return Ok(Some(table));
    }
    let vfs = resources::player_vfs()?;
    vfs.get(&key)
        .map(|entry| decode(&vfs.read(&entry)?))
        .transpose()
}

/// Builds the name array for a slot component whose table may be absent.
///
/// A saved component can name an RSLT key that no package provides. Such a
/// component has no static rows, so the result is the same `null` as an empty table.
fn slot_name_words(category: &SlotCategory, resource: Option<&[u8]>) -> Result<*mut c_void> {
    match resource {
        Some(bytes) => allocate_words(&category.parse_names(bytes)?),
        None => Ok(ptr::null_mut()),
    }
}

/// Returns a count-prefixed uint32 array owned by the custom Mono result marshaler.
pub(super) fn slot_names(guid: u64, category: SlotCategory) -> *mut c_void {
    let Some(key) = saved_native_reader::object_slot_resource(guid) else {
        return ptr::null_mut();
    };
    // An absent table is not a failure: the component simply has no static slots.
    let result = find_slot_resource(key, |bytes| slot_name_words(&category, Some(bytes)))
        .and_then(|buffer| buffer.map_or_else(|| slot_name_words(&category, None), Ok));
    match result {
        Ok(buffer) => buffer,
        Err(error) => {
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\t{} for {guid:016X} from {key} failed: {error:#}",
                category.entry_point()
            );
            saved_native_reader::record_unimplemented(category.entry_point());
            ptr::null_mut()
        }
    }
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Resolves a static slot and expresses its world transform in the native Matrix44 layout.
fn slot_frame(guid: u64, name: u32) -> Result<Option<[[f32; 4]; 4]>> {
    if name == 0 {
        return Ok(None);
    }
    let Some((key, pose)) = saved_native_reader::object_slot_pose(guid) else {
        return Ok(None);
    };
    let pose = pose.context("unresolved slot owner pose")?;
    let local = read_slot_resource(key, |bytes| {
        lot::parse_slot_table(bytes)?
            .static_placement_matrix(name)
            .context("unresolved static slot matrix")
    })?;
    let frame = pose.transform_affine(local);
    ensure!(
        frame.iter().flatten().all(|value| value.is_finite()),
        "non-finite world slot matrix"
    );
    // Matrix44 stores the basis vectors and translation consecutively.
    Ok(Some(std::array::from_fn(|column| {
        [
            frame[0][column],
            frame[1][column],
            frame[2][column],
            IDENTITY[3][column],
        ]
    })))
}

pub(super) fn slot_position(guid: u64, name: u32, floor_query: u32, _option: u8) -> [f32; 3] {
    match slot_frame(guid, name) {
        Ok(Some(frame)) if floor_query == 0 => [frame[3][0], frame[3][1], frame[3][2]],
        Ok(None) => [0.0; 3],
        _ => {
            saved_native_reader::record_unimplemented("Slots_GetPositionOfSlotImpl");
            [0.0; 3]
        }
    }
}

pub(super) fn slot_matrix(guid: u64, name: u32) -> [u8; 64] {
    let frame = match slot_frame(guid, name) {
        Ok(frame) => frame.unwrap_or(IDENTITY),
        Err(_) => {
            saved_native_reader::record_unimplemented("Slots_GetMatrixOfSlotImpl");
            IDENTITY
        }
    };
    let mut bytes = [0; 64];
    for (value, bytes) in frame.into_iter().flatten().zip(bytes.chunks_exact_mut(4)) {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Attaches a standalone effect by its verified RSLT slot.
///
/// The two references must point to readable by-reference Mono Vector3 values.
pub(super) unsafe fn attach_to_slot_with_offset(
    child: u64,
    parent: u64,
    name: u32,
    [occupy_slot, force_bind_pose]: [u8; 2],
    [translation, axis]: [*const c_void; 2],
    radians: f32,
) -> i32 {
    const ENTRY: &str = "Slots_AttachToSlotWithOffsetImpl";
    if child == 0 || parent == 0 || name == 0 || saved_native_reader::object_is_valid(child) == 0 {
        return 0;
    }
    let Some(key) = saved_native_reader::object_slot_resource(parent) else {
        return 0;
    };
    let attach = || -> Result<bool> {
        // Standalone effects have no Animation component for forceBindPose to act on.
        ensure!(
            occupy_slot == 0 && force_bind_pose <= 1,
            "unsupported attachment flags"
        );
        let translation = unsafe { translation.cast::<[u8; 12]>().as_ref() }
            .context("missing attachment translation")?;
        let axis =
            unsafe { axis.cast::<[u8; 12]>().as_ref() }.context("missing attachment axis")?;
        let position = crate::native::read_vector3(*translation);
        let axis = crate::native::read_vector3(*axis);
        ensure!(
            position.iter().all(|v| v.is_finite()),
            "invalid attachment translation"
        );
        let rotation = attachment_rotation(axis, radians)?;
        let Some(mut slot) = read_slot_resource(key, |bytes| attachment_frame(bytes, name))? else {
            return Ok(false);
        };
        slot.resting_bone_frame = resolve_resting_slot_bone(parent, slot.bone_hash);
        saved_native_reader::attach_effect_to_slot(
            child,
            key,
            NativeTransform {
                position,
                rotation,
                parent: Some(NativeParent {
                    guid: parent,
                    slot_hash: name,
                    flags: [occupy_slot, 0],
                }),
            },
            slot,
        )
    };
    match attach() {
        Ok(attached) => i32::from(attached),
        Err(error) => {
            saved_native_reader::record_unimplemented(ENTRY);
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot attach effect {child:016X} to slot {name:08X} on {parent:016X}: {error:#}"
            );
            0
        }
    }
}

fn attachment_frame(bytes: &[u8], name: u32) -> Result<Option<NativeSlotFrame>> {
    let table = lot::parse_slot_table(bytes)?;
    let Some(slot) = table.attachment_slot(name)? else {
        return Ok(None);
    };
    // Routing slots are always static. The containment and FX categories use
    // either a matrix or a named bone, never both. Only a separate adjustment
    // row can offset that bone, and attachment_slot rejects these rows.
    let routing = table.routing.iter().any(|row| row.name_hash == name);
    let bone_hash = if routing { 0 } else { slot.bone_hash };
    let matrix = if bone_hash == 0 {
        slot.matrix
    } else {
        [IDENTITY[0], IDENTITY[1], IDENTITY[2]]
    };
    Ok(Some(NativeSlotFrame {
        matrix,
        bone_hash,
        resting_bone_frame: None,
    }))
}

fn resolve_resting_slot_bone(parent: u64, bone: u32) -> Option<[[f32; 4]; 3]> {
    if bone == 0 {
        return None;
    }
    let key = saved_native_reader::static_slot_rig(parent)?;
    let decoded = (|| -> Result<_> {
        let Some(bytes) = crate::object_factory::saved_or_catalog(key)? else {
            return Ok(None);
        };
        let rig = oh_formats::rig::parse(&bytes)?;
        Ok(resting_bone_frame(&rig, bone))
    })();
    match decoded {
        Ok(frame) => frame,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot resolve slot pose on {parent:016X} from rig {key}: {error:#}"
            );
            None
        }
    }
}

fn attachment_rotation(axis: [f32; 3], radians: f32) -> Result<[f32; 4]> {
    ensure!(
        axis.iter().all(|v| v.is_finite()) && radians.is_finite(),
        "invalid attachment rotation"
    );
    if radians == 0.0 {
        return Ok([0.0, 0.0, 0.0, 1.0]);
    }
    let norm = axis.iter().map(|v| v * v).sum::<f32>();
    ensure!(
        (norm - 1.0).abs() < 1.0e-4,
        "attachment axis is not a unit vector"
    );
    let (sin, cos) = (radians * 0.5).sin_cos();
    Ok([axis[0] * sin, axis[1] * sin, axis[2] * sin, cos])
}

pub(super) fn allocate_words(names: &[u32]) -> Result<*mut c_void> {
    if names.is_empty() {
        return Ok(ptr::null_mut());
    }
    ensure!(
        names.len() < i32::MAX as usize / size_of::<u32>(),
        "slot names exceed Mono array size"
    );
    let bytes = (names.len() + 1) * size_of::<u32>();
    let result = unsafe { CoTaskMemAlloc(bytes) }.cast::<u32>();
    ensure!(!result.is_null(), "cannot allocate slot names");
    // The count and names remain valid until SlotNamesMarshaler copies and frees the block.
    unsafe {
        result.write(names.len() as u32);
        ptr::copy_nonoverlapping(names.as_ptr(), result.add(1), names.len());
    }
    Ok(result.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" {
        fn CoTaskMemFree(block: *mut c_void);
    }

    /// Builds a one-chunk RCOL holding one routing, containment or FX row.
    fn table(name: u32, bone: u32, [routing, containment, fx]: [u32; 3]) -> Vec<u8> {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, routing, containment, fx, 0, 0, name, bone] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        if containment != 0 {
            chunk.extend_from_slice(&0u32.to_le_bytes());
        }
        for value in [
            1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.5, 0.0, 0.0, 1.0, 0.0,
        ] {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        chunk.extend_from_slice(&0u32.to_le_bytes());
        let mut bytes = Vec::new();
        for word in [
            3,
            1,
            0,
            0,
            1,
            1,
            0,
            lot::RSLT_TYPE,
            0,
            44,
            chunk.len() as u32,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&chunk);
        bytes
    }

    #[test]
    fn bone_slots_do_not_reapply_their_model_space_matrix() -> Result<()> {
        for row in [[0, 1, 0], [0, 0, 1]] {
            let bound = attachment_frame(&table(1, 3, row), 1)?.unwrap();
            assert_eq!(bound.bone_hash, 3);
            assert!(bound.resting_bone_frame.is_none());
            assert_eq!(bound.matrix, IDENTITY[..3]);
            let unbound = attachment_frame(&table(1, 0, row), 1)?.unwrap();
            assert_eq!(unbound.bone_hash, 0);
            assert_eq!(unbound.matrix[1][3], 2.5);
        }
        let route = attachment_frame(&table(1, 3, [1, 0, 0]), 1)?.unwrap();
        assert_eq!(route.bone_hash, 0);
        assert_eq!(route.matrix[1][3], 2.5);
        Ok(())
    }

    #[test]
    fn absent_slot_table_yields_no_names() {
        let buffer = slot_name_words(&SlotCategory::Containment, None).unwrap();
        assert!(buffer.is_null());
    }

    #[test]
    fn present_slot_table_yields_counted_names() {
        let bytes = table(0x0123_4567, 0, [0, 1, 0]);
        let buffer = slot_name_words(&SlotCategory::Containment, Some(&bytes)).unwrap();
        assert!(!buffer.is_null());
        let words = unsafe { std::slice::from_raw_parts(buffer.cast::<u32>(), 2) }.to_vec();
        unsafe { CoTaskMemFree(buffer) };
        assert_eq!(words, [1, 0x0123_4567]);
        assert!(slot_name_words(&SlotCategory::Routing, Some(&bytes))
            .unwrap()
            .is_null());
    }

    #[test]
    fn malformed_slot_table_is_still_an_error() {
        assert!(slot_name_words(&SlotCategory::Containment, Some(b"RCOL")).is_err());
    }
}
