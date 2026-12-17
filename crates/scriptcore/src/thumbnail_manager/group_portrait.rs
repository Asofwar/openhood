//! Transfer an entire prepared group without lending Rust containers to the app.
//! The worker may be detached only after the synchronous readback finishes.
use super::preparation::Scene;
use crate::{
    sim_frame, tasks,
    thumbnail_frame::{
        GroupPortraitV1, PortraitMemberV1, PortraitPlacementV1, ReceiveMemberV1,
        RenderGroupPortraitV1,
    },
};
use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::RwLock,
};

static PRODUCER: RwLock<Option<RenderGroupPortraitV1>> = RwLock::new(None);

/// Install the saved scene owner or wait until the current readback finishes.
#[no_mangle]
pub extern "system" fn oh_set_group_portrait_producer_v1(
    producer: Option<RenderGroupPortraitV1>,
) -> i32 {
    let Ok(mut active) = PRODUCER.write() else {
        return 0;
    };
    if producer.is_some() && active.is_some() {
        return 0;
    }
    *active = producer;
    1
}

fn placement(scene: &Scene, i: usize) -> PortraitPlacementV1 {
    PortraitPlacementV1 {
        offset: scene.offsets.get(i).copied().unwrap_or_default(),
        yaw: scene.rotations.get(i).copied().unwrap_or_default(),
    }
}

unsafe extern "system" fn visit(
    context: *const c_void,
    target: *mut c_void,
    receive: ReceiveMemberV1,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: capture lends this Scene to a synchronous producer only.
        let scene = unsafe { context.cast::<Scene>().as_ref() }?;
        if scene.models.is_empty() {
            return Some(0);
        }
        let vfs = crate::resources::player_vfs().ok()?;
        for (i, model) in scene.models.iter().enumerate() {
            let rig = scene
                .rigs
                .get(i)
                .copied()
                .filter(|k| k.type_id != 0)
                .or_else(|| model.rig(None));
            let deltas = scene
                .bones
                .get(i)
                .map_or_else(|| model.adjustments(vfs), |pose| pose.adjustments());
            sim_frame::with_adjustments(
                &model.character,
                &model.outfit_bytes,
                &model.scene,
                rig,
                vfs,
                deltas,
                |model| {
                    let member = PortraitMemberV1 {
                        model,
                        namespace: if scene.namespaces.len() == scene.models.len() {
                            scene.namespaces[i]
                        } else {
                            0
                        },
                        occult: scene.occult.get(i).copied().unwrap_or_default(),
                        pose: scene
                            .poses
                            .get(i)
                            .copied()
                            .map(Into::into)
                            .unwrap_or_default(),
                        placement: placement(scene, i),
                    };
                    // SAFETY: The receiver's target and this model's arrays
                    // outlive this one callback. Nothing escapes the visitor.
                    (unsafe { receive(target, &member) } == 1).then_some(())
                },
            )
            .ok()??;
        }
        i32::try_from(scene.models.len()).ok()
    }))
    .ok()
    .flatten()
    .unwrap_or(-1)
}

pub(super) struct Frame {
    pub pixels: Vec<u8>,
    pub png: Vec<u8>,
}

pub(super) fn capture(scene: &Scene, extent: [u32; 2], kind: u32) -> Option<Frame> {
    let count = scene.models.len();
    if (count == 0 && (kind != 1 || scene.object_model.is_none()))
        || extent.iter().any(|n| !(1..=512).contains(n))
        || (!scene.poses.is_empty() && scene.poses.len() < count)
        || (!scene.rigs.is_empty() && scene.rigs.len() < count)
        || ((scene.object.is_some() || scene.object_design.is_some())
            && scene.object_model.is_none())
    {
        return None;
    }
    let guard = PRODUCER.read().ok()?;
    let produce = (*guard)?;
    let (design_extent, design) = match &scene.object_design {
        Some(image) if crate::thumbnail_frame::valid_design(image.size, image.data.len()) => {
            (image.size, image.data.as_slice())
        }
        Some(_) => return None,
        None => ([0; 2], &[][..]),
    };
    let request = GroupPortraitV1 {
        kind,
        camera: scene.camera.unwrap_or_default(),
        extent,
        backdrop: scene.object_model.map(Into::into).unwrap_or_default(),
        geometry_id: scene.geometry_id,
        material_id: scene.material_id,
        design_extent,
        object_design: design.into(),
        placement: placement(scene, count),
        context: std::ptr::from_ref(scene).cast(),
        visit,
    };
    let mut pixels = vec![0; (extent[0] * extent[1] * 4) as usize];
    let mut png = vec![0; pixels.len() * 2 + 65536];
    // SAFETY: Both outputs are disjoint. The scene and registration read
    // guard remain live through model capture, rendering and encoding.
    let written = unsafe {
        produce(
            &request,
            pixels.as_mut_ptr(),
            pixels.len(),
            png.as_mut_ptr(),
            png.len(),
        )
    };
    if !(1..=png.len()).contains(&written) {
        return None;
    }
    png.truncate(written);
    Some(Frame { pixels, png })
}

pub(crate) fn render(scene: &Scene, extent: [u32; 2], kind: u32) -> Option<Vec<u8>> {
    let operation = || capture(scene, extent, kind).map(|frame| frame.png);
    if tasks::oh_task_current() != 0 {
        tasks::external(operation)?
    } else {
        operation()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_keeps_the_extra_backdrop_offset_without_consuming_an_actor() {
        let scene = Scene {
            offsets: vec![[0., 1., 0.], [2., 0., 0.], [0., 0., -1.]],
            rotations: vec![1., 2.],
            ..Scene::default()
        };
        assert_eq!(placement(&scene, 1).offset, [2., 0., 0.]);
        assert_eq!(placement(&scene, 1).yaw, 2.);
        assert_eq!(placement(&scene, 2).offset, [0., 0., -1.]);
        assert_eq!(placement(&scene, 2).yaw, 0.);
        assert!(capture(&scene, [64; 2], 2).is_none());
    }
}
