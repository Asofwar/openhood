//! Read the DLL's complete set of created catalog models before preparing the lot.
use std::ffi::c_void;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_scriptcore::model_frame::{CreatedModelV1, VisitModelFrameV1};
use oh_ui::lot_data::viewer::CreatedModel;

pub(super) fn load(library: &libloading::Library) -> Result<VisitModelFrameV1> {
    // SAFETY: the saved-world library owns this typed export for the whole frame loop.
    let visit = unsafe { library.get::<VisitModelFrameV1>(b"oh_saved_visit_model_frame_v1") }
        .context("find the created model frame visitor")?;
    Ok(*visit)
}

pub(super) fn read(visit: VisitModelFrameV1, lot: u64) -> Result<Vec<CreatedModel>> {
    let mut nodes = Vec::<CreatedModel>::new();
    let count = visit(lot, Some(collect), (&mut nodes as *mut Vec<_>).cast());
    ensure!(
        usize::try_from(count).ok() == Some(nodes.len()),
        "created model frame unavailable or incomplete"
    );
    Ok(nodes)
}

extern "system" fn collect(context: *mut c_void, node: *const CreatedModelV1) {
    // SAFETY: read supplies the vector and ScriptCore lends a valid node for this callback.
    let (nodes, node) = unsafe { (&mut *context.cast::<Vec<CreatedModel>>(), *node) };
    nodes.push(CreatedModel {
        guid: node.guid,
        handle: node.handle,
        key: Tgi {
            type_id: node.type_id,
            group: node.group,
            instance: node.instance,
        },
        world: node.world,
        level: node.level,
        in_room: node.room > 0,
        allow_hiding: node.allow_hiding != 0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::model_frame::ModelSinkV1;

    #[test]
    fn copies_full_model_identity_pose_and_visibility_and_rejects_a_partial_visitor() -> Result<()>
    {
        extern "system" fn visit(lot: u64, sink: Option<ModelSinkV1>, context: *mut c_void) -> i32 {
            let node = CreatedModelV1 {
                guid: 0x1234_5678_0000_0012,
                handle: 17,
                type_id: oh_formats::types::VPXY,
                group: 1,
                instance: u64::MAX - 3,
                world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [4., 5., 6.]],
                level: -2,
                room: 9,
                allow_hiding: 1,
            };
            sink.unwrap()(context, &node);
            if lot == 21 {
                1
            } else {
                2
            }
        }
        let nodes = read(visit, 21)?;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].guid, 0x1234_5678_0000_0012);
        assert_eq!(nodes[0].key.instance, u64::MAX - 3);
        assert_eq!(nodes[0].key.group, 1);
        assert_eq!(nodes[0].key.type_id, oh_formats::types::VPXY);
        assert_eq!(nodes[0].level, -2);
        assert_eq!(nodes[0].world[3], [4., 5., 6.]);
        assert!(nodes[0].in_room && nodes[0].allow_hiding);
        assert!(read(visit, 22).is_err());
        Ok(())
    }
}
