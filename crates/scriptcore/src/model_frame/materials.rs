//! Complete per-group diffuse overrides and model-wide overlay bindings.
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

/// A lot-local surface. Tiles carry a layer, x/z and sector. Directed
/// edges carry an ID and side. Stairs carry the owner and railing ID.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct SurfaceMaterialV1 {
    pub owner: u64,
    pub instance: u64,
    pub type_id: u32,
    pub group: u32,
    pub kind: u32,
    pub layer: u32,
    pub x: i32,
    pub z: i32,
    pub edge: u32,
    pub side: u32,
}

pub type SurfaceSinkV1 = extern "system" fn(*mut c_void, *const SurfaceMaterialV1);
pub type VisitSurfaceMaterialsV1 =
    extern "system" fn(u64, u64, Option<SurfaceSinkV1>, *mut c_void) -> u64;

/// Return all current bindings only on a revision change. Undo can therefore
/// publish an empty frame and have the consumer restore its original palette.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_surface_materials_v1(
    lot: u64,
    previous: u64,
    sink: Option<SurfaceSinkV1>,
    context: *mut c_void,
) -> u64 {
    let Some(sink) = sink else {
        return previous;
    };
    let (revision, rows) = crate::design::swap::snapshot(lot, previous);
    for row in rows {
        sink(context, &row);
    }
    revision
}

/// A rug that lies on others: how many lie under it, one upon the other.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RugOrderV1 {
    pub guid: u64,
    pub under: u32,
    pub reserved: u32,
}

pub type RugOrderSinkV1 = extern "system" fn(*mut c_void, *const RugOrderV1);
pub type VisitRugOrderV1 = extern "system" fn(u64, Option<RugOrderSinkV1>, *mut c_void) -> u64;

/// Visits the rugs of all lots that lie on others, unless `previous` is still
/// the revision of their order. Returns the present revision.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_rug_order_v1(
    previous: u64,
    sink: Option<RugOrderSinkV1>,
    context: *mut c_void,
) -> u64 {
    let Some(sink) = sink else {
        return previous;
    };
    let (revision, rows) = crate::saved_native_reader::rug_order::snapshot(previous);
    for (guid, under) in rows {
        let row = RugOrderV1 {
            guid,
            under: under.into(),
            reserved: 0,
        };
        sink(context, &row);
    }
    revision
}

/// A zero LOD type applies to the whole model. Otherwise the row describes
/// the selected material of one mesh group, with zero for each absent texture.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObjectOverlayV1 {
    pub guid: u64,
    pub diffuse_instance: u64,
    pub specular_instance: u64,
    pub diffuse_type: u32,
    pub diffuse_group: u32,
    pub specular_type: u32,
    pub specular_group: u32,
    pub lod_instance: u64,
    pub lod_type: u32,
    pub lod_group: u32,
    pub mesh_group: u32,
}

pub type OverlaySinkV1 = extern "system" fn(*mut c_void, *const ObjectOverlayV1);
pub type VisitObjectOverlaysV1 =
    unsafe extern "system" fn(*const u64, usize, Option<OverlaySinkV1>, *mut c_void) -> i32;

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

#[cfg(any(native_stubs, test))]
pub(crate) fn collect_overlays<'a>(
    owners: &[u64],
    mut lookup: impl FnMut(u64) -> Option<&'a oh_world::native_objects::appearance::ModelDrawState>,
) -> Option<Vec<ObjectOverlayV1>> {
    use oh_formats::rcol::{TextureBinding, DIRT_OVERLAY, OVERLAY_SPEC};
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &guid in owners {
        let Some(draw) = lookup(guid) else { continue };
        let scratch = draw.scratch_overlay();
        if (scratch.is_none() && draw.bound_materials.is_empty()) || !seen.insert(guid) {
            continue;
        }
        let row = |textures: &[TextureBinding]| {
            let mut row = ObjectOverlayV1 {
                guid,
                ..Default::default()
            };
            for binding in textures {
                let key = binding.texture;
                match binding.parameter {
                    DIRT_OVERLAY => {
                        row.diffuse_type = key.type_id;
                        row.diffuse_group = key.group;
                        row.diffuse_instance = key.instance;
                    }
                    OVERLAY_SPEC => {
                        row.specular_type = key.type_id;
                        row.specular_group = key.group;
                        row.specular_instance = key.instance;
                    }
                    _ => {}
                }
            }
            row
        };
        if let Some(textures) = scratch {
            rows.push(row(&textures));
        }
        // Even a variant with no overlay replaces the group's base MATD.
        for variant in &draw.bound_materials {
            rows.push(ObjectOverlayV1 {
                lod_instance: variant.lod.instance,
                lod_group: variant.lod.group,
                lod_type: variant.lod.type_id,
                mesh_group: u32::try_from(variant.group).ok()?,
                ..row(&variant.textures)
            });
        }
    }
    Some(rows)
}

