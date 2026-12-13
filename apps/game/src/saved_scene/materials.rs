//! Read the saved placements' complete set of named diffuse bindings.
use std::ffi::c_void;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_scriptcore::model_frame::materials::{ObjectMaterialV1, VisitObjectMaterialsV1};
use oh_ui::lot_data::viewer::ObjectMaterial;

pub(super) fn load(library: &libloading::Library) -> Result<VisitObjectMaterialsV1> {
    // SAFETY: the saved-world DLL supplies this synchronous versioned visitor.
    let visit =
        unsafe { library.get::<VisitObjectMaterialsV1>(b"oh_saved_visit_object_materials_v1") }
            .context("find the saved object material visitor")?;
    Ok(*visit)
}

pub(super) fn read(visit: VisitObjectMaterialsV1, owners: &[u64]) -> Result<Vec<ObjectMaterial>> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::model_frame::materials::MaterialSinkV1;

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
