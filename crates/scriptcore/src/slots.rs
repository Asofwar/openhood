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

pub(super) use saved_native_reader::slot_links::{attach_to_slot, can_attach};

/// The host stores the direct-bone discriminator in a single byte. A
/// missing child does not write through the caller's pointer.
pub(super) unsafe fn parent_slot(child: u64, bone: *mut c_void) -> u32 {
    let Some(parent) = saved_native_reader::parent_attachment(child) else {
        return 0;
    };
    if !bone.is_null() {
        // SAFETY: the caller passes a writable by-reference Boolean.
        unsafe {
            bone.cast::<u8>()
                .write(u8::from(parent.is_some_and(|p| p.flags[1] != 0)))
        };
    }
    parent.map_or(0, |p| p.slot_hash)
}

unsafe fn read_offset(
    [translation, axis]: [*const c_void; 2],
    radians: f32,
    parent: NativeParent,
) -> Result<NativeTransform> {
    // SAFETY: both by-reference vectors are readable for twelve bytes.
    // Reading byte arrays avoids an alignment requirement on the Mono side.
    let position = unsafe { translation.cast::<[u8; 12]>().as_ref() }
        .context("missing attachment translation")?;
    let axis = unsafe { axis.cast::<[u8; 12]>().as_ref() }.context("missing attachment axis")?;
    let position = crate::native::read_vector3(*position);
    ensure!(
        position.iter().all(|v| v.is_finite()),
        "invalid attachment translation"
    );
    let rotation = attachment_rotation(crate::native::read_vector3(*axis), radians)?;
    Ok(NativeTransform {
        position,
        rotation,
        parent: Some(parent),
    })
}

/// Direct joints use the rig's name hash, independently of the RSLT table.
pub(super) unsafe fn attach_to_bone_with_offset(
    child: u64,
    parent: u64,
    bone: u32,
    [occupy, force]: [u8; 2],
    offset: [*const c_void; 2],
    radians: f32,
) -> i32 {
    let link = NativeParent {
        guid: parent,
        slot_hash: bone,
        flags: [u8::from(occupy != 0), 1],
    };
    // SAFETY: these are the two Vector3 references from the native entry.
    let Ok(local) = (unsafe { read_offset(offset, radians, link) }) else {
        saved_native_reader::record_unimplemented("Slots_AttachToBoneWithOffsetImpl");
        return 2;
    };
    saved_native_reader::slot_links::attach_bone(child, local, force != 0)
}

/// A query never acquires the slot or resets the parent's pose.
pub(super) unsafe fn can_attach_with_offset(
    child: u64,
    parent: u64,
    name: u32,
    coords: [*const c_void; 2],
    radians: f32,
) -> i32 {
    let link = NativeParent {
        guid: parent,
        slot_hash: name,
        flags: [0, 0],
    };
    // SAFETY: these are the two Vector3 references borrowed by the import.
    let Ok(offset) = (unsafe { read_offset(coords, radians, link) }) else {
        saved_native_reader::record_unimplemented("Slots_CanAttachToSlotWithOffsetImpl");
        return 2;
    };
    can_attach(child, parent, name, Some(offset))
}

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
    fn CoTaskMemFree(block: *mut c_void);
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
    vfs.find(&key)
        .map(|entry| decode(&vfs.read(&entry)?))
        .transpose()
}

/// Builds the name array for a slot component whose table may be absent.
///
/// A saved component can name an RSLT key that no package provides. Such a
/// component has no static rows, so the result is the same `null` as an empty table.
fn name_array(
    category: &SlotCategory,
    resource: Option<&[u8]>,
    allocate: fn(&[u32]) -> Result<*mut c_void>,
) -> Result<*mut c_void> {
    match resource {
        Some(bytes) => allocate(&category.parse_names(bytes)?),
        None => Ok(ptr::null_mut()),
    }
}