pub type SuppressedModelSinkV1 = extern "system" fn(*mut c_void, *const u64);
pub type VisitSuppressedModelsV1 =
    unsafe extern "system" fn(*const u64, usize, Option<SuppressedModelSinkV1>, *mut c_void) -> i32;

/// Return the IDs of models with their individual draw gate closed.
///
/// # Safety
/// The caller keeps the owner slice and callback context valid during this
/// synchronous visit. The callback must copy each ID before returning.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_suppressed_models_v1(
    ids: *const u64,
    count: usize,
    sink: Option<SuppressedModelSinkV1>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: the slice and sink obey the same contract as the material visitor.
    unsafe {
        visit(
            ids,
            count,
            sink,
            context,
            crate::saved_native_reader::scene_entry::suppressed_models,
        )
    }
}

/// The opacity of one model that is neither solid nor transparent.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FadedModelV1 {
    pub guid: u64,
    pub opacity: f32,
}

pub type FadedModelSinkV1 = extern "system" fn(*mut c_void, *const FadedModelV1);
pub type VisitFadedModelsV1 =
    unsafe extern "system" fn(*const u64, usize, Option<FadedModelSinkV1>, *mut c_void) -> i32;

/// Visits the half-transparent models among the owners. The rest are solid or
/// absent from the frame.
///
/// # Safety
/// The caller lends `count` aligned and initialized owner IDs, and a valid
/// context for all callbacks. A callback must not retain a borrowed row.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_faded_models_v1(
    ids: *const u64,
    count: usize,
    sink: Option<FadedModelSinkV1>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: the caller lends the ID array and callback context for this visit.
    unsafe {
        visit(
            ids,
            count,
            sink,
            context,
            crate::saved_native_reader::scene_entry::faded_models,
        )
    }
}

/// The geometry state that the scripts selected for one model.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeometryStateV1 {
    pub guid: u64,
    pub name: u32,
}

pub type GeometryStateSinkV1 = extern "system" fn(*mut c_void, *const GeometryStateV1);
pub type VisitGeometryStatesV1 =
    unsafe extern "system" fn(*const u64, usize, Option<GeometryStateSinkV1>, *mut c_void) -> i32;

/// The state each owner draws. An owner that draws its default triangles has no row.
#[cfg(any(native_stubs, test))]
pub(crate) fn collect_geometry<'a>(
    owners: &[u64],
    mut lookup: impl FnMut(u64) -> Option<&'a oh_world::native_objects::appearance::ModelDrawState>,
) -> Vec<GeometryStateV1> {
    owners
        .iter()
        .filter_map(|&guid| {
            // Groups without the selected name hold their base entry, named zero.
            let groups = &lookup(guid)?.bound_geometry;
            let name = groups.iter().map(|v| v.name).find(|&name| name != 0)?;
            Some(GeometryStateV1 { guid, name })
        })
        .collect()
}

/// The named material each owner draws. Only an owner whose model has the
/// name has a row.
#[cfg(any(native_stubs, test))]
pub(crate) fn collect_states<'a>(
    owners: &[u64],
    mut lookup: impl FnMut(u64) -> Option<&'a oh_world::native_objects::appearance::ModelDrawState>,
) -> Vec<GeometryStateV1> {
    owners
        .iter()
        .filter_map(|&guid| {
            // All groups are selected by the same name.
            let name = lookup(guid)?.bound_materials.first()?.name;
            Some(GeometryStateV1 { guid, name })
        })
        .collect()
}

/// Visits the models that draw a named material state, in the rows of the
/// geometry states.
///
/// # Safety
/// The caller lends `count` aligned and initialized owner IDs, and a valid
/// context for all callbacks. A callback must not retain a borrowed row.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_material_states_v1(
    ids: *const u64,
    count: usize,
    sink: Option<GeometryStateSinkV1>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: the caller lends the ID array and callback context for this visit.
    unsafe {
        visit(
            ids,
            count,
            sink,
            context,
            crate::saved_native_reader::scene_entry::material_states,
        )
    }
}

/// Visits the models that draw a named geometry state.
///
/// # Safety
/// The caller lends `count` aligned and initialized owner IDs, and a valid
/// context for all callbacks. A callback must not retain a borrowed row.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_geometry_states_v1(
    ids: *const u64,
    count: usize,
    sink: Option<GeometryStateSinkV1>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: the caller lends the ID array and callback context for this visit.
    unsafe {
        visit(
            ids,
            count,
            sink,
            context,
            crate::saved_native_reader::scene_entry::geometry_states,
        )
    }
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
    // SAFETY: the caller lends the ID array and callback context for this visit.
    unsafe {
        visit(
            ids,
            count,
            sink,
            context,
            crate::saved_native_reader::scene_entry::object_materials,
        )
    }
}

