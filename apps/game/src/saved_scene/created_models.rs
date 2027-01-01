//! Read the DLL's complete set of created catalog models before preparing the lot.
use std::ffi::c_void;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_scriptcore::model_frame::{
    CreatedModelV4, LotLightV1, SlotModelV1, VisitLotLightsV1, VisitModelFrameV4, VisitSlotModelsV1,
};
use oh_ui::lot_data::viewer::{CreatedModel, LiveLight, SlotModel};

pub(super) fn load(library: &libloading::Library) -> Result<VisitModelFrameV4> {
    // SAFETY: the saved-world library owns this typed export for the whole frame loop.
    let visit = unsafe { library.get::<VisitModelFrameV4>(b"oh_saved_visit_model_frame_v4") }
        .context("find the created model frame visitor")?;
    Ok(*visit)
}

pub(super) fn load_slots(library: &libloading::Library) -> Result<VisitSlotModelsV1> {
    // SAFETY: The visitor has the same lifetime as the other frame exports.
    let visit = unsafe { library.get::<VisitSlotModelsV1>(b"oh_saved_visit_slot_models_v1") }
        .context("find the actor slot model visitor")?;
    Ok(*visit)
}

pub(super) fn read_slots(visit: VisitSlotModelsV1, lot: u64) -> Result<Vec<SlotModel>> {
    let mut nodes = Vec::<SlotModel>::new();
    let count = visit(lot, Some(collect_slot), (&mut nodes as *mut Vec<_>).cast());
    ensure!(
        usize::try_from(count).ok() == Some(nodes.len()),
        "actor slot model frame unavailable or incomplete"
    );
    Ok(nodes)
}

extern "system" fn collect_slot(context: *mut c_void, node: *const SlotModelV1) {
    // SAFETY: read_slots owns the vector. The pointer is valid until this callback returns.
    let (nodes, node) = unsafe { (&mut *context.cast::<Vec<SlotModel>>(), *node) };
    nodes.push(SlotModel {
        actor: node.actor,
        guid: node.guid,
        key: Tgi {
            type_id: node.type_id,
            group: node.group,
            instance: node.instance,
        },
        world: node.world,
        level: node.level,
        argb: node.argb,
        shader_seconds: node.shader_seconds,
    });
}

pub(super) fn load_lights(library: &libloading::Library) -> Result<VisitLotLightsV1> {
    // SAFETY: The visitor has the same lifetime as the other frame exports.
    let visit = unsafe { library.get::<VisitLotLightsV1>(b"oh_saved_visit_lot_lights_v1") }
        .context("find the visitor of the lot lights")?;
    Ok(*visit)
}

pub(super) fn load_near_lights(library: &libloading::Library) -> Result<VisitLotLightsV1> {
    // SAFETY: The visitor has the same lifetime as the other frame exports.
    let visit = unsafe { library.get::<VisitLotLightsV1>(b"oh_saved_visit_near_lights_v1") }
        .context("find the visitor of the lights near a lot")?;
    Ok(*visit)
}

pub(super) fn load_ground_lights(library: &libloading::Library) -> Result<VisitLotLightsV1> {
    // SAFETY: The visitor has the same lifetime as the other frame exports.
    let visit = unsafe { library.get::<VisitLotLightsV1>(b"oh_saved_visit_ground_lights_v1") }
        .context("find the visitor of the lights on the ground")?;
    Ok(*visit)
}

pub(super) fn read_lights(visit: VisitLotLightsV1, lot: u64) -> Result<Vec<LiveLight>> {
    let mut lights = Vec::<LiveLight>::new();
    let count = visit(
        lot,
        Some(collect_light),
        (&mut lights as *mut Vec<_>).cast(),
    );
    ensure!(
        usize::try_from(count).ok() == Some(lights.len()),
        "lot lights unavailable or incomplete"
    );
    Ok(lights)
}

extern "system" fn collect_light(context: *mut c_void, light: *const LotLightV1) {
    // SAFETY: read_lights owns the vector. The pointer is valid until this callback returns.
    let (lights, light) = unsafe { (&mut *context.cast::<Vec<LiveLight>>(), *light) };
    lights.push(LiveLight {
        guid: light.guid,
        lite: Tgi {
            type_id: light.lite_type,
            group: light.lite_group,
            instance: light.lite_instance,
        },
        level: light.level,
        world: light.world,
        dimmer: light.dimmer,
        color: light.color,
        visible: light.visible != 0,
    });
}