/// Returns a count-prefixed uint32 array owned by the custom Mono result marshaler.
pub(super) fn slot_names(guid: u64, category: SlotCategory) -> *mut c_void {
    names_with(guid, category, allocate_words)
}

/// The original engine import transfers a SAFEARRAY(VT_UI4) to its caller.
pub(super) fn native_slot_names(guid: u64, category: SlotCategory) -> *mut c_void {
    names_with(guid, category, crate::native::safearray::allocate)
}

fn names_with(
    guid: u64,
    category: SlotCategory,
    allocate: fn(&[u32]) -> Result<*mut c_void>,
) -> *mut c_void {
    let key = saved_native_reader::object_slot_resource(guid);
    // An absent table is not a failure: the component simply has no static slots.
    let result = match (key, &category) {
        (Some(key), _) => {
            find_slot_resource(key, |bytes| name_array(&category, Some(bytes), allocate))
                .map(|buffer| buffer.unwrap_or(ptr::null_mut()))
        }
        (None, SlotCategory::Routing) => built_names(guid, allocate),
        (None, SlotCategory::Containment) => Ok(ptr::null_mut()),
    };
    match result {
        Ok(buffer) => buffer,
        Err(error) => {
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\t{} for {guid:016X} from {} failed: {error:#}",
                category.entry_point(),
                key.map_or_else(|| String::from("the lot's parts"), |key| key.to_string())
            );
            saved_native_reader::record_unimplemented(category.entry_point());
            ptr::null_mut()
        }
    }
}

