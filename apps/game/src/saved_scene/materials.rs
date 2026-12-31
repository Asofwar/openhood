//! Read the live materials of saved and newly created placements.
use std::{collections::BTreeSet, ffi::c_void};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_render::preview::PreparedTexture;
use oh_scriptcore::model_frame::materials::{
    FadedModelV1, GeometryStateV1, ObjectMaterialV1, ObjectOverlayV1, RugOrderV1,
    SurfaceMaterialV1, VisitFadedModelsV1, VisitGeometryStatesV1, VisitObjectMaterialsV1,
    VisitObjectOverlaysV1, VisitRugOrderV1, VisitSuppressedModelsV1, VisitSurfaceMaterialsV1,
};
use oh_scriptcore::ui_image_frame::VisitUiImageBytesV1;
use oh_ui::lot_data::viewer::{CreatedModel, ObjectMaterial, ObjectOverlay, SurfaceMaterial};

#[derive(Clone, Copy)]
pub(super) struct Source {
    colors: VisitObjectMaterialsV1,
    overlays: VisitObjectOverlaysV1,
    suppressed: VisitSuppressedModelsV1,
    faded: VisitFadedModelsV1,
    geometry: VisitGeometryStatesV1,
    states: VisitGeometryStatesV1,
    bytes: VisitUiImageBytesV1,
    surfaces: VisitSurfaceMaterialsV1,
    rugs: VisitRugOrderV1,
}

pub(super) fn load(library: &libloading::Library) -> Result<Source> {
    // SAFETY: the saved-world DLL supplies this synchronous versioned visitor.
    let visit =
        unsafe { library.get::<VisitObjectMaterialsV1>(b"oh_saved_visit_object_materials_v1") }
            .context("find the saved object material visitor")?;
    // SAFETY: the same DLL supplies the complete per-placement overlay visitor.
    let overlays =
        unsafe { library.get::<VisitObjectOverlaysV1>(b"oh_saved_visit_object_overlays_v1") }
            .context("find the object overlay visitor")?;
    // SAFETY: the same DLL lends one model ID at a time during the call.
    let suppressed =
        unsafe { library.get::<VisitSuppressedModelsV1>(b"oh_saved_visit_suppressed_models_v1") }
            .context("find the suppressed model visitor")?;
    // SAFETY: the same DLL lends one row at a time during the call.
    let faded = unsafe { library.get::<VisitFadedModelsV1>(b"oh_saved_visit_faded_models_v1") }
        .context("find the faded model visitor")?;
    // SAFETY: the same DLL lends one row at a time during the call.
    let geometry =
        unsafe { library.get::<VisitGeometryStatesV1>(b"oh_saved_visit_geometry_states_v1") }
            .context("find the geometry state visitor")?;
    // SAFETY: the material states come in the rows of the geometry states.
    let states =
        unsafe { library.get::<VisitGeometryStatesV1>(b"oh_saved_visit_material_states_v1") }
            .context("find the material state visitor")?;
    // SAFETY: encoded design images have the same visitor ABI as the HUD.
    let bytes = unsafe { library.get::<VisitUiImageBytesV1>(b"oh_visit_ui_image_bytes_v1") }
        .context("find the material image visitor")?;
    // SAFETY: this DLL supplies the versioned lot material visitor.
    let surfaces =
        unsafe { library.get::<VisitSurfaceMaterialsV1>(b"oh_saved_visit_surface_materials_v1") }
            .context("find the building material visitor")?;
    // SAFETY: the same DLL lends one row at a time during the call.
    let rugs = unsafe { library.get::<VisitRugOrderV1>(b"oh_saved_visit_rug_order_v1") }
        .context("find the rug order visitor")?;
    Ok(Source {
        rugs: *rugs,
        surfaces: *surfaces,
        bytes: *bytes,
        colors: *visit,
        overlays: *overlays,
        suppressed: *suppressed,
        faded: *faded,
        geometry: *geometry,
        states: *states,
    })
}

impl Source {
    /// The rugs that lie on others, with the number of those under each.
    pub(super) fn rugs(&self, previous: u64) -> (u64, Vec<(u64, u16)>) {
        extern "system" fn collect(context: *mut c_void, row: *const RugOrderV1) {
            // SAFETY: the synchronous provider borrows each row through this callback.
            let (rows, row) = unsafe { (&mut *context.cast::<Vec<(u64, u16)>>(), *row) };
            rows.push((row.guid, u16::try_from(row.under).unwrap_or(u16::MAX)));
        }
        let mut rows = Vec::new();
        let context = std::ptr::from_mut(&mut rows).cast();
        let revision = (self.rugs)(previous, Some(collect), context);
        (revision, rows)
    }

