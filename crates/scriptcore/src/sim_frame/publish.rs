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
    publish(
        nodes,
        vfs,
        |node| need.map_or(true, |need| need(context, node.guid, node.handle) != 0),
        |actor, _| {
            sink(context, actor);
            Ok(())
        },
    )
}

fn publish<'a>(
    nodes: &[Node],
    vfs: impl Fn() -> Result<&'a Vfs>,
    need: impl Fn(&Node) -> bool,
    mut send: impl FnMut(&SimActorV2, &State) -> Result<()>,
) -> Result<i32> {
    let count = i32::try_from(nodes.len())?;
    for node in nodes {
        let status = match node.state.frame_status() {
            READY if node.world.is_none() => UNPLACED,
            status => status,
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
            if status == READY && need(node) {
                with_model(
                    &model.character,
                    &model.outfit_bytes,
                    &model.scene,
                    node.rig,
                    vfs()?,
                    |data| {
                        actor.model = data;
                        send(&actor, &node.state)
                    },
                )
                .with_context(|| format!("publish Sim {:016X}", node.guid))??;
                continue;
            }
        }
        send(&actor, &node.state)?;
    }
    Ok(count)
}

/// A menu Sim can exist without a world placement. Take the windows, models
/// and animation state in separate snapshots before entering the host.
#[cfg(native_stubs)]
fn visit_heads(
    need: Option<NeedSimModelV1>,
    sink: UiSimSinkV1,
    context: *mut c_void,
) -> Result<i32> {
    let mut count = 0i32;
    for window in crate::windows::scene::head_windows() {
        let nodes = crate::saved_native_reader::private_sim_frame(&window.objects)
            .context("read private Sim models")?;
        let visited = publish(
            &nodes,
            crate::resources::player_vfs,
            |node| need.map_or(true, |need| need(context, node.guid, node.handle) != 0),
            |actor, state| {
                let mut head = UiSimHeadV1 {
                    window: window.handle,
                    size: window.size,
                    extent: window.extent,
                    ..Default::default()
                };
                if let State::Built(model) = state {
                    head.age_gender_species =
                        model.character.outfit.appearance.age_gender_species();
                    head.camera = crate::saved_native_reader::menu::camera(head.age_gender_species)
                        .context("read private Sim camera")?;
                    head.pie =
                        crate::saved_native_reader::pie_menu(actor.guid, head.age_gender_species)
                            .context("read menu pose and mask")?;
                }
                sink(context, actor, &head);
                Ok(())
            },
        )?;
        count = count.checked_add(visited).context("too many UI Sims")?;
    }
    Ok(count)
}

/// Publish private scene actors in paint order without holding registry or
/// reader locks during the synchronous callbacks. Returns -1 on failure.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_visit_ui_sim_frame_v1(
    need: Option<NeedSimModelV1>,
    sink: Option<UiSimSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    std::panic::catch_unwind(|| {
        visit_heads(need, sink, context).unwrap_or_else(|error| {
            eprintln!("UI Sim frame: {error:#}");
            -1
        })
    })
    .unwrap_or(-1)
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
