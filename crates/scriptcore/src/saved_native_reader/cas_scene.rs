//! Scene masks for the room and its actor are distinct from the window's
//! ownership of a private scene. An ordinary portrait has no CAS mask.
use super::READERS;
use crate::{
    sim_builder::bones::Pose,
    sim_models::{self, swap, Model},
};
use std::{collections::BTreeMap, sync::Arc};

const WORLD: u32 = 1;
const ROOM: u32 = 8;
const CAS: u32 = 16;
const SIM: u32 = oh_world::lot_detail::SIM;

#[derive(Default)]
pub(super) struct Scene {
    channels: BTreeMap<u64, u32>,
    hide_sims: bool,
    camera: bool,
}

impl Scene {
    fn update(&mut self, guid: u64, initial: u32, mask: u32, bits: u32) {
        let entry = self.channels.entry(guid).or_insert(initial);
        *entry = (*entry & !mask) | (bits & mask);
    }

    pub(super) fn set_camera(&mut self, enabled: bool) {
        self.camera = enabled;
    }

    pub(super) fn camera(&self) -> bool {
        self.camera
    }

    pub(super) fn world(&self, guid: u64) -> bool {
        let mask = self.channels.get(&guid).copied().unwrap_or(WORLD);
        if self.camera {
            mask & CAS != 0 && (!self.hide_sims || mask & SIM == 0)
        } else {
            mask & (WORLD | ROOM) != 0
        }
    }

    pub(super) fn private(&self, guid: u64) -> bool {
        let channel = if self.hide_sims { WORLD } else { CAS };
        self.channels
            .get(&guid)
            .map_or(true, |mask| mask & channel != 0)
    }

    pub(super) fn remove(&mut self, guid: u64) {
        self.channels.remove(&guid);
    }
}

pub(crate) fn visible(value: bool) {
    if let Some(reader) = READERS.lock().ok().as_mut().and_then(|r| r.active.as_mut()) {
        reader.cas_scene.hide_sims = !value;
    }
}

/// The room setup import ignores its first argument. Only an actor assignment
/// requires an existing builder.
pub(crate) fn room(guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers
        .active
        .as_mut()
        .filter(|r| r.world.handle_for_guid(guid).is_some())
    {
        reader.cas_scene.update(guid, ROOM, ROOM | CAS, CAS);
    }
}

pub(crate) fn attach(guid: u64) -> Option<u32> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    reader.world.handle_for_guid(guid)?;
    reader
        .cas_scene
        .update(guid, WORLD, SIM | CAS | WORLD, SIM | CAS);
    reader.world.set_light_rig(
        guid,
        oh_world::lot_lighting::light_rig_id("CAS".encode_utf16()),
    );
    Some(reader.handle)
}

pub(crate) fn present(owner: u32, guid: u64, model: Option<Arc<Model>>, pose: Option<Arc<Pose>>) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.handle == owner) else {
        return;
    };
    if !reader
        .cas_scene
        .channels
        .get(&guid)
        .is_some_and(|mask| mask & SIM != 0)
    {
        return;
    }
    let Some(obj) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        return;
    };
    if !obj.spatial.model && !obj.spatial.sim {
        return;
    }
    if let Some(pose) = &pose {
        let rig = reader
            .animation_rigs
            .entry(guid)
            .or_insert((pose.rig, false));
        if rig.0 != pose.rig {
            rig.0 = pose.rig;
            reader.look_bindings.get_mut().remove(&guid);
        }
    }
    if let Some(model) = model {
        swap::install(owner, guid, Some(model), false, None);
    } else if let Some(pose) = pose {
        if let Some(current) = sim_models::built_model(owner, guid) {
            if current
                .pose
                .as_ref()
                .is_some_and(|old| Arc::ptr_eq(old, &pose))
            {
                return;
            }
            // A new upload identity refreshes the pose without duplicating meshes.
            let updated = Model {
                frame_handle: swap::next_frame_handle(),
                pose: Some(pose),
                ..(*current).clone()
            };
            swap::install(owner, guid, Some(Arc::new(updated)), false, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_cas_view_does_not_hide_an_unrelated_portrait() {
        let mut scene = Scene::default();
        scene.update(1, WORLD, WORLD | CAS | SIM, CAS | SIM);
        scene.update(2, ROOM, ROOM | CAS, CAS);
        assert!(!scene.world(1) && !scene.world(2));
        assert!(scene.private(1) && scene.private(2));
        scene.set_camera(true);
        assert!(scene.world(1) && scene.world(2) && !scene.world(3));
        scene.hide_sims = true;
        assert!(!scene.world(1) && scene.world(2));
        scene.set_camera(false);
        assert!(!scene.private(1));
        assert!(scene.private(3) && scene.world(3));
        scene.remove(1);
        assert!(scene.world(1) && scene.private(1));
    }
}