fn built_names(guid: u64, allocate: fn(&[u32]) -> Result<*mut c_void>) -> Result<*mut c_void> {
    let slots = saved_native_reader::rooms::built_slots(guid)?;
    if slots.is_empty() {
        return Ok(ptr::null_mut());
    }
    allocate(&slots.iter().map(|slot| slot.name_hash).collect::<Vec<_>>())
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
    let slot = match key {
        Some(key) => find_slot_resource(key, |bytes| {
            Ok(lot::parse_slot_table(bytes)?.named_slot(name).copied())
        })?
        .flatten(),
        None => saved_native_reader::rooms::built_slots(guid)?
            .into_iter()
            .find(|slot| slot.name_hash == name),
    };
    let Some(slot) = slot else {
        return Ok(None);
    };
    let pose = pose.context("unresolved slot owner pose")?;
    let mut local = crate::route_search::world_slots::local_matrix(&slot);
    // Water-relative containment slots override local Y after the RSLT adjustment.
    if slot.flags.unwrap_or_default() & 0x0080_0000 != 0 {
        let sea = saved_native_reader::ponds::with_water(|world| world.routing.sea_level)
            .flatten()
            .context("missing water-relative slot sea level")?;
        local[3][1] = sea - pose.position[1];
    }
    let frame = pose.transform_affine(std::array::from_fn(|axis| local.map(|row| row[axis])));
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

pub(super) fn slot_position(
    guid: u64,
    name: u32,
    age_gender_species: u32,
    is_exit_slot: u8,
) -> [f32; 3] {
    let position = || -> Result<[f32; 3]> {
        let Some(frame) = slot_frame(guid, name)? else {
            return Ok([0.0; 3]);
        };
        let [x, y, z, _] = saved_native_reader::rooms::portal_slot(
            guid,
            frame[3],
            age_gender_species,
            is_exit_slot != 0,
        )?;
        Ok([x, y, z])
    };
    position().unwrap_or_else(|error| {
        saved_native_reader::record_unimplemented("Slots_GetPositionOfSlotImpl");
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot resolve slot {name:08X} on {guid:016X}: {error:#}"
        );
        [0.0; 3]
    })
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
    let link = NativeParent {
        guid: parent,
        slot_hash: name,
        flags: [u8::from(occupy_slot != 0), 0],
    };
    // SAFETY: the caller supplied both by-reference vectors.
    let local = match unsafe { read_offset([translation, axis], radians, link) } {
        Ok(local) => local,
        Err(error) => {
            saved_native_reader::record_unimplemented(ENTRY);
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot read the offset of {child:016X} on {parent:016X}: {error:#}"
            );
            return 0;
        }
    };
    // Only a standalone effect on a saved parent may keep a bone slot
    // without a pose. Everything else is an ordinary slot attachment.
    if occupy_slot != 0 || !saved_native_reader::effect_on_saved_parent(child, parent) {
        let code =
            saved_native_reader::slot_links::attach_with_offset(child, local, force_bind_pose != 0);
        return i32::from(code == 0);
    }
    let Some(key) = saved_native_reader::object_slot_resource(parent) else {
        return 0;
    };
    let attach = || -> Result<bool> {
        let Some(mut slot) = read_slot_resource(key, |bytes| attachment_frame(bytes, name))? else {
            return Ok(false);
        };
        slot.resting_bone_frame = resolve_resting_slot_bone(parent, slot.bone_hash);
        saved_native_reader::attach_effect_to_slot(child, key, local, slot)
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
    // row can offset that bone.
    let routing = table.routing.iter().any(|row| row.name_hash == name);
    let bone_hash = if routing { 0 } else { slot.bone_hash };
    let matrix = if bone_hash == 0 {
        slot.frame()
    } else {
        slot.adjustment()
            .unwrap_or([IDENTITY[0], IDENTITY[1], IDENTITY[2]])
    };
    Ok(Some(NativeSlotFrame {
        matrix,
        record: slot.frame(),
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
    allocate_counted_words(names)
}

/// Allocate both results before transferring either of them to Mono.
pub(crate) fn allocate_word_pair(a: &[u32], b: &[u32]) -> Result<(*mut c_void, *mut c_void)> {
    let first = allocate_counted_words(a)?;
    match allocate_counted_words(b) {
        Ok(second) => Ok((first, second)),
        Err(error) => {
            // SAFETY: the first block still belongs to us on this path.
            unsafe { CoTaskMemFree(first) };
            Err(error)
        }
    }
}

/// A primary footprint with no areas still returns an allocated zero count.
pub(crate) fn allocate_counted_words(names: &[u32]) -> Result<*mut c_void> {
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

    /// Builds a one-chunk RCOL holding one routing, containment or FX row.
    fn table(name: u32, bone: u32, counts: [u32; 3]) -> Vec<u8> {
        adjusted_table(name, bone, counts, 0, None)
    }

    fn adjusted_table(
        name: u32,
        bone: u32,
        [routing, containment, fx]: [u32; 3],
        flags: u32,
        offset: Option<[f32; 6]>,
    ) -> Vec<u8> {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, routing, containment, fx, 0, 0, name, bone] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        if containment != 0 {
            chunk.extend_from_slice(&flags.to_le_bytes());
        }
        for value in [
            1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.5, 0.0, 0.0, 1.0, 0.0,
        ] {
            chunk.extend_from_slice(&value.to_le_bytes());
        }
        chunk.extend_from_slice(&u32::from(offset.is_some()).to_le_bytes());
        if let Some(offset) = offset {
            chunk.extend(0u32.to_le_bytes());
            chunk.extend(offset.into_iter().flat_map(f32::to_le_bytes));
        }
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
    fn plain_attachment_reports_native_codes_and_updates_script_queries() -> Result<()> {
        use crate::saved_native_reader::{
            add_object_to_managers, detach_from_parent, enable_slot, object_display_position,
            parent_id, stage_object, SavedNativeReader, TEST_WORLD,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance: 10,
        };
        let mut writer = PackageWriter::new();
        writer.add(key, &table(7, 0, [0, 1, 0]), false)?;
        let fx_key = Tgi {
            instance: 14,
            ..key
        };
        writer.add(fx_key, &table(8, 42, [0, 0, 1]), false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let _save = save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let stage = |slots| -> Result<u64> {
            let object = stage_object(
                Tgi {
                    type_id: oh_formats::types::OBJK,
                    ..key
                },
                None,
                slots,
                None,
                true,
                Appearance::from_catalog(false, false),
            )?;
            assert_eq!(
                add_object_to_managers(object.guid, 1, [4., 6., 2.], [0., 0., 1.]),
                1
            );
            Ok(object.guid)
        };
        let rider = stage(Some(Some(key)))?;
        let owner = stage(Some(Some(key)))?;
        let other = stage(None)?;
        let empty = stage(Some(None))?;
        assert_eq!(can_attach(0, 0, 7, None), 1001);
        assert_eq!(can_attach(rider, 0, 7, None), 1002);
        assert_eq!(can_attach(rider, other, 7, None), 3);
        assert_eq!(can_attach(rider, empty, 7, None), 4);
        assert_eq!(can_attach(rider, owner, 8, None), 4);
        // The fixture has no catalog mask. Even the zero offset query
        // must check it without attaching the rider.
        let zero = [0.0f32; 3];
        let xyz = zero.as_ptr().cast();
        assert_eq!(
            unsafe { can_attach_with_offset(rider, owner, 7, [xyz, xyz], 0.) },
            11
        );
        assert_eq!(parent_id(rider), 0);
        assert_eq!(attach_to_slot(0, 0, 7, 1, 0), 1001);
        assert_eq!(attach_to_slot(rider, 0, 7, 1, 0), 1002);
        assert_eq!(attach_to_slot(rider, other, 7, 1, 0), 3);
        assert_eq!(attach_to_slot(rider, empty, 7, 1, 0), 4);
        let mut output = [255u8; 2];
        // SAFETY: the first byte is the by-reference output, the second a guard.
        assert_eq!(unsafe { parent_slot(0, output.as_mut_ptr().cast()) }, 0);
        assert_eq!(output, [255, 255]);
        assert_eq!(unsafe { parent_slot(rider, output.as_mut_ptr().cast()) }, 0);
        assert_eq!(output, [0, 255]);
        assert_eq!(attach_to_slot(rider, owner, 8, 1, 0), 4);
        assert_eq!(enable_slot(owner, 7, 0), 1);
        assert_eq!(attach_to_slot(rider, owner, 7, 1, 0), 4);
        assert_eq!(can_attach(rider, owner, 7, None), 4);
        assert_eq!(enable_slot(owner, 7, 1), 1);
        assert_eq!(attach_to_slot(rider, owner, 7, 1, 0), 0);
        assert_eq!(parent_id(rider), owner);
        assert_eq!(unsafe { parent_slot(rider, output.as_mut_ptr().cast()) }, 7);
        assert_eq!(output, [0, 255]);
        assert_eq!(object_display_position(rider), [4., 8.5, 2.]);
        assert_eq!(attach_to_slot(rider, owner, 7, 0, 0), 1);
        assert_eq!(can_attach(other, owner, 7, None), 9);
        assert_eq!(can_attach(rider, owner, 7, None), 11);
        assert_eq!(parent_id(rider), owner);
        assert_eq!(attach_to_slot(other, owner, 7, 1, 0), 6);
        assert_eq!(attach_to_slot(owner, rider, 7, 1, 0), 7);
        assert_eq!(detach_from_parent(rider), 1);
        assert_eq!(parent_id(rider), 0);
        assert_eq!(object_display_position(rider), [4., 8.5, 2.]);
        assert_eq!(attach_to_slot(other, owner, 7, 1, 1), 0);
        assert!(saved_native_reader::destroy_dynamic(owner).is_some());
        assert_eq!(parent_id(other), 0);

        // Both rejections happen before the absent joint would be needed.
        let fx = stage(Some(Some(fx_key)))?;
        assert_eq!(attach_to_slot(other, fx, 8, 1, 0), 5);
        assert_eq!(can_attach(other, fx, 8, None), 5);
        assert_eq!(enable_slot(fx, 8, 0), 1);
        assert_eq!(attach_to_slot(other, fx, 8, 0, 0), 4);
        assert!(reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn offset_attachment_accepts_created_parents_and_ordinary_children() -> Result<()> {
        use crate::saved_native_reader::{
            add_object_to_managers, parent_id, stage_object, swarm, SavedNativeReader, TEST_WORLD,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance: 12,
        };
        let mut writer = PackageWriter::new();
        writer.add(key, &table(7, 0, [0, 1, 0]), false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let _save = save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let stage = |slots| -> Result<u64> {
            let object = stage_object(
                Tgi {
                    type_id: oh_formats::types::OBJK,
                    ..key
                },
                None,
                slots,
                None,
                true,
                Appearance::from_catalog(false, false),
            )?;
            assert_eq!(
                add_object_to_managers(object.guid, 1, [4., 6., 2.], [0., 0., 1.]),
                1
            );
            Ok(object.guid)
        };
        let pot = stage(Some(Some(key)))?;
        let plate = stage(Some(Some(key)))?;
        let steam = swarm::create(Some("openhoodSteam".into()));
        let shift = [0.0f32, 0.5, 0.0];
        let axis = [0.0f32; 3];
        let offset = [shift.as_ptr().cast(), axis.as_ptr().cast()];
        // SAFETY: both vectors outlive the calls.
        let attach = |child, occupy| unsafe {
            attach_to_slot_with_offset(child, pot, 7, [occupy, 0], offset, 0.)
        };
        assert_eq!(attach(steam, 0), 1);
        assert_eq!(attach(steam, 0), 0);
        assert_eq!(parent_id(steam), pot);
        assert_eq!(attach(plate, 1), 1);
        assert_eq!(parent_id(plate), pot);
        assert_eq!(attach(plate, 1), 0);
        assert!(reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn offset_attachment_to_a_bone_row_of_a_created_parent_without_a_rig_uses_the_record_frame(
    ) -> Result<()> {
        use crate::saved_native_reader::{
            add_object_to_managers, object_display_position, parent_id, stage_object, swarm,
            SavedNativeReader, TEST_WORLD,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance: 16,
        };
        let mut writer = PackageWriter::new();
        // One FX row that names a bone; its record matrix lifts by 2.5.
        writer.add(key, &table(8, 42, [0, 0, 1]), false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let _save = save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        // A catalog object without an Animation component has no rig.
        let lamp = stage_object(
            Tgi {
                type_id: oh_formats::types::OBJK,
                ..key
            },
            None,
            Some(Some(key)),
            None,
            true,
            Appearance::from_catalog(false, false),
        )?
        .guid;
        assert_eq!(
            add_object_to_managers(lamp, 1, [4., 6., 2.], [0., 0., 1.]),
            1
        );
        let glow = swarm::create(Some("openhoodGlow".into()));
        let shift = [0.0f32, 0.5, 0.0];
        let axis = [0.0f32; 3];
        let offset = [shift.as_ptr().cast(), axis.as_ptr().cast()];
        // SAFETY: both vectors outlive the calls.
        let attach = || unsafe { attach_to_slot_with_offset(glow, lamp, 8, [0, 1], offset, 0.) };
        assert_eq!(attach(), 1);
        assert_eq!(parent_id(glow), lamp);
        assert_eq!(object_display_position(glow), [4., 9., 2.]);
        assert_eq!(attach(), 0);
        assert!(reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn slot_position_keeps_the_world_point_without_a_portal() -> Result<()> {
        use crate::saved_native_reader::{
            add_object_to_managers, stage_object, SavedNativeReader, TEST_WORLD,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};

        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let slot_key = |i: usize| Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance: 3 + i as u64,
        };
        let mut writer = PackageWriter::new();
        let offset = Some([2.0, 1.5, 3.0, 0.0, 0.0, 0.0]);
        let rows = [
            (table(7, 3, [1, 0, 0]), [4.0, 8.5, 2.0]),
            (adjusted_table(7, 0, [0, 0, 1], 0, offset), [6.0, 10.0, 5.0]),
            (
                adjusted_table(7, 0, [0, 1, 0], 0x0080_0000, offset),
                [6.0, 13.0, 5.0],
            ),
        ];
        for (i, (bytes, _)) in rows.iter().enumerate() {
            writer.add(slot_key(i), bytes, false)?;
        }
        let package = Package::from_bytes(writer.finish()?)?;
        let _mount = save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.sea_level = Some(13.0);
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        for (i, (_, expected)) in rows.into_iter().enumerate() {
            let key = slot_key(i);
            let target = stage_object(
                Tgi {
                    type_id: oh_formats::types::OBJK,
                    ..key
                },
                None,
                Some(Some(key)),
                None,
                true,
                Appearance::from_catalog(false, false),
            )?;
            assert_eq!(
                add_object_to_managers(target.guid, 1, [4.0, 6.0, 2.0], [0.0, 0.0, 1.0]),
                1
            );
            for (ags, exit) in [(0, 0), (0x2108, 0), (0x2108, 1)] {
                assert_eq!(slot_position(target.guid, 7, ags, exit), expected);
            }
            let matrix = slot_matrix(target.guid, 7);
            assert_eq!(matrix[48..60], expected.map(f32::to_le_bytes).concat());
            assert_eq!(slot_position(target.guid, 0, 0x2108, 0), [0.0; 3]);
            assert_eq!(slot_position(target.guid, 8, 0x2108, 0), [0.0; 3]);
        }
        assert!(reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn an_object_in_a_slot_on_the_water_stands_at_the_height_of_the_sea() -> Result<()> {
        use crate::saved_native_reader::{
            add_object_to_managers, object_position, slot_links, stage_object, SavedNativeReader,
            TEST_WORLD,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};

        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance: 3,
        };
        let mut writer = PackageWriter::new();
        let bytes = adjusted_table(7, 0, [0, 1, 0], 0x0080_0000, None);
        writer.add(key, &bytes, false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let _mount = save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.sea_level = Some(13.0);
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        let stage = |slots| -> Result<u64> {
            let class = Tgi {
                type_id: oh_formats::types::OBJK,
                ..key
            };
            let look = Appearance::from_catalog(false, false);
            Ok(stage_object(class, None, Some(slots), None, true, look)?.guid)
        };
        let (post, boat) = (stage(Some(key))?, stage(None)?);
        for (guid, x) in [(post, 4.0), (boat, 90.0)] {
            assert_eq!(
                add_object_to_managers(guid, 1, [x, 6.0, 2.0], [0.0, 0.0, 1.0]),
                1
            );
        }
        assert_eq!(slot_links::attach_to_slot(boat, post, 7, 1, 0), 0);
        assert_eq!(object_position(boat), [4.0, 13.0, 2.0]);
        assert!(reader.unsupported_calls()?.is_empty());
        Ok(())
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

    /// An effect on a bone takes the adjustment in the frame of the bone, one
    /// without a bone after the recorded matrix.
    #[test]
    fn an_adjustment_moves_the_frame_of_a_slot_and_of_a_bone() -> Result<()> {
        let offset = Some([1., 2., 3., 0., 0., 0.]);
        for row in [[0, 1, 0], [0, 0, 1]] {
            for (bone, height) in [(3, 2.), (0, 4.5)] {
                let bytes = adjusted_table(1, bone, row, 0, offset);
                let bound = attachment_frame(&bytes, 1)?.unwrap();
                assert_eq!(bound.bone_hash, bone);
                let place = |frame: [[f32; 4]; 3]| frame.map(|row| row[3]);
                assert_eq!(place(bound.matrix), [1., height, 3.], "{row:?} {bone}");
                assert_eq!(place(bound.record), [1., 4.5, 3.], "{row:?} {bone}");
            }
        }
        Ok(())
    }

    /// A script attaches an object to a slot with an adjustment. Scripts read
    /// the static frame with it.
    #[test]
    fn a_script_attaches_an_object_to_an_adjusted_slot() -> Result<()> {
        use crate::saved_native_reader::{
            add_object_to_managers, object_position, slot_links, stage_object, SavedNativeReader,
            TEST_WORLD,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};

        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for bone in [0, 3] {
            let key = Tgi {
                type_id: lot::RSLT_TYPE,
                group: 0,
                instance: 4,
            };
            let mut writer = PackageWriter::new();
            let offset = Some([1., 0.5, 3., 0., 0., 0.]);
            writer.add(key, &adjusted_table(7, bone, [0, 1, 0], 0, offset), false)?;
            let package = Package::from_bytes(writer.finish()?)?;
            let _mount = save_resource_scope::mount_saved_world(package.into(), None, None)?;
            let reader = SavedNativeReader::mount(
                NativeObjects::from_saved([])?,
                [],
                vec![],
                1,
                vec![],
                Default::default(),
                None,
            )?;
            let stage = |slots| -> Result<u64> {
                let class = Tgi {
                    type_id: oh_formats::types::OBJK,
                    ..key
                };
                let look = Appearance::from_catalog(false, false);
                Ok(stage_object(class, None, Some(slots), None, true, look)?.guid)
            };
            let (shelf, plate) = (stage(Some(key))?, stage(None)?);
            for (guid, x) in [(shelf, 4.), (plate, 90.)] {
                let added = add_object_to_managers(guid, 1, [x, 6., 2.], [0., 0., 1.]);
                assert_eq!(added, 1);
            }
            assert_eq!(
                slot_links::attach_to_slot(plate, shelf, 7, 1, 0),
                0,
                "{bone}"
            );
            assert_eq!(object_position(plate), [5., 9., 5.], "{bone}");
            assert!(reader.unsupported_calls()?.is_empty(), "{bone}");
        }
        Ok(())
    }

    #[test]
    fn absent_slot_table_yields_no_names() {
        let buffer = name_array(&SlotCategory::Containment, None, allocate_words).unwrap();
        assert!(buffer.is_null());
    }

    #[test]
    fn present_slot_table_yields_counted_names() {
        let bytes = table(0x0123_4567, 0, [0, 1, 0]);
        let buffer = name_array(&SlotCategory::Containment, Some(&bytes), allocate_words).unwrap();
        assert!(!buffer.is_null());
        let words = unsafe { std::slice::from_raw_parts(buffer.cast::<u32>(), 2) }.to_vec();
        unsafe { CoTaskMemFree(buffer) };
        assert_eq!(words, [1, 0x0123_4567]);
        assert!(
            name_array(&SlotCategory::Routing, Some(&bytes), allocate_words)
                .unwrap()
                .is_null()
        );
    }

    #[test]
    fn malformed_slot_table_is_still_an_error() {
        assert!(name_array(&SlotCategory::Containment, Some(b"RCOL"), allocate_words).is_err());
    }

    #[test]
    fn direct_slot_exports_transfer_unsigned_name_arrays() -> Result<()> {
        use crate::native::safearray;
        for (category, rows) in [
            (SlotCategory::Routing, [1, 0, 0]),
            (SlotCategory::Containment, [0, 1, 0]),
        ] {
            let bytes = table(0x8123_4567, 0, rows);
            let array = name_array(&category, Some(&bytes), safearray::allocate)?;
            assert!(!array.is_null());
            // SAFETY: The original result belongs to this caller until destruction.
            let names = unsafe { safearray::read::<u32>(array) };
            unsafe { safearray::destroy(array) };
            assert_eq!(names, Some(Some(vec![0x8123_4567])));
            assert!(name_array(&category, None, safearray::allocate)?.is_null());
            assert!(name_array(&category, Some(b"RCOL"), safearray::allocate).is_err());
        }
        Ok(())
    }
}
