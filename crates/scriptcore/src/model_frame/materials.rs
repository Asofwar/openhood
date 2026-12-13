//! Complete per-group diffuse overrides for the lot's saved placement IDs.
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectMaterialV1 {
    pub guid: u64,
    pub lod_instance: u64,
    pub diffuse_instance: u64,
    pub lod_type: u32,
    pub lod_group: u32,
    pub mesh_group: u32,
    pub diffuse_type: u32,
    pub diffuse_group: u32,
}

pub type MaterialSinkV1 = extern "system" fn(*mut c_void, *const ObjectMaterialV1);
pub type VisitObjectMaterialsV1 =
    unsafe extern "system" fn(*const u64, usize, Option<MaterialSinkV1>, *mut c_void) -> i32;

#[cfg(any(native_stubs, test))]
pub(crate) fn collect<'a>(
    owners: &[u64],
    mut lookup: impl FnMut(u64) -> Option<&'a oh_world::native_objects::appearance::ModelDrawState>,
) -> Option<Vec<ObjectMaterialV1>> {
    let mut rows = Vec::new();
    for &guid in owners {
        let Some(draw) = lookup(guid) else { continue };
        for variant in &draw.bound_materials {
            let Some(diffuse) = variant
                .textures
                .iter()
                .find(|binding| binding.parameter == oh_formats::rcol::DIFFUSE_MAP)
                .map(|binding| binding.texture)
            else {
                continue;
            };
            rows.push(ObjectMaterialV1 {
                guid,
                lod_instance: variant.lod.instance,
                diffuse_instance: diffuse.instance,
                lod_type: variant.lod.type_id,
                lod_group: variant.lod.group,
                mesh_group: u32::try_from(variant.group).ok()?,
                diffuse_type: diffuse.type_id,
                diffuse_group: diffuse.group,
            });
        }
    }
    Some(rows)
}

/// Visits a complete snapshot outside the reader lock.
///
/// # Safety
/// The caller lends `count` aligned and initialized owner IDs, and a valid
/// context for all callbacks. A callback must not retain a borrowed row.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_object_materials_v1(
    ids: *const u64,
    count: usize,
    sink: Option<MaterialSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    if count == 0 {
        return 0;
    }
    if ids.is_null() || count > isize::MAX as usize / size_of::<u64>() {
        return -1;
    }
    // SAFETY: the slice is borrowed synchronously as required by the ABI.
    let owners = unsafe { std::slice::from_raw_parts(ids, count) };
    let Some(rows) = crate::saved_native_reader::scene_entry::object_materials(owners) else {
        return -1;
    };
    let Ok(sent) = i32::try_from(rows.len()) else {
        return -1;
    };
    for row in &rows {
        sink(context, row);
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::Tgi;
    use oh_formats::rcol::{MaterialVariant, TextureBinding, DIFFUSE_MAP};
    use oh_world::native_objects::appearance::ModelDrawState;

    #[test]
    fn only_the_requested_owner_and_the_selected_diffuse_reach_the_frame() {
        let owner = (1 << 46) + 17;
        let key = |n| Tgi {
            type_id: 3,
            group: n,
            instance: u64::MAX - u64::from(n),
        };
        let mut row = MaterialVariant {
            lod: key(1),
            group: 8,
            name: 4,
            material: key(2),
            textures: vec![TextureBinding {
                parameter: 1,
                texture: key(3),
            }],
        };
        let mut draw = ModelDrawState::default();
        draw.bound_materials.push(row.clone());
        row.textures.push(TextureBinding {
            parameter: DIFFUSE_MAP,
            texture: key(4),
        });
        row.group = 9;
        draw.bound_materials.push(row);
        let selected = collect(&[17, owner], |id| (id == owner).then_some(&draw)).unwrap();
        assert_eq!(
            selected,
            [ObjectMaterialV1 {
                guid: owner,
                lod_instance: key(1).instance,
                diffuse_instance: key(4).instance,
                lod_type: 3,
                lod_group: 1,
                mesh_group: 9,
                diffuse_type: 3,
                diffuse_group: 4,
            }]
        );
        draw.bound_materials.clear();
        assert!(collect(&[owner], |_| Some(&draw)).unwrap().is_empty());
    }
}
