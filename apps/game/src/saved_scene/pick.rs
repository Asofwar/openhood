//! One pick request uses the same cursor, view and completed draw.
use anyhow::{ensure, Context, Result};
use oh_scriptcore::{
    scene_pick::{kind, ScenePickV1, SetScenePickV1, SET_SCENE_PICK_SYMBOL_V1},
    ui_frame::{GetLivePointerV1, LivePointerV1, LIVE_POINTER_SYMBOL_V1},
};
use oh_ui::lot_data::viewer::{SceneHit, SceneHitKind};

#[derive(Clone, Copy)]
pub(super) struct Source {
    pointer: GetLivePointerV1,
    setter: SetScenePickV1,
}

pub(super) struct Request {
    pub(super) uv: [f32; 2],
    pointer: LivePointerV1,
    setter: SetScenePickV1,
}

impl Source {
    pub(super) fn load(library: &libloading::Library) -> Result<Self> {
        // SAFETY: the render worker keeps this DLL loaded through the last
        // request. Both synchronous exports use the shared versioned types.
        let pointer = *unsafe { library.get::<GetLivePointerV1>(LIVE_POINTER_SYMBOL_V1) }
            .context("find the live UI pointer")?;
        let setter = *unsafe { library.get::<SetScenePickV1>(SET_SCENE_PICK_SYMBOL_V1) }
            .context("find the scene window pick setter")?;
        Ok(Self { pointer, setter })
    }

    pub(super) fn request(self) -> Result<Option<Request>> {
        let mut pointer = LivePointerV1::default();
        // SAFETY: the getter copies at most one pointer into local storage.
        match unsafe { (self.pointer)(&mut pointer) } {
            0 => return Ok(None),
            1 if pointer.scene == 0 => return Ok(None),
            1 => (),
            status => anyhow::bail!("cannot read the live UI pointer ({status})"),
        }
        let [width, height] = pointer.root_size;
        let [x, y] = pointer.position;
        let uv = [x / width, y / height];
        ensure!(
            pointer.scene == 1
                && pointer.handle != 0
                && pointer
                    .root_size
                    .into_iter()
                    .all(|n| n.is_finite() && n > 0.)
                && uv.into_iter().all(|n| (0.0..1.0).contains(&n)),
            "invalid scene pointer {pointer:?}"
        );
        Ok(Some(Request {
            pointer,
            uv,
            setter: self.setter,
        }))
    }
}

impl Request {
    pub(super) fn publish(self, hit: Option<SceneHit>) -> Result<()> {
        let sample = match hit {
            None => ScenePickV1::miss(self.pointer),
            Some(hit) => {
                let kind = match hit.kind {
                    SceneHitKind::Terrain => kind::TERRAIN,
                    SceneHitKind::Floor => kind::FLOOR,
                    SceneHitKind::Wall => kind::WALL,
                    SceneHitKind::Roof | SceneHitKind::Exterior => kind::OTHER,
                    SceneHitKind::Object => kind::OBJECT,
                    SceneHitKind::Sim => kind::SIM,
                    SceneHitKind::Street => kind::STREET,
                    SceneHitKind::Sidewalk => kind::SIDEWALK,
                    SceneHitKind::Water => kind::SEA,
                };
                ScenePickV1 {
                    pointer: self.pointer,
                    kind,
                    // Water uses a region discriminator instead of an owner.
                    // The saved renderer currently submits sea water only.
                    object: if kind == kind::SEA { 2 } else { hit.guid },
                    world: hit.world_pos,
                    cas_id: hit.cas_id,
                }
            }
        };
        // SAFETY: the DLL copies the sample before returning. The overlay may
        // already have replaced the scene under the pointer (status zero).
        let status = unsafe { (self.setter)(&sample) };
        ensure!(
            matches!(status, 0 | 1),
            "scene pick was rejected ({status})"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
