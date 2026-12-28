//! The pose that a clip gives an object in the hands of a Sim. A guitar hangs on
//! the carry slot, a bone in the Sim's spine that the clothes push in front of
//! the body, and its own clip lays it into the hands: the link alone leaves it
//! upright in front of the chest.
use std::{cell::RefCell, collections::HashMap, sync::Arc};

use anyhow::Result;
use oh_anim::{Pose, Skeleton};
use oh_dbpf::Tgi;

use super::{look_target, scene_entry, Reader};
use crate::sim_frame::{
    pose::{apply_joint_overrides, sample_pose},
    JointTranslationV1, SimSampleV1,
};

/// The last pose of each object. Two streams ask for it in every frame, and
/// while the game is paused it stays the same.
pub(super) type Cache = RefCell<HashMap<u64, Arc<HeldPose>>>;

pub(super) struct HeldPose {
    pub(super) guid: u64,
    pub(super) rig: Tgi,
    samples: Arc<[SimSampleV1]>,
    positions: Vec<JointTranslationV1>,
    skeleton: Arc<Skeleton>,
    pose: Pose,
}

impl HeldPose {
    /// The bones that `part` finds elsewhere than at rest, with what it reads.
    fn moved<T: PartialEq>(&self, part: impl Fn(&oh_anim::Transform) -> T) -> Vec<(u32, T)> {
        let bones = self.skeleton.joints().iter().zip(self.pose.local());
        bones
            .map(|(joint, local)| (joint.id, part(&joint.rest), part(local)))
            .filter(|(_, rest, now)| rest != now)
            .map(|(bone, _, now)| (bone, now))
            .collect()
    }

    pub(super) fn rotations(&self) -> Vec<(u32, [f32; 4])> {
        self.moved(|local| local.rotation.to_array())
    }

    pub(super) fn translations(&self) -> Vec<(u32, [f32; 3])> {
        self.moved(|local| local.translation.to_array())
    }
}

/// Whether the object hangs on a Sim, itself or through what it stands in.
pub(super) fn is_held(reader: &Reader, guid: u64) -> bool {
    let state = |guid| {
        let handle = reader.world.handle_for_guid(guid)?;
        reader.world.get(handle)
    };
    let parent = |guid| Some(state(guid)?.transform?.parent?.guid);
    std::iter::successors(parent(guid), |&holder| parent(holder))
        .any(|holder| state(holder).is_some_and(|holder| holder.spatial.sim))
}

fn sample(reader: &Reader, guid: u64) -> Result<Option<Arc<HeldPose>>> {
    let component = reader.components.get(&guid);
    let samples = component.and_then(|c| c.samples()).unwrap_or_default();
    let (Some(component), Some(&(rig, _))) = (component, reader.animation_rigs.get(&guid)) else {
        return Ok(None);
    };
    if samples.is_empty() || reader.time_controllers.contains_key(&guid) {
        return Ok(None);
    }
    let positions = component.positions(rig);
    let mut cache = reader.held_poses.borrow_mut();
    let skeleton = match cache.get(&guid).filter(|last| last.rig == rig) {
        Some(last) if last.samples == samples && last.positions == positions => {
            return Ok(Some(Arc::clone(last)));
        }
        Some(last) => Arc::clone(&last.skeleton),
        None => {
            let bytes = look_target::resource(rig)?;
            Arc::new(Skeleton::from_rig(&oh_formats::rig::parse(&bytes)?)?)
        }
    };
    let pose = sample_pose(&skeleton, &samples, &[], look_target::resource)?;
    let pose = apply_joint_overrides(&skeleton, pose, &[], &positions)?;
    let held = Arc::new(HeldPose {
        guid,
        rig,
        samples,
        positions,
        skeleton,
        pose,
    });
    cache.insert(guid, Arc::clone(&held));
    Ok(Some(held))
}

/// The poses of what Sims hold in the view of a lot. An object whose clip
/// cannot be read stays at rest.
pub(super) fn frame(reader: &Reader, lot: u64) -> Vec<Arc<HeldPose>> {
    let mut cache = reader.held_poses.borrow_mut();
    cache.retain(|guid, _| reader.components.contains_key(guid));
    drop(cache);
    let playing = reader.components.iter().filter(|(_, component)| {
        !component.is_sim() && component.samples().is_some_and(|s| !s.is_empty())
    });
    playing
        .map(|(&guid, _)| guid)
        .filter(|&guid| scene_entry::object_floor(reader, guid, lot).is_some())
        .filter(|&guid| is_held(reader, guid))
        .filter_map(|guid| match sample(reader, guid) {
            Ok(pose) => pose,
            Err(error) => {
                report(guid, &error);
                None
            }
        })
        .collect()
}