    pub(super) fn surfaces(&self, lot: u64, previous: u64) -> (u64, Vec<SurfaceMaterial>) {
        extern "system" fn collect(context: *mut c_void, source: *const SurfaceMaterialV1) {
            // SAFETY: the synchronous provider borrows each row through this callback.
            let (rows, row) = unsafe { (&mut *context.cast::<Vec<SurfaceMaterial>>(), *source) };
            rows.push(SurfaceMaterial {
                kind: row.kind,
                owner: row.owner,
                layer: row.layer,
                tile: [row.x, row.z],
                edge: row.edge,
                side: row.side,
                diffuse: Tgi {
                    type_id: row.type_id,
                    group: row.group,
                    instance: row.instance,
                },
            });
        }
        let mut rows = Vec::new();
        let revision = (self.surfaces)(
            lot,
            previous,
            Some(collect),
            std::ptr::from_mut(&mut rows).cast(),
        );
        (revision, rows)
    }

    pub(super) fn design_image(&self, key: Tgi) -> Result<Option<PreparedTexture>> {
        extern "system" fn copy(context: *mut c_void, bytes: *const u8, len: usize) {
            if bytes.is_null() || len > isize::MAX as usize {
                return;
            }
            // SAFETY: the caller owns the buffer throughout the synchronous visit.
            unsafe {
                (*context.cast::<Vec<u8>>())
                    .extend_from_slice(std::slice::from_raw_parts(bytes, len));
            }
        }
        let mut encoded = Vec::<u8>::new();
        let count = (self.bytes)(
            key.type_id,
            key.group,
            key.instance,
            Some(copy),
            std::ptr::from_mut(&mut encoded).cast(),
        );
        if count == 0 {
            return Ok(None);
        }
        ensure!(
            count == 1 && !encoded.is_empty(),
            "invalid design image frame"
        );
        super::hud::particle_image(key.type_id, &encoded)
    }

    pub(super) fn suppressed(&self, owners: &[u64]) -> Result<Vec<u64>> {
        read_ids(self.suppressed, owners).context("suppressed models")
    }

    pub(super) fn snapshot(&self, saved: &[u64], created: &[CreatedModel]) -> Result<Snapshot> {
        let mut all;
        let owners = if created.is_empty() {
            saved
        } else {
            all = saved.to_vec();
            all.extend(created.iter().map(|m| m.guid));
            all.sort_unstable();
            all.dedup();
            &all
        };
        Ok((
            read(self.colors, owners)?,
            read_overlays(self.overlays, owners)?,
            read_faded(self.faded, owners)?,
            read_states(self.geometry, owners)?,
            read_states(self.states, owners)?,
        ))
    }
}

fn read_ids(visit: VisitSuppressedModelsV1, owners: &[u64]) -> Result<Vec<u64>> {
    extern "system" fn copy(context: *mut c_void, id: *const u64) {
        // SAFETY: the synchronous callback receives a live ID and the output vector.
        unsafe { (*context.cast::<Vec<u64>>()).push(*id) };
    }
    let mut result: Vec<u64> = Vec::new();
    // SAFETY: both slices live through the entire synchronous call.
    let n = unsafe {
        visit(
            owners.as_ptr(),
            owners.len(),
            Some(copy),
            std::ptr::from_mut(&mut result).cast(),
        )
    };
    ensure!(
        usize::try_from(n).ok() == Some(result.len()),
        "incomplete object frame"
    );
    Ok(result)
}

/// An image if it can be read. An unreadable one costs its objects that image
/// alone: they keep the look of their model, and the log names it once.
pub(super) fn readable<T>(
    named: &mut BTreeSet<Tgi>,
    key: Tgi,
    image: Result<Option<T>>,
) -> Option<T> {
    image.unwrap_or_else(|error| {
        if named.insert(key) {
            eprintln!("Design image {key} cannot be read: {error:#}");
        }
        None
    })
}

#[test]
fn an_unreadable_design_image_is_named_once_and_ends_no_frame() {
    let key = Tgi {
        type_id: 1,
        group: 2,
        instance: 3,
    };
    let mut named = BTreeSet::new();
    let broken = || Err::<Option<u8>, _>(anyhow::anyhow!("not an image"));
    assert_eq!(readable(&mut named, key, broken()), None);
    assert_eq!(readable(&mut named, key, broken()), None);
    assert_eq!(named.len(), 1);
    assert_eq!(readable(&mut named, key, Ok(Some(7))), Some(7));
}

