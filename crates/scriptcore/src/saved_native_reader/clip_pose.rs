//! The pose that a clip gives an object. The lid of a grill opens by one, and a
//! guitar comes into the hands by one. It hangs on the carry slot, a bone in the
//! Sim's spine that the clothes push in front of the body, and the link alone
//! leaves it upright in front of the chest.
use std::collections::{hash_map::Entry, HashMap};
use std::{cell::RefCell, sync::Arc};

use anyhow::{ensure, Context, Result};
use glam::Mat4;
use oh_anim::{Pose, Skeleton};
use oh_dbpf::Tgi;

use super::{component_queries::SavedComponents, look_target, scene_entry, Reader};
use crate::sim_frame::{
    pose::{apply_joint_overrides, Playing},
    JointRotationV1, JointTranslationV1, SimSampleV1,
};
use crate::time_controller::TimeController;

/// The last pose of each object that plays a clip.
pub(super) type Cache = RefCell<HashMap<u64, Memo>>;

/// Models at rest, by their rigs.
pub(super) type Rests = RefCell<HashMap<Tgi, (Arc<Skeleton>, Pose)>>;

pub(super) struct ClipPose {
    pub(super) guid: u64,
    pub(super) rig: Tgi,
    skeleton: Arc<Skeleton>,
    pose: Pose,
}

/// What a pose was made of. Most clips stand at their last frame, and each
/// frame asks for the rotations and the positions apart.
#[derive(PartialEq)]
struct Source {
    rig: Tgi,
    samples: Arc<[SimSampleV1]>,
    positions: Vec<JointTranslationV1>,
}

pub(super) struct Memo {
    source: Source,
    skeleton: Option<Arc<Skeleton>>,
    playing: Playing,
    /// `None` for a clip that cannot be read.
    pose: Option<Arc<ClipPose>>,
}

impl ClipPose {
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

fn source(reader: &Reader, guid: u64) -> Option<Source> {
    component_source(reader, guid, reader.components.get(&guid)?)
}

/// [`source`] for one who has the component already.
fn component_source(reader: &Reader, guid: u64, component: &SavedComponents) -> Option<Source> {
    let samples = component.plays_clip().then(|| component.samples())??;
    let &(rig, _) = reader.animation_rigs.get(&guid)?;
    if component.is_sim() || reader.time_controllers.contains_key(&guid) {
        return None;
    }
    let positions = component.positions(rig);
    Some(Source {
        rig,
        samples,
        positions,
    })
}

fn skeleton(rig: Tgi) -> Result<Arc<Skeleton>> {
    let bytes = look_target::resource(rig)?;
    let rig = oh_formats::rig::parse(&bytes)?;
    Ok(Arc::new(Skeleton::from_rig(&rig)?))
}

impl Memo {
    /// Takes over what the last pose of the object has read already.
    fn new(source: Source, old: Option<Self>) -> Self {
        let old = old.filter(|old| old.source.rig == source.rig);
        let (skeleton, playing) =
            old.map_or_else(Default::default, |old| (old.skeleton, old.playing));
        Self {
            source,
            skeleton,
            playing,
            pose: None,
        }
    }

    fn evaluate(&mut self, guid: u64) -> Result<ClipPose> {
        let rig = self.source.rig;
        let skeleton = match &self.skeleton {
            Some(skeleton) => skeleton,
            None => self.skeleton.insert(skeleton(rig)?),
        };
        let samples = &self.source.samples;
        let pose = (self.playing).sample_pose(skeleton, samples, &[], look_target::resource)?;
        let pose = apply_joint_overrides(skeleton, pose, &[], &self.source.positions)?;
        Ok(ClipPose {
            guid,
            rig,
            skeleton: Arc::clone(skeleton),
            pose,
        })
    }
}

/// The poses of the objects in the view of a lot that play a clip. An object
/// whose clip cannot be read stays at rest.
pub(super) fn frame(reader: &Reader, lot: u64) -> Vec<Arc<ClipPose>> {
    let mut memos = reader.clip_poses.borrow_mut();
    memos.retain(|guid, _| source(reader, *guid).is_some());
    // This passes over every object of the town, and few of them play a clip.
    let posed = reader.components.iter().filter_map(|(&guid, component)| {
        let source = component_source(reader, guid, component)?;
        scene_entry::object_floor(reader, guid, lot)?;
        posed(&mut memos, guid, source)
    });
    let mut posed: Vec<_> = posed.collect();
    posed.sort_unstable_by_key(|posed| posed.guid);
    posed
}

/// The pose of the object, evaluated only if its `source` has changed.
fn posed(memos: &mut HashMap<u64, Memo>, guid: u64, source: Source) -> Option<Arc<ClipPose>> {
    let memo = match memos.remove(&guid) {
        Some(memo) if memo.source == source => memo,
        old => {
            let mut memo = Memo::new(source, old);
            memo.pose = match memo.evaluate(guid) {
                Ok(pose) => Some(Arc::new(pose)),
                Err(error) => {
                    report(guid, &error);
                    None
                }
            };
            memo
        }
    };
    let pose = memo.pose.clone();
    memos.insert(guid, memo);
    pose
}

/// Where a bone of an object is now, seen from the object. `None` if its rig
/// has no such bone.
pub(super) fn joint(reader: &Reader, guid: u64, bone: u32) -> Result<Option<Mat4>> {
    let &(rig, _) = (reader.animation_rigs.get(&guid)).context("its target has no rig")?;
    if let Some(source) = source(reader, guid) {
        if let Some(posed) = posed(&mut reader.clip_poses.borrow_mut(), guid, source) {
            let slot = posed.skeleton.slot(bone);
            return Ok(slot.map(|slot| posed.pose.world()[slot]));
        }
    }
    let mut rests = reader.rest_poses.borrow_mut();
    let rest = match rests.entry(rig) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let skeleton = skeleton(rig)?;
            let pose = skeleton.bone_morph_pose([])?;
            entry.insert((skeleton, pose))
        }
    };
    let (skeleton, pose) = &*rest;
    let Some(slot) = skeleton.slot(bone) else {
        return Ok(None);
    };
    let component = reader.components.get(&guid);
    let positions = component.map_or_else(Vec::new, |c| c.positions(rig));
    let clock = reader.time_controllers.get(&guid);
    if positions.is_empty() && clock.is_none() {
        return Ok(Some(pose.world()[slot]));
    }
    let samples = component.and_then(|c| c.samples());
    ensure!(
        samples.map_or(true, |samples| samples.is_empty()),
        "its target has a clip without a pose beside its moved bones"
    );
    let rotations = clock.map_or_else(|| Ok(Vec::new()), |clock| turned(clock, skeleton))?;
    let pose = apply_joint_overrides(skeleton, pose.clone(), &rotations, &positions)?;
    Ok(Some(pose.world()[slot]))
}

