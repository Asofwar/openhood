//! Adapts a reader snapshot to the synchronous C visitor.
use std::sync::Arc;

use anyhow::{Context, Result};
use oh_vfs::Vfs;

use super::*;
use crate::sim_models::State;

pub(crate) struct Node {
    pub guid: u64,
    pub handle: u32,
    pub level: i32,
    pub world: Option<[[f32; 3]; 4]>,
    pub rig: Option<Tgi>,
    pub samples: Arc<[SimSampleV1]>,
    pub state: State,
}

pub(crate) fn visit_nodes<'a>(
    nodes: &[Node],
    vfs: impl Fn() -> Result<&'a Vfs>,
    need: Option<NeedSimModelV1>,
    sink: SimSinkV2,
    context: *mut c_void,
) -> Result<i32> {
    let count = i32::try_from(nodes.len())?;
    for node in nodes {
        let status = match node.state {
            State::Building => BUILDING,
            State::Failed => FAILED,
            State::Built(_) if node.world.is_none() => UNPLACED,
            State::Built(_) => READY,
        };
        let mut actor = SimActorV2 {
            guid: node.guid,
            handle: node.handle,
            level: node.level,
            world: node.world.unwrap_or_default(),
            samples: node.samples.as_ref().into(),
            status,
            model: std::ptr::null(),
        };
        if let State::Built(model) = &node.state {
            if status == READY
                && need.map_or(true, |need| need(context, node.guid, node.handle) != 0)
            {
                with_model(
                    &model.character,
                    &model.outfit_bytes,
                    &model.scene,
                    node.rig,
                    vfs()?,
                    |data| {
                        actor.model = data;
                        sink(context, &actor);
                    },
                )
                .with_context(|| format!("publish Sim {:016X}", node.guid))?;
                continue;
            }
        }
        sink(context, &actor);
    }
    Ok(count)
}

/// The reader and model locks are both released before the first callback.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_sim_frame_v2(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV2>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink.filter(|_| lot != 0) else {
        return -1;
    };
    std::panic::catch_unwind(|| {
        let Some(nodes) = crate::saved_native_reader::sim_frame(lot) else {
            return -1;
        };
        match visit_nodes(&nodes, crate::resources::player_vfs, need, sink, context) {
            Ok(count) => count,
            Err(error) => {
                eprintln!("Saved Sim frame: {error:#}");
                -1
            }
        }
    })
    .unwrap_or(-1)
}
