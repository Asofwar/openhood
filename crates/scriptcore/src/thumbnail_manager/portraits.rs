//! Run the render on the scene owner while releasing the script worker permit.
use crate::thumbnail_frame::{PortraitV1, RenderPortraitV1};
use std::sync::{Arc, RwLock};

static PRODUCER: RwLock<Option<RenderPortraitV1>> = RwLock::new(None);

#[no_mangle]
pub extern "system" fn oh_set_portrait_producer_v1(producer: Option<RenderPortraitV1>) -> i32 {
    let Ok(mut active) = PRODUCER.write() else {
        return 0;
    };
    if active.is_some() && producer.is_some() {
        return 0;
    }
    *active = producer;
    1
}

/// What a portrait needs of its scene. It can be painted on any thread.
pub(crate) struct Shot {
    request: PortraitV1,
    bytes: Arc<[u8]>,
    model: Option<Arc<crate::sim_models::Model>>,
    bones: Option<Arc<crate::sim_builder::bones::Pose>>,
}

impl Shot {
    pub(crate) fn new(
        mut request: PortraitV1,
        bytes: Arc<[u8]>,
        scene: &super::preparation::Scene,
    ) -> Self {
        request.pose = scene
            .poses
            .first()
            .copied()
            .map(Into::into)
            .unwrap_or_default();
        request.rig = scene
            .rigs
            .first()
            .copied()
            .map(Into::into)
            .unwrap_or_default();
        if let Some(state) = scene.occult.first() {
            request.occult.copy_from_slice(&state.to_le_bytes()[..3]);
        }
        Self {
            request,
            bytes,
            model: scene.models.first().cloned(),
            bones: scene.bones.first().cloned(),
        }
    }

    pub(super) fn paint(&self) -> Option<Vec<u8>> {
        let (request, bytes) = (self.request, &self.bytes);
        if request.extent.iter().any(|n| !(1..=512).contains(n)) || bytes.is_empty() {
            return None;
        }
        let send = |model: *const crate::sim_frame::SimModelV2| {
            let guard = PRODUCER.read().ok()?;
            let produce = (*guard)?;
            let [width, height] = request.extent;
            let mut out = vec![0; (width * height) as usize * 8 + 65536];
            // SAFETY: The read guard blocks detach. Both buffers and the request
            // remain valid until the synchronous readback completes.
            let len = unsafe {
                produce(
                    &request,
                    bytes.as_ptr(),
                    bytes.len(),
                    model,
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            if len == 0 || len > out.len() {
                return None;
            }
            out.truncate(len);
            Some(out)
        };
        let Some(model) = &self.model else {
            return send(std::ptr::null());
        };
        let vfs = crate::resources::player_vfs().ok()?;
        let deltas = self
            .bones
            .as_ref()
            .map_or_else(|| model.adjustments(vfs), |b| b.adjustments());
        crate::sim_frame::with_adjustments(
            &model.character,
            &model.outfit_bytes,
            &model.scene,
            request.rig.key().or_else(|| model.rig(None)),
            vfs,
            deltas,
            |data| send(data),
        )
        .ok()?
    }
}

pub(crate) fn render(
    request: PortraitV1,
    bytes: &[u8],
    scene: &super::preparation::Scene,
) -> Option<Vec<u8>> {
    let shot = Shot::new(request, bytes.into(), scene);
    let operation = || shot.paint();
    if crate::tasks::oh_task_current() != 0 {
        crate::tasks::external(operation)?
    } else {
        operation()
    }
}
