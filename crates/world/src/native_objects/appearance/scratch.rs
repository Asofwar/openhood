//! Scratch marks are a single model fixup, independent of the selected MTST entry.

use super::{Appearance, ModelDrawState, NativeObjects, SceneAction, SceneMessage};
use oh_dbpf::Tgi;
use oh_formats::{
    rcol::{TextureBinding, DIRT_OVERLAY, OVERLAY_SPEC},
    types::DDS,
};

pub const SCRATCH_FIXUP: u32 = 0x0bd6_73a6;

impl NativeObjects {
    /// VisualState posts the flag. The scene resolves the model when the message arrives.
    pub fn queue_scratch_object(&mut self, owner: u64, enabled: bool) {
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|handle| self.entity_for_handle(handle))
            .filter(|&entity| {
                self.world
                    .get::<Appearance>(entity)
                    .is_some_and(|a| a.visual.is_some())
            })
        else {
            return;
        };
        self.material_messages.push_back(SceneMessage {
            entity,
            action: SceneAction::Scratch(enabled),
        });
    }
}

impl ModelDrawState {
    pub(super) fn set_scratch(&mut self, enabled: bool) {
        if enabled {
            self.visual_overrides.entry(SCRATCH_FIXUP).or_default();
        } else {
            self.visual_overrides.remove(&SCRATCH_FIXUP);
        }
    }

    /// The same two inputs are applied to every LOD, including the base material.
    pub fn scratch_overlay(&self) -> Option<[TextureBinding; 2]> {
        self.visual_overrides.get(&SCRATCH_FIXUP)?;
        let binding = |parameter, instance| TextureBinding {
            parameter,
            texture: Tgi {
                type_id: DDS,
                group: 0,
                instance,
            },
        };
        Some([
            binding(DIRT_OVERLAY, 0x338f_4f11_ded1_1442),
            binding(OVERLAY_SPEC, 0x338f_4f11_ded1_1455),
        ])
    }
}