pub(super) fn read(visit: VisitModelFrameV4, lot: u64) -> Result<Vec<CreatedModel>> {
    let mut nodes = Vec::<CreatedModel>::new();
    let count = visit(lot, Some(collect), (&mut nodes as *mut Vec<_>).cast());
    ensure!(
        usize::try_from(count).ok() == Some(nodes.len()),
        "created model frame unavailable or incomplete"
    );
    Ok(nodes)
}

extern "system" fn collect(context: *mut c_void, node: *const CreatedModelV4) {
    // SAFETY: read supplies the vector and ScriptCore lends a valid node for this callback.
    let (nodes, node) = unsafe { (&mut *context.cast::<Vec<CreatedModel>>(), *node) };
    let meteor = (node.has_meteor != 0).then_some(node.meteor);
    let catalog = (node.catalog_type != 0).then_some(Tgi {
        type_id: node.catalog_type,
        group: node.catalog_group,
        instance: node.catalog_instance,
    });
    let parent = (node.parent != 0).then_some(node.parent);
    let node = node.model;
    nodes.push(CreatedModel {
        meteor,
        guid: node.guid,
        handle: node.handle,
        key: Tgi {
            type_id: node.type_id,
            group: node.group,
            instance: node.instance,
        },
        catalog,
        parent,
        world: node.world,
        level: node.level,
        in_room: node.room > 0,
        allow_hiding: node.allow_hiding != 0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::model_frame::ModelSinkV4;

    #[test]
    fn slot_model_keeps_its_parent_tint_and_shader_clock() -> Result<()> {
        use oh_scriptcore::model_frame::SlotModelSinkV1;
        extern "system" fn visit(
            lot: u64,
            sink: Option<SlotModelSinkV1>,
            context: *mut c_void,
        ) -> i32 {
            let node = SlotModelV1 {
                actor: u64::MAX - 2,
                guid: u64::MAX - 5,
                instance: 17,
                group: 1,
                type_id: oh_formats::types::VPXY,
                world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [3., 5., 7.]],
                level: -1,
                argb: 0xff12_34ef,
                shader_seconds: 5.25,
            };
            sink.unwrap()(context, &node);
            if lot == 9 {
                1
            } else {
                -1
            }
        }
        let slots = read_slots(visit, 9)?;
        assert_eq!(slots.len(), 1);
        let slot = slots[0];
        assert_eq!((slot.guid, slot.actor), (u64::MAX - 5, u64::MAX - 2));
        assert_eq!(slot.world[3], [3., 5., 7.]);
        assert_eq!(slot.key.instance, 17);
        assert_eq!(
            (slot.level, slot.argb, slot.shader_seconds),
            (-1, 0xff12_34ef, 5.25)
        );
        assert!(read_slots(visit, 10).is_err());
        Ok(())
    }

    #[test]
    fn copies_full_model_identity_pose_and_visibility_and_rejects_a_partial_visitor() -> Result<()>
    {
        extern "system" fn visit(lot: u64, sink: Option<ModelSinkV4>, context: *mut c_void) -> i32 {
            let model = oh_scriptcore::model_frame::CreatedModelV1 {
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
            let node = CreatedModelV4 {
                model,
                has_meteor: u32::from(lot == 21),
                meteor: [0., 1., 2., 3., 4., 5., 6., 7.],
                catalog_type: if lot == 21 {
                    oh_formats::types::OBJD
                } else {
                    0
                },
                catalog_group: 3,
                catalog_instance: u64::MAX - 9,
                parent: if lot == 21 { u64::MAX - 11 } else { 0 },
            };
            sink.unwrap()(context, &node);
            if matches!(lot, 21 | 23) {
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
        assert_eq!(nodes[0].meteor, Some([0., 1., 2., 3., 4., 5., 6., 7.]));
        let catalog = nodes[0].catalog.context("the catalog key was lost")?;
        assert_eq!(
            (catalog.type_id, catalog.group, catalog.instance),
            (oh_formats::types::OBJD, 3, u64::MAX - 9)
        );
        assert_eq!(nodes[0].parent, Some(u64::MAX - 11));
        assert_eq!(read(visit, 23)?[0].catalog, None);
        assert_eq!(read(visit, 23)?[0].parent, None);
        assert!(read(visit, 22).is_err());
        assert_eq!(read(visit, 23)?[0].meteor, None);
        Ok(())
    }
}