/// The materials, the overlays, the opacity of half-transparent models, the
/// selected geometry states and the selected material states.
type Snapshot = (
    Vec<ObjectMaterial>,
    Vec<ObjectOverlay>,
    Vec<(u64, f32)>,
    Vec<(u64, u32)>,
    Vec<(u64, u32)>,
);

fn read(visit: VisitObjectMaterialsV1, owners: &[u64]) -> Result<Vec<ObjectMaterial>> {
    let mut rows = Vec::new();
    // SAFETY: both the immutable ID array and the result vector stay live for the call.
    let count = unsafe {
        visit(
            owners.as_ptr(),
            owners.len(),
            Some(collect),
            (&mut rows as *mut Vec<ObjectMaterial>).cast(),
        )
    };
    ensure!(
        usize::try_from(count).ok() == Some(rows.len()),
        "incomplete saved object material frame"
    );
    Ok(rows)
}

extern "system" fn collect(context: *mut c_void, row: *const ObjectMaterialV1) {
    // SAFETY: read owns this vector. The DLL lends a valid record until return.
    let (rows, row) = unsafe { (&mut *context.cast::<Vec<ObjectMaterial>>(), *row) };
    rows.push(ObjectMaterial {
        guid: row.guid,
        lod: Tgi {
            type_id: row.lod_type,
            group: row.lod_group,
            instance: row.lod_instance,
        },
        group: row.mesh_group as usize,
        diffuse: Tgi {
            type_id: row.diffuse_type,
            group: row.diffuse_group,
            instance: row.diffuse_instance,
        },
    });
}

fn read_overlays(visit: VisitObjectOverlaysV1, owners: &[u64]) -> Result<Vec<ObjectOverlay>> {
    let mut rows = Vec::new();
    // SAFETY: the caller retains the ID array and output vector throughout the visit.
    let count = unsafe {
        visit(
            owners.as_ptr(),
            owners.len(),
            Some(collect_overlay),
            std::ptr::from_mut(&mut rows).cast(),
        )
    };
    ensure!(
        usize::try_from(count).ok() == Some(rows.len()),
        "incomplete object overlay frame"
    );
    Ok(rows)
}

/// The owners that are half transparent, with their opacity.
fn read_faded(visit: VisitFadedModelsV1, owners: &[u64]) -> Result<Vec<(u64, f32)>> {
    extern "system" fn collect(context: *mut c_void, row: *const FadedModelV1) {
        // SAFETY: read_faded owns the vector and the visitor lends a valid row.
        let (rows, row) = unsafe { (&mut *context.cast::<Vec<(u64, f32)>>(), *row) };
        rows.push((row.guid, row.opacity));
    }
    let mut rows = Vec::new();
    // SAFETY: the ID array and the output vector outlive the synchronous visit.
    let count = unsafe {
        visit(
            owners.as_ptr(),
            owners.len(),
            Some(collect),
            std::ptr::from_mut(&mut rows).cast(),
        )
    };
    ensure!(
        usize::try_from(count).ok() == Some(rows.len()),
        "incomplete faded model frame"
    );
    Ok(rows)
}

/// The owners that draw a named geometry or material state, with the hash of
/// the name.
fn read_states(visit: VisitGeometryStatesV1, owners: &[u64]) -> Result<Vec<(u64, u32)>> {
    extern "system" fn collect(context: *mut c_void, row: *const GeometryStateV1) {
        // SAFETY: read_states owns the vector and the visitor lends a valid row.
        let (rows, row) = unsafe { (&mut *context.cast::<Vec<(u64, u32)>>(), *row) };
        rows.push((row.guid, row.name));
    }
    let mut rows = Vec::new();
    // SAFETY: the ID array and the output vector outlive the synchronous visit.
    let count = unsafe {
        visit(
            owners.as_ptr(),
            owners.len(),
            Some(collect),
            std::ptr::from_mut(&mut rows).cast(),
        )
    };
    ensure!(
        usize::try_from(count).ok() == Some(rows.len()),
        "incomplete model state frame"
    );
    Ok(rows)
}