/// Visits model-wide overlays and all selected mesh groups outside the reader lock.
///
/// # Safety
/// The caller lends `count` aligned and initialized owner IDs, and a valid
/// context for all callbacks. A callback must not retain a borrowed row.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_object_overlays_v1(
    ids: *const u64,
    count: usize,
    sink: Option<OverlaySinkV1>,
    context: *mut c_void,
) -> i32 {
    // SAFETY: the caller lends the ID array and callback context for this visit.
    unsafe {
        visit(
            ids,
            count,
            sink,
            context,
            crate::saved_native_reader::scene_entry::object_overlays,
        )
    }
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
unsafe fn visit<T>(
    ids: *const u64,
    count: usize,
    sink: Option<extern "system" fn(*mut c_void, *const T)>,
    context: *mut c_void,
    snapshot: fn(&[u64]) -> Option<Vec<T>>,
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
    let Some(rows) = snapshot(owners) else {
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
    #[ignore = "requires OPENHOOD_GAME_DIR with installed 1.67.2 packages"]
    fn scratch_object_bindings_resolve_to_installed_textures() -> anyhow::Result<()> {
        use oh_vfs::{GameInstall, Vfs};
        use oh_world::native_objects::appearance::SCRATCH_FIXUP;
        let root = std::env::var("OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(std::path::Path::new(&root))?;
        let scratch = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
        let mut draw = ModelDrawState::default();
        draw.visual_overrides.insert(SCRATCH_FIXUP, Vec::new());
        for binding in draw.scratch_overlay().unwrap() {
            let entry = vfs.get(&binding.texture).expect("missing overlay texture");
            let data = vfs.read(&entry)?;
            let texture = oh_formats::texture::parse(&data)?;
            assert!(!texture.to_rgba8(0)?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn scratch_object_keeps_each_selected_group_for_restoration() {
        use oh_formats::rcol::{DIRT_OVERLAY, OVERLAY_SPEC};

        let key = |instance| Tgi {
            type_id: 17,
            group: 41,
            instance,
        };
        let material = |group, textures| MaterialVariant {
            lod: key(7),
            group,
            name: 6,
            material: key(9),
            textures,
        };
        let texture = |parameter, id| TextureBinding {
            parameter,
            texture: key(id),
        };
        let mut draw = ModelDrawState {
            bound_materials: vec![
                material(2, vec![texture(DIRT_OVERLAY, 4), texture(OVERLAY_SPEC, 5)]),
                material(3, vec![texture(DIFFUSE_MAP, 8)]),
                material(4, vec![texture(OVERLAY_SPEC, 9)]),
            ],
            ..Default::default()
        };
        let collect = |draw: &ModelDrawState| {
            collect_overlays(&[18, 27, 18], |guid| (guid == 18).then_some(draw)).unwrap()
        };
        let rows = collect(&draw);
        let base = ObjectOverlayV1 {
            guid: 18,
            lod_instance: 7,
            lod_type: 17,
            lod_group: 41,
            mesh_group: 2,
            ..Default::default()
        };
        assert_eq!(
            rows,
            [
                ObjectOverlayV1 {
                    diffuse_type: 17,
                    diffuse_group: 41,
                    diffuse_instance: 4,
                    specular_type: 17,
                    specular_group: 41,
                    specular_instance: 5,
                    ..base
                },
                ObjectOverlayV1 {
                    mesh_group: 3,
                    ..base
                },
                ObjectOverlayV1 {
                    mesh_group: 4,
                    specular_type: 17,
                    specular_group: 41,
                    specular_instance: 9,
                    ..base
                }
            ]
        );
        draw.visual_overrides
            .insert(oh_world::native_objects::appearance::SCRATCH_FIXUP, vec![]);
        let scratched = collect(&draw);
        assert_eq!(scratched[0].lod_type, 0);
        assert_eq!(scratched[1..], rows);
        draw.bound_materials.clear();
        assert_eq!(collect(&draw), scratched[..1]);
    }

    #[test]
    fn a_model_reports_the_state_that_one_of_its_groups_has() {
        use oh_formats::rcol::mlod::GeometryVariant;
        let lod = Tgi {
            type_id: 0x01d1_0f34,
            group: 0,
            instance: 1,
        };
        let group = |group, name| GeometryVariant {
            lod,
            group,
            name,
            indices: Vec::new(),
        };
        // Group zero does not have the selected state and holds its base entry.
        let selected = ModelDrawState {
            bound_geometry: vec![group(0, 0), group(1, 77)],
            ..Default::default()
        };
        let base = ModelDrawState {
            bound_geometry: vec![group(0, 0)],
            ..Default::default()
        };
        let rows = collect_geometry(&[5, 6, 7, 5], |guid| match guid {
            5 => Some(&selected),
            6 => Some(&base),
            _ => None,
        });
        let row = GeometryStateV1 { guid: 5, name: 77 };
        assert_eq!(rows, [row, row]);
    }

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
        // A lamp glow has no diffuse map, so its state goes by name.
        let state = GeometryStateV1 {
            guid: owner,
            name: 4,
        };
        let states = collect_states(&[17, owner], |id| (id == owner).then_some(&draw));
        assert_eq!(states, [state]);
        draw.bound_materials.clear();
        assert!(collect(&[owner], |_| Some(&draw)).unwrap().is_empty());
        assert!(collect_states(&[owner], |_| Some(&draw)).is_empty());
    }
}
