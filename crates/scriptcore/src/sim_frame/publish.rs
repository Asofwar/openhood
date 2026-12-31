//! Adapts a reader snapshot to the synchronous C visitor.
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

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
    pub rotations: Arc<[JointRotationV1]>,
    pub translations: Arc<[JointTranslationV1]>,
    pub ik_targets: Arc<[SimIkTargetV1]>,
    pub state: State,
    pub opacity: f32,
    /// The ghost type, then the age, gender and species.
    pub ghost: [u32; 2],
    /// The bits of [`SimActorV7::occult`].
    pub occult: u32,
}

impl Node {
    fn is_transparent(&self) -> bool {
        self.opacity < oh_world::native_objects::appearance::TRANSPARENT
    }
}

pub(crate) enum Sink {
    V2(SimSinkV2),
    V3(SimSinkV3),
    V4(SimSinkV4),
    V5(SimSinkV5),
    /// With the shader clock of the frame.
    V6(SimSinkV6, f32),
    V7(SimSinkV7, f32),
}

pub(crate) fn visit_nodes<'a>(
    nodes: &[Node],
    vfs: impl Fn() -> Result<&'a Vfs>,
    need: Option<NeedSimModelV1>,
    sink: Sink,
    context: *mut c_void,
) -> Result<i32> {
    let transparent = matches!(sink, Sink::V5(_) | Sink::V6(..) | Sink::V7(..));
    publish(
        nodes
            .iter()
            .filter(|node| transparent || !node.is_transparent()),
        vfs,
        |node| need.map_or(true, |need| need(context, node.guid, node.handle) != 0),
        |actor, node| {
            let frame = SimActorV5 {
                base: SimActorV4 {
                    base: SimActorV3 {
                        base: actor,
                        rotations: node.rotations.as_ref().into(),
                    },
                    translations: node.translations.as_ref().into(),
                },
                opacity: node.opacity,
            };
            let ghostly = |base, shader_seconds| SimActorV6 {
                base,
                ghost: node.ghost,
                shader_seconds,
            };
            match sink {
                Sink::V2(sink) => sink(context, &frame.base.base.base),
                Sink::V3(sink) => sink(context, &frame.base.base),
                Sink::V4(sink) => sink(context, &frame.base),
                Sink::V5(sink) => sink(context, &frame),
                Sink::V6(sink, seconds) => sink(context, &ghostly(frame, seconds)),
                Sink::V7(sink, seconds) => {
                    let frame = SimActorV7 {
                        base: ghostly(frame, seconds),
                        ik_targets: node.ik_targets.as_ref().into(),
                        occult: node.occult,
                    };
                    sink(context, &frame);
                }
            }
            Ok(())
        },
    )
}

fn publish<'a, 'n>(
    nodes: impl Iterator<Item = &'n Node>,
    vfs: impl Fn() -> Result<&'a Vfs>,
    need: impl Fn(&Node) -> bool,
    mut send: impl FnMut(SimActorV2, &Node) -> Result<()>,
) -> Result<i32> {
    let mut count = 0i32;
    for node in nodes {
        count = count.checked_add(1).context("too many Sims")?;
        let status = match node.state.frame_status() {
            READY if node.world.is_none() => UNPLACED,
            status => status,
        };
        let actor = |model| SimActorV2 {
            guid: node.guid,
            handle: node.handle,
            level: node.level,
            world: node.world.unwrap_or_default(),
            samples: node.samples.as_ref().into(),
            status,
            model,
        };
        if let State::Built(model) = &node.state {
            if status == READY && need(node) {
                let vfs = vfs()?;
                let sent = super::model::with_adjustments(
                    &model.character,
                    &model.outfit_bytes,
                    &model.scene,
                    model.rig(node.rig),
                    vfs,
                    model.adjustments(vfs),
                    |data| send(actor(data), node),
                );
                match sent {
                    Ok(sent) => {
                        sent?;
                        continue;
                    }
                    // The others go on. The visitor sees that a model it asked
                    // for is absent and asks again later.
                    Err(error) => report_unusable(node, &error),
                }
            }
        }
        send(actor(std::ptr::null()), node)?;
    }
    Ok(count)
}

/// Names a model that cannot be sent, once for each handle.
fn report_unusable(node: &Node, error: &anyhow::Error) {
    static REPORTED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
    let mut reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    if reported.insert(node.handle) {
        eprintln!("Cannot send the model of Sim {:016X}: {error:#}", node.guid);
    }
}

#[cfg(native_stubs)]
#[derive(Clone, Copy)]
enum PrivateSink {
    Menu(UiSimSinkV1),
    Scene(UiSimSinkV2),
}

#[cfg(native_stubs)]
fn scene_bounds(nodes: &[Node]) -> Option<[[f32; 3]; 2]> {
    nodes
        .iter()
        .filter_map(|node| {
            let State::Built(model) = &node.state else {
                return None;
            };
            let bounds = model.scene.bounds?;
            Some([bounds.min, bounds.max])
        })
        .reduce(|[low, high], [min, max]| {
            [
                std::array::from_fn(|i| low[i].min(min[i])),
                std::array::from_fn(|i| high[i].max(max[i])),
            ]
        })
}