/// Every frame asks again, so an object is named once.
fn report(guid: u64, error: &anyhow::Error) {
    static NAMED: std::sync::Mutex<std::collections::BTreeSet<u64>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if NAMED.lock().is_ok_and(|mut named| named.insert(guid)) {
        eprintln!("Held object {guid:016X} stays at rest: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use anyhow::Result;
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_formats::types;
    use oh_world::native_objects::{NativeParent, NativeTransform};

    use super::super::component_queries::{playback, transform, SavedComponents};
    use super::super::look_target::tests::{owner, rig};
    use super::super::{
        clock_frame, NativeObjects, SavedNativeReader, SavedPlacedLocation, READERS, TEST_WORLD,
    };
    use crate::sim_frame::{pose::tests::linear_clip, SimSampleV1};

    const LOT: u64 = 9;
    const SIM: u64 = 11;
    const GUITAR: u64 = 12;
    const SHELF: u64 = 13;
    const VASE: u64 = 14;

    #[test]
    fn the_clip_of_a_held_object_moves_its_bones_and_that_of_another_does_not() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            group: 3,
            instance: 7,
        };
        let clip = Tgi {
            type_id: types::CLIP,
            group: 0,
            ..rig_key
        };
        let mut package = PackageWriter::new();
        package.add(rig_key, &rig(), false)?;
        package.add(clip, &linear_clip()?.1, false)?;
        let package = Package::from_bytes(package.finish()?)?;
        let _resources = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let object = |guid, holder: Option<u64>| {
            let mut object = owner();
            object.guid = guid;
            object.spatial.sim = guid == SIM;
            object.transform = Some(NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: holder.map(|guid| NativeParent {
                    guid,
                    slot_hash: 10,
                    flags: [1, 0],
                }),
            });
            object
        };
        let world = NativeObjects::from_saved([
            object(SIM, None),
            object(GUITAR, Some(SIM)),
            object(SHELF, None),
            object(VASE, Some(SHELF)),
        ])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let play = |guid, instance, seconds| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let at = SavedPlacedLocation {
                lot: LOT,
                level: 0,
                room: None,
            };
            reader.locations.insert(guid, at);
            reader.animation_rigs.insert(guid, (rig_key, false));
            let mut item = SavedComponents::created_object(true);
            let sample = SimSampleV1 {
                clip_instance: instance,
                seconds,
                weight: 1.,
                priority: playback::ROUTE_PRIORITY,
                ..Default::default()
            };
            item.animation_mut().unwrap().route_samples(1, &[sample]);
            reader.components.insert(guid, item);
        };
        play(GUITAR, clip.instance, 0.25);
        play(VASE, clip.instance, 0.25);
        assert!(playback::advance(0.1, 0.1));
        let moved = |lot| {
            let rows = transform::frame(lot).unwrap();
            let rows = rows.iter().map(|row| (row.guid, row.bone, row.translation));
            rows.collect::<Vec<_>>()
        };
        // The clip moves bone 3 alone, a quarter of the way up to 4.
        assert_eq!(moved(LOT), [(GUITAR, 3, [0., 1., 0.])]);
        assert_eq!(transform::frame(LOT).unwrap()[0].rig_group, rig_key.group);
        assert!(moved(LOT + 1).is_empty(), "another lot");
        let last = || {
            let readers = READERS.lock().unwrap();
            let held = readers.active.as_ref().unwrap().held_poses.borrow();
            Arc::clone(&held[&GUITAR])
        };
        let first = last();
        // The clip turns nothing.
        assert!(clock_frame(LOT, 0.).unwrap().is_empty());
        assert!(Arc::ptr_eq(&first, &last()), "the same pose is read again");
        play(GUITAR, clip.instance, 0.5);
        assert!(playback::advance(0.1, 0.1));
        assert_eq!(moved(LOT), [(GUITAR, 3, [0., 2., 0.])], "a stale pose");
        assert!(Arc::ptr_eq(&first.skeleton, &last().skeleton));
        // Without the clip the object stays at rest, and nothing is refused.
        play(GUITAR, clip.instance + 1, 0.25);
        assert!(playback::advance(0.1, 0.1));
        assert!(moved(LOT).is_empty());
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }
}