/// The hands of a clock at the present time of day.
fn turned(clock: &TimeController, skeleton: &Skeleton) -> Result<Vec<JointRotationV1>> {
    let tick = i64::try_from(crate::tasks::oh_task_now())?;
    let seconds = crate::ambient_world::seconds_of_day(tick);
    let bones = (0..).zip(skeleton.joints());
    let turned = bones.filter_map(|(index, joint)| {
        let rotation = clock.rotation_at(joint.id, seconds)?;
        Some(JointRotationV1 { index, rotation })
    });
    Ok(turned.collect())
}

/// Every frame asks again, so an object is named once.
fn report(guid: u64, error: &anyhow::Error) {
    static NAMED: std::sync::Mutex<std::collections::BTreeSet<u64>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if NAMED.lock().is_ok_and(|mut named| named.insert(guid)) {
        eprintln!("Object {guid:016X} stays at rest: {error:#}");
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
    fn the_clip_of_an_object_moves_its_bones() -> Result<()> {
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
        // The clip moves bone 3 alone, a quarter of the way up to 4. It does so
        // in the hands of a Sim and on a shelf.
        let both = [(GUITAR, 3, [0., 1., 0.]), (VASE, 3, [0., 1., 0.])];
        assert_eq!(moved(LOT), both);
        assert_eq!(transform::frame(LOT).unwrap()[0].rig_group, rig_key.group);
        assert!(moved(LOT + 1).is_empty(), "another lot");
        let last = || {
            let readers = READERS.lock().unwrap();
            let poses = readers.active.as_ref().unwrap().clip_poses.borrow();
            Arc::clone(poses[&GUITAR].pose.as_ref().unwrap())
        };
        let first = last();
        // The clip turns nothing.
        assert!(clock_frame(LOT, 0.).unwrap().is_empty());
        assert!(Arc::ptr_eq(&first, &last()), "the same pose is read again");
        play(GUITAR, clip.instance, 0.5);
        assert!(playback::advance(0.1, 0.1));
        let on = [(GUITAR, 3, [0., 2., 0.]), both[1]];
        assert_eq!(moved(LOT), on, "a stale pose");
        assert!(Arc::ptr_eq(&first.skeleton, &last().skeleton));
        // Without the clip the object stays at rest, and nothing is refused.
        play(GUITAR, clip.instance + 1, 0.25);
        assert!(playback::advance(0.1, 0.1));
        assert_eq!(moved(LOT), both[1..]);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_slot_on_a_moved_bone_does_not_read_the_rig_again() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            group: 3,
            instance: 7,
        };
        let mut package = PackageWriter::new();
        package.add(rig_key, &rig(), false)?;
        let package = Package::from_bytes(package.finish()?)?;
        let resources = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let object = |guid| {
            let mut object = owner();
            object.guid = guid;
            object
        };
        let world = NativeObjects::from_saved([object(SHELF), object(VASE)])?;
        let _mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            for guid in [SHELF, VASE] {
                reader.animation_rigs.insert(guid, (rig_key, false));
                let mut item = SavedComponents::created_object(true);
                item.rig_request = Some(rig_key);
                reader.components.insert(guid, item);
            }
            let mut clock = crate::time_controller::TimeController::default();
            clock.rebind(rig_key, Some(vec![2, 3]));
            clock.set_period(2, 7.)?;
            reader.time_controllers.insert(VASE, clock);
        }
        transform::create(SHELF);
        let mut place = [0; 12];
        place[..4].copy_from_slice(&5f32.to_le_bytes());
        transform::set(SHELF, 2, place, 0.);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let moved = reader.components[&SHELF].positions(rig_key);
        assert_eq!(moved.len(), 1, "the bone does not move");
        let place = |guid| super::joint(reader, guid, 3).map(Option::unwrap);
        let expected = |guid| {
            let rows = super::look_target::object_joint(reader, guid, rig_key, 3)?.unwrap();
            anyhow::Ok(rows.map(|row| row[3]))
        };
        let both = [SHELF, VASE];
        for guid in both {
            let at = place(guid)?.w_axis.truncate();
            assert!(at.abs_diff_eq(expected(guid)?.into(), 1e-5), "{at}");
            assert!(super::joint(reader, guid, 99)?.is_none());
        }
        let before = [place(SHELF)?, place(VASE)?];
        drop(resources);
        assert!(expected(SHELF).is_err(), "the rig can still be read");
        assert_eq!([place(SHELF)?, place(VASE)?], before);
        Ok(())
    }
}
