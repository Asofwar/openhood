//! Transform channels are sampled against the world's time of day. They
//! occupy an animation track even when the rig has no matching joint.
use super::{playback, with_components, AnimationTracks, SavedComponents, READERS};
use crate::{clock_frame::PositionV1, sim_frame::JointTranslationV1};
use oh_dbpf::Tgi;
use oh_formats::lot::animation::BoneMove;
use std::{collections::BTreeMap, sync::Arc};

pub(super) const PRIORITY: u32 = 15_000;

fn minutes() -> f32 {
    crate::ambient_world::seconds_of_day(crate::tasks::oh_task_now() as i64) * (1. / 60.)
}

#[derive(Clone, Debug, PartialEq)]
struct Transition {
    from: [f32; 3],
    to: [f32; 3],
    current: [f32; 3],
    duration: f32,
    elapsed: f32,
    last: f32,
}

impl Transition {
    fn new(from: [f32; 3], to: [f32; 3], duration: f32, now: f32) -> Self {
        Self {
            from,
            to,
            current: if duration == 0. { to } else { from },
            duration,
            elapsed: 0.,
            last: now,
        }
    }
    fn advance(&mut self, now: f32) {
        if self.duration == 0. {
            return;
        }
        let mut delta = now - self.last;
        if now < self.last {
            delta += 1440.
        }
        self.last = now;
        self.elapsed += delta;
        self.current = if self.elapsed >= self.duration {
            self.to
        } else {
            let t = self.elapsed / self.duration;
            std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
        };
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Controller {
    rig: Option<Tgi>,
    bones: Vec<u32>,
    channels: BTreeMap<usize, Transition>,
}

impl Controller {
    fn request(&mut self, hash: u32, target: [f32; 3], duration: f32, now: f32) {
        let Some(index) = self.bones.iter().position(|&v| v == hash) else {
            return;
        };
        let from = self.channels.get(&index).map_or([0.; 3], |v| v.to);
        self.channels
            .insert(index, Transition::new(from, target, duration, now));
    }
    pub(super) fn advance(&mut self) {
        let now = minutes();
        for entry in self.channels.values_mut() {
            entry.advance(now)
        }
    }
}

impl From<&BoneMove> for Transition {
    fn from(saved: &BoneMove) -> Self {
        Self {
            from: saved.from,
            to: saved.to,
            current: saved.current,
            duration: saved.duration,
            elapsed: saved.elapsed,
            last: saved.last,
        }
    }
}

impl Controller {
    /// The controller on the rig of its object.
    fn on_rig(key: Tgi, bytes: &[u8]) -> Option<Self> {
        let rig = oh_formats::rig::parse(bytes).ok()?;
        Some(Self {
            rig: Some(key),
            bones: rig.bones.iter().map(|bone| bone.hash).collect(),
            channels: BTreeMap::new(),
        })
    }

    /// The moves of all bones the way a save keeps them.
    pub(super) fn moves(&self) -> Vec<BoneMove> {
        let channels = self.channels.iter();
        channels
            .map(|(&index, v)| BoneMove {
                bone: self.bones[index],
                from: v.from,
                to: v.to,
                current: v.current,
                duration: v.duration,
                elapsed: v.elapsed,
                last: v.last,
            })
            .collect()
    }
}

impl AnimationTracks {
    /// Takes up the saved moves. Without the rig the track stands.
    pub(super) fn resume_transform(&mut self, rig: Option<Tgi>) {
        let Some(saved) = self.playback.saved_transform(PRIORITY) else {
            return;
        };
        let controller = rig.and_then(|key| {
            let bytes = crate::object_factory::saved_or_catalog(key).ok()??;
            Controller::on_rig(key, &bytes)
        });
        let Some(mut controller) = controller else {
            return;
        };
        for saved in &saved {
            if let Some(index) = controller.bones.iter().position(|&b| b == saved.bone) {
                controller.channels.insert(index, saved.into());
            }
        }
        self.transform = Some(Box::new(controller));
    }
}

impl SavedComponents {
    fn controller(&self) -> Option<&Controller> {
        let tracks = self.animation.as_ref()?;
        if tracks.bind_pose {
            return None;
        }
        tracks.transform.as_deref()
    }

    pub(in crate::saved_native_reader) fn positions(&self, rig: Tgi) -> Vec<JointTranslationV1> {
        let Some(c) = self.controller().filter(|c| c.rig == Some(rig)) else {
            return Vec::new();
        };
        c.channels
            .iter()
            .map(|(&index, v)| JointTranslationV1 {
                index: index as u32,
                translation: v.current,
            })
            .collect()
    }

    pub(in crate::saved_native_reader) fn combined_positions(
        &self,
        rig: Tgi,
        look: Arc<[JointTranslationV1]>,
    ) -> Arc<[JointTranslationV1]> {
        let mut positions = self.positions(rig);
        if positions.is_empty() {
            return look;
        }
        // LookAt is evaluated on top of controller samples. Publish a
        // single position per joint even if both stages wrote it.
        positions.retain(|p| !look.iter().any(|v| v.index == p.index));
        positions.extend_from_slice(&look);
        positions.into()
    }
}

pub(crate) fn create(id: u64) {
    let Some((mount, source)) = crate::saved_native_reader::object_time_controller_source(id)
    else {
        return;
    };
    let mut controller = Controller::default();
    if let Ok(Some((key, bytes))) = source.rig_bytes(crate::object_factory::saved_or_catalog) {
        if let Some(ready) = Controller::on_rig(key, &bytes) {
            controller = ready;
        }
    }
    {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut().filter(|r| r.handle == mount) else {
            return;
        };
        let Some(tracks) = reader
            .components
            .get_mut(&id)
            .and_then(SavedComponents::animation_mut)
        else {
            return;
        };
        tracks.stop(PRIORITY);
        tracks.occupied.insert(PRIORITY);
        tracks.transform = Some(Box::new(controller));
        tracks.bind_pose = false;
    }
    playback::dispatch_finished(id);
}

pub(crate) fn set(id: u64, hash: u32, xyz: [u8; 12], duration: f32) {
    let to = std::array::from_fn(|i| f32::from_le_bytes(std::array::from_fn(|j| xyz[4 * i + j])));
    let now = minutes();
    with_components(id, |component| {
        if let Some(c) = component.animation_mut().and_then(|t| t.transform.as_mut()) {
            c.request(hash, to, duration, now);
        }
    });
}

/// The body of a route depends on visibility alone and does not read this
/// flag. What else the original uses it for is not established.
pub(crate) fn force(id: u64, _value: i32) {
    with_components(id, |_| {});
}

pub(crate) fn frame(lot: u64) -> Option<Vec<PositionV1>> {
    let readers = READERS.lock().ok()?;
    let mut out = vec![];
    let Some(reader) = readers.active.as_ref() else {
        return Some(out);
    };
    let posed = super::super::clip_pose::frame(reader, lot);
    for posed in &posed {
        let moved = posed.translations();
        out.extend(moved.into_iter().map(|(bone, translation)| PositionV1 {
            guid: posed.guid,
            rig_instance: posed.rig.instance,
            rig_group: posed.rig.group,
            bone,
            translation,
        }));
    }
    for (&guid, component) in &reader.components {
        // The pose of a clip has the moves of the controller in it.
        if posed.iter().any(|posed| posed.guid == guid) {
            continue;
        }
        let Some(controller) = component.controller() else {
            continue;
        };
        if component.is_sim()
            || super::super::scene_entry::object_floor(reader, guid, lot).is_none()
        {
            continue;
        }
        let Some(rig) = controller.rig else { continue };
        for (&index, v) in &controller.channels {
            out.push(PositionV1 {
                guid,
                rig_instance: rig.instance,
                rig_group: rig.group,
                bone: controller.bones[index],
                translation: v.current,
            });
        }
    }
    Some(out)
}

/// A controller on its way to `target` with one bone.
#[cfg(all(test, native_stubs))]
pub(super) fn moving(bone: u32, target: [f32; 3]) -> Controller {
    let mut controller = Controller {
        bones: vec![bone],
        ..Controller::default()
    };
    controller.request(bone, target, 4., 0.);
    controller
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrapped_minutes_and_retarget_use_previous_destination() {
        let mut c = Controller {
            bones: vec![7, 10],
            ..Default::default()
        };
        c.request(7, [2., 4., 6.], 4., 1439.);
        c.channels.get_mut(&0).unwrap().advance(1.);
        assert_eq!(c.channels[&0].current, [1., 2., 3.]);
        c.request(7, [4., 8., 12.], 4., 1.);
        assert_eq!(c.channels[&0].current, [2., 4., 6.]);
        c.channels.get_mut(&0).unwrap().advance(5.);
        assert_eq!(c.channels[&0].current, [4., 8., 12.]);
        c.request(10, [1.; 3], 0., 1.);
        c.request(20, [2.; 3], 0., 1.);
        assert_eq!(c.channels.len(), 2);
        assert_eq!(c.channels[&1].current, [1.; 3]);
    }
}