/// A menu Sim can exist without a world placement. Take the windows, models
/// and animation state in separate snapshots before entering the host.
#[cfg(native_stubs)]
fn visit_heads(
    need: Option<NeedSimModelV1>,
    sink: PrivateSink,
    context: *mut c_void,
) -> Result<i32> {
    let mut count = 0i32;
    for window in crate::windows::scene::head_windows() {
        let mut view = window.view;
        let menu = view.mode == UI_FRAME_MENU;
        if !menu && matches!(sink, PrivateSink::Menu(_)) {
            continue;
        }
        let nodes = crate::saved_native_reader::private_sim_frame(&window.objects)
            .context("read private Sim models")?;
        if view.mode == UI_FRAME_ALL {
            if let Some(bounds) = scene_bounds(&nodes) {
                view.bounds = bounds;
            }
        }
        let visited = publish(
            nodes.iter(),
            crate::resources::player_vfs,
            |node| need.map_or(true, |need| need(context, node.guid, node.handle) != 0),
            |actor, node| {
                let mut head = UiSimHeadV1 {
                    window: window.handle,
                    size: window.size,
                    extent: window.extent,
                    ..Default::default()
                };
                if let State::Built(model) = &node.state {
                    head.age_gender_species =
                        model.character.outfit.appearance.age_gender_species();
                    head.camera = if matches!(view.mode, UI_FRAME_ALL | UI_FRAME_BOUND) {
                        crate::saved_native_reader::menu::bounds_camera()
                    } else {
                        crate::saved_native_reader::menu::camera(head.age_gender_species)
                    }
                    .context("read private Sim camera")?;
                    if menu {
                        head.pie = crate::saved_native_reader::pie_menu(
                            actor.guid,
                            head.age_gender_species,
                        )
                        .context("read menu pose and mask")?;
                    }
                }
                match sink {
                    PrivateSink::Menu(send) => send(context, &actor, &head),
                    PrivateSink::Scene(send) => send(context, &actor, &UiSimSceneV2 { head, view }),
                }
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
pub extern "system" fn oh_visit_ui_sim_pose_v1(
    need: Option<NeedSimModelV1>,
    sink: Option<UiSimSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    visit_private(need, PrivateSink::Menu(sink), context)
}

/// Publish all scene managers, preserving the active view and orientation.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_visit_ui_sim_pose_v2(
    need: Option<NeedSimModelV1>,
    sink: Option<UiSimSinkV2>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    visit_private(need, PrivateSink::Scene(sink), context)
}

#[cfg(native_stubs)]
fn visit_private(need: Option<NeedSimModelV1>, sink: PrivateSink, context: *mut c_void) -> i32 {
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
pub extern "system" fn oh_saved_visit_sim_pose_v2(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV2>,
    context: *mut c_void,
) -> i32 {
    visit_lot(lot, need, sink.map(Sink::V2), context)
}

/// The pose and the CLIP tracks are borrowed from the same unlocked snapshot.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_sim_pose_v3(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV3>,
    context: *mut c_void,
) -> i32 {
    visit_lot(lot, need, sink.map(Sink::V3), context)
}

/// Publish final joint positions alongside the V3 snapshot, even for cached models.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_sim_pose_v4(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV4>,
    context: *mut c_void,
) -> i32 {
    visit_lot(lot, need, sink.map(Sink::V4), context)
}

/// V4 with the opacity of every Sim, including the transparent ones.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_sim_pose_v5(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV5>,
    context: *mut c_void,
) -> i32 {
    visit_lot(lot, need, sink.map(Sink::V5), context)
}

/// V5 with the ghost look of every Sim.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_sim_pose_v6(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV6>,
    context: *mut c_void,
) -> i32 {
    let clock = crate::game_time::shader_seconds();
    visit_lot(lot, need, sink.map(|sink| Sink::V6(sink, clock)), context)
}

/// Both pointers and all nested arrays are borrowed for this call only.
/// V6 with the IK targets and the occult looks of every Sim.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_sim_pose_v7(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV7>,
    context: *mut c_void,
) -> i32 {
    let clock = crate::game_time::shader_seconds();
    visit_lot(lot, need, sink.map(|sink| Sink::V7(sink, clock)), context)
}

/// # Safety
/// `sims` points to `count` Sim GUIDs that stay readable during the call.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_visit_portrait_sims_v1(
    sims: *const u64,
    count: usize,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV2>,
    context: *mut c_void,
) -> i32 {
    if count == 0 {
        return 0;
    }
    if sims.is_null() {
        return -1;
    }
    // SAFETY: the caller lends the whole list for this synchronous visit.
    let sims = unsafe { std::slice::from_raw_parts(sims, count) };
    let read = || crate::saved_native_reader::portrait_sims(sims);
    visit_sims(read, need, sink.map(Sink::V2), context)
}

#[cfg(native_stubs)]
fn visit_lot(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<Sink>,
    context: *mut c_void,
) -> i32 {
    let read = || crate::saved_native_reader::sim_frame(lot);
    visit_sims(read, need, sink.filter(|_| lot != 0), context)
}

#[cfg(native_stubs)]
fn visit_sims(
    read: impl Fn() -> Option<Vec<Node>> + std::panic::RefUnwindSafe,
    need: Option<NeedSimModelV1>,
    sink: Option<Sink>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else {
        return -1;
    };
    std::panic::catch_unwind(|| {
        let Some(nodes) = read() else {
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