extern "system" fn collect_overlay(context: *mut c_void, row: *const ObjectOverlayV1) {
    // SAFETY: the synchronous visitor lends one record and read_overlays owns the vector.
    let (rows, row) = unsafe { (&mut *context.cast::<Vec<ObjectOverlay>>(), *row) };
    let key = |type_id, group, instance| {
        (type_id != 0).then_some(Tgi {
            type_id,
            group,
            instance,
        })
    };
    rows.push(ObjectOverlay {
        guid: row.guid,
        group: key(row.lod_type, row.lod_group, row.lod_instance)
            .map(|lod| (lod, row.mesh_group as usize)),
        diffuse: key(row.diffuse_type, row.diffuse_group, row.diffuse_instance),
        specular: key(row.specular_type, row.specular_group, row.specular_instance),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::model_frame::materials::MaterialSinkV1;

    #[test]
    fn overlays_preserve_full_keys_empty_groups_and_reject_incomplete_snapshots() -> Result<()> {
        use oh_scriptcore::model_frame::materials::OverlaySinkV1;
        unsafe extern "system" fn visit(
            ids: *const u64,
            count: usize,
            sink: Option<OverlaySinkV1>,
            context: *mut c_void,
        ) -> i32 {
            if count == 0 {
                return 0;
            }
            let mut row = ObjectOverlayV1 {
                // SAFETY: the caller lends at least one ID when count is positive.
                guid: unsafe { *ids },
                diffuse_type: 12,
                diffuse_group: 13,
                diffuse_instance: (1 << 54) + 5,
                specular_type: 14,
                specular_group: 15,
                specular_instance: u64::MAX - 2,
                ..Default::default()
            };
            let send = sink.unwrap();
            send(context, &row);
            row.lod_type = 16;
            row.lod_group = 17;
            row.lod_instance = 1 << 40;
            row.mesh_group = 8;
            row.diffuse_type = 0;
            row.specular_type = 0;
            send(context, &row);
            count as i32 + 1
        }
        let id = (1u64 << 61) + 4;
        let rows = read_overlays(visit, &[id])?;
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            ObjectOverlay {
                guid: id,
                group: None,
                diffuse: Some(Tgi {
                    type_id: 12,
                    group: 13,
                    instance: (1 << 54) + 5
                }),
                specular: Some(Tgi {
                    type_id: 14,
                    group: 15,
                    instance: u64::MAX - 2
                })
            }
        );
        assert_eq!(
            rows[1],
            ObjectOverlay {
                guid: id,
                group: Some((
                    Tgi {
                        type_id: 16,
                        group: 17,
                        instance: 1 << 40
                    },
                    8
                )),
                diffuse: None,
                specular: None
            }
        );
        assert!(read_overlays(visit, &[])?.is_empty());
        assert!(read_overlays(visit, &[id, 5]).is_err());
        Ok(())
    }

    #[test]
    fn faded_models_keep_their_owner_and_reject_a_partial_frame() -> Result<()> {
        use oh_scriptcore::model_frame::materials::FadedModelSinkV1;
        unsafe extern "system" fn visit(
            ids: *const u64,
            count: usize,
            sink: Option<FadedModelSinkV1>,
            context: *mut c_void,
        ) -> i32 {
            let row = FadedModelV1 {
                // SAFETY: the test always lends at least one ID.
                guid: unsafe { *ids },
                opacity: 0.25,
            };
            sink.unwrap()(context, &row);
            count as i32
        }
        let id = (1 << 61) + 4;
        assert_eq!(read_faded(visit, &[id])?, [(id, 0.25)]);
        assert!(read_faded(visit, &[id, 5]).is_err());
        Ok(())
    }

    #[test]
    fn the_snapshot_preserves_full_keys_and_rejects_partial_frames() -> Result<()> {
        unsafe extern "system" fn visit(
            ids: *const u64,
            count: usize,
            sink: Option<MaterialSinkV1>,
            ctx: *mut c_void,
        ) -> i32 {
            if count == 0 {
                return 0;
            }
            let row = ObjectMaterialV1 {
                // SAFETY: read supplies at least one ID in this branch.
                guid: unsafe { *ids },
                lod_instance: 1 << 43,
                diffuse_instance: u64::MAX - 12,
                lod_type: 91,
                lod_group: 92,
                mesh_group: 5,
                diffuse_type: 93,
                diffuse_group: 94,
            };
            sink.unwrap()(ctx, &row);
            count as i32
        }
        let owner = (1 << 50) + 123;
        let rows = read(visit, &[owner])?;
        assert_eq!(
            rows,
            [ObjectMaterial {
                guid: owner,
                lod: Tgi {
                    type_id: 91,
                    group: 92,
                    instance: 1 << 43
                },
                group: 5,
                diffuse: Tgi {
                    type_id: 93,
                    group: 94,
                    instance: u64::MAX - 12
                },
            }]
        );
        assert!(read(visit, &[])?.is_empty());
        assert!(read(visit, &[owner, 4]).is_err());
        Ok(())
    }
}
