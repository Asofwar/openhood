//! Borrow the mounted world's scene resources synchronously. Only new
//! revisions allocate a texture or decode a sculpture in the viewer.
use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use oh_scriptcore::model_frame::media::{
    SceneMediaV1, VisitSceneMediaV1, GLASS, MODEL, PAINTING, PRELOAD, SCULPTURE, SCULPTURE_NORMAL,
    VIDEO,
};
use oh_ui::lot_data::viewer::{CreatedModel, LiveMedia, MediaCommand, OpenLot};
use std::ffi::c_void;

#[derive(Default)]
struct Snapshot {
    media: LiveMedia,
    count: usize,
    error: Option<anyhow::Error>,
}

pub(super) fn publish(
    visit: VisitSceneMediaV1,
    lot: &mut OpenLot,
    created: &[CreatedModel],
) -> Result<()> {
    let mut owners = lot.material_owners().to_vec();
    owners.extend(created.iter().map(|model| model.guid));
    owners.sort_unstable();
    owners.dedup();
    let mut snapshot = Snapshot {
        media: lot.begin_scene_media(),
        ..Default::default()
    };
    // SAFETY: the versioned visitor neither retains the context nor calls
    // the sink concurrently. Both slices outlive its last invocation.
    let count = unsafe {
        visit(
            owners.as_ptr(),
            owners.len(),
            Some(collect),
            std::ptr::from_mut(&mut snapshot).cast(),
        )
    };
    if let Some(error) = snapshot.error {
        return Err(error);
    }
    ensure!(
        usize::try_from(count).ok() == Some(snapshot.count),
        "incomplete object media snapshot"
    );
    lot.set_scene_media(snapshot.media);
    Ok(())
}

extern "system" fn collect(context: *mut c_void, row: *const SceneMediaV1) {
    if context.is_null() || row.is_null() {
        return;
    }
    // SAFETY: both arguments are borrowed by the synchronous call above.
    let (snapshot, row) = unsafe { (&mut *context.cast::<Snapshot>(), &*row) };
    if snapshot.error.is_some() {
        return;
    }
    if row.len > isize::MAX as usize || (row.len != 0 && row.bytes.is_null()) {
        return;
    }
    let bytes = if row.len == 0 {
        &[]
    } else {
        // SAFETY: the runtime owns the payload until this callback returns.
        unsafe { std::slice::from_raw_parts(row.bytes, row.len) }
    };
    let key = Tgi {
        instance: row.instance,
        type_id: row.type_id,
        group: row.group,
    };
    let size = [row.width, row.height];
    let command = match row.kind {
        PRELOAD => MediaCommand::Preload,
        GLASS => MediaCommand::BurnedGlass,
        SCULPTURE => MediaCommand::Sculpture {
            ice: row.value & 0x7f == 16,
            parameters: row.parameters,
        },
        SCULPTURE_NORMAL => MediaCommand::SculptureNormal,
        MODEL => MediaCommand::Model(bytes),
        VIDEO => MediaCommand::Video { size, rgba: bytes },
        PAINTING => MediaCommand::Painting {
            level: row.value,
            size,
            rgba: bytes,
        },
        _ => return,
    };
    snapshot.error = snapshot
        .media
        .push(row.owner, row.revision, key, command)
        .err();
    snapshot.count += 1;
}
