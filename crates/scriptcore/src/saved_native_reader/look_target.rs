//! Resolve a LookAt task in the mounted world. The caller holds the reader lock.

use std::sync::Arc;

use anyhow::{anyhow, bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::lot::{parse_slot_table, StaticSlot};
use oh_world::native_objects::{
    attachment::resting_bone_frame, rotate_vector, slot_rotation, NativeWorldPose,
};

use super::{display_pose, queried_pose_in, swarm::attachment::Binding, Reader};
use crate::{
    estimates::{inverse_sqrt, reciprocal},
    sim_frame::{
        pose::{sample_pose, Playing},
        SimSampleV1,
    },
};

#[derive(Default)]
pub(super) struct Target {
    slot: Option<(Tgi, u32, Option<StaticSlot>)>,
    sim: Option<Sim>,
}

/// A Sim with an outfit and what its present tracks show.
struct Sim {
    binding: Arc<Binding>,
    playing: Playing,
    whole: Option<Arc<Sample>>,
    /// Only what a look needs of the pose.
    look: Option<Look>,
}

struct Look {
    tracks: Arc<[SimSampleV1]>,
    local: Arc<[oh_anim::Transform]>,
}

struct Sample {
    binding: Arc<Binding>,
    tracks: Arc<[SimSampleV1]>,
    pose: oh_anim::Pose,
}

impl Target {
    fn sim(
        &mut self,
        guid: u64,
        rig: Tgi,
        model: &Arc<crate::sim_models::Model>,
    ) -> Result<&mut Sim> {
        let kept = self.sim.take();
        let sim = match kept.filter(|sim| sim.binding.matches(guid, rig, model)) {
            Some(sim) => sim,
            None => Sim {
                binding: Arc::new(Binding::load(guid, rig, model)?),
                playing: Playing::of_packages(rig),
                whole: None,
                look: None,
            },
        };
        Ok(self.sim.insert(sim))
    }
}

impl Sim {
    fn whole(&mut self, tracks: Arc<[SimSampleV1]>) -> Result<Arc<Sample>> {
        if let Some(sample) = self.whole.as_ref().filter(|s| s.tracks == tracks) {
            return Ok(Arc::clone(sample));
        }
        let pose = self.binding.full_pose(&tracks, &mut self.playing)?;
        let sample = Arc::new(Sample {
            binding: Arc::clone(&self.binding),
            tracks,
            pose,
        });
        self.whole = Some(Arc::clone(&sample));
        Ok(sample)
    }

    fn look(&mut self, tracks: Arc<[SimSampleV1]>) -> Result<Arc<[oh_anim::Transform]>> {
        if let Some(look) = self.look.as_ref().filter(|look| look.tracks == tracks) {
            return Ok(Arc::clone(&look.local));
        }
        let whole = self.whole.as_ref().filter(|s| s.tracks == tracks);
        let local: Arc<[_]> = match whole {
            Some(sample) => sample.pose.local().into(),
            None => (self.binding.look_pose(&tracks, &mut self.playing)?).into(),
        };
        self.look = Some(Look {
            tracks,
            local: Arc::clone(&local),
        });
        Ok(local)
    }
}

type Input = (Arc<[SimSampleV1]>, Tgi, Arc<crate::sim_models::Model>);

/// What the pose of a Sim is made of, or nothing without a model or tracks.
fn input(reader: &Reader, guid: u64) -> Result<Option<Input>> {
    let input = reader
        .components
        .get(&guid)
        .filter(|item| item.is_sim())
        .and_then(|sim| sim.samples())
        .zip(reader.animation_rigs.get(&guid))
        .zip(crate::sim_models::built_model(reader.handle, guid));
    let Some(((tracks, &(rig, _)), model)) = input else {
        if let Some(cached) = reader.look_bindings.borrow_mut().get_mut(&guid) {
            cached.sim = None;
        }
        return Ok(None);
    };
    ensure!(
        !reader.time_controllers.contains_key(&guid),
        "clock controller on a Sim"
    );
    Ok(Some((tracks, rig, model)))
}

fn positions(reader: &Reader, guid: u64, rig: Tgi) -> Vec<crate::sim_frame::JointTranslationV1> {
    let components = reader.components.get(&guid);
    components.map(|c| c.positions(rig)).unwrap_or_default()
}

/// The local transforms of [`with_pose`], exact only for the joints that a
/// look needs: the others may stand at rest.
pub(super) fn with_look<T>(
    reader: &Reader,
    guid: u64,
    apply: impl FnOnce(&oh_anim::Skeleton, &[oh_anim::Transform]) -> Result<T>,
) -> Result<Option<T>> {
    let Some((tracks, rig, model)) = input(reader, guid)? else {
        return Ok(None);
    };
    if !positions(reader, guid, rig).is_empty() {
        return with_pose(reader, guid, |skeleton, pose| apply(skeleton, pose.local()));
    }
    let (binding, local) = {
        let mut bindings = reader.look_bindings.borrow_mut();
        let sim = bindings.entry(guid).or_default().sim(guid, rig, &model)?;
        (Arc::clone(&sim.binding), sim.look(tracks)?)
    };
    apply(&binding.skeleton, &local).map(Some)
}

/// Supply the same unmodified pose to each task, including when an observer
/// becomes a target. The cache borrow must end before another target is queried.
pub(super) fn with_pose<T>(
    reader: &Reader,
    guid: u64,
    apply: impl FnOnce(&oh_anim::Skeleton, &oh_anim::Pose) -> Result<T>,
) -> Result<Option<T>> {
    let Some((tracks, rig, model)) = input(reader, guid)? else {
        return Ok(None);
    };
    let sample = reader
        .look_bindings
        .borrow_mut()
        .entry(guid)
        .or_default()
        .sim(guid, rig, &model)?
        .whole(tracks)?;
    let positions = positions(reader, guid, rig);
    if positions.is_empty() {
        return apply(&sample.binding.skeleton, &sample.pose).map(Some);
    }
    let pose = crate::sim_frame::pose::apply_joint_overrides(
        &sample.binding.skeleton,
        sample.pose.clone(),
        &[],
        &positions,
    )?;
    apply(&sample.binding.skeleton, &pose).map(Some)
}

fn named_slot(reader: &Reader, target: u64, name: u32) -> Result<Option<StaticSlot>> {
    if name == 0 {
        return Ok(None);
    }
    let Some(key) = reader
        .world
        .handle_for_guid(target)
        .and_then(|handle| reader.world.get(handle))
        .and_then(|object| object.slot_resource)
    else {
        return Ok(None);
    };
    // LookAt searches the full table, regardless of availability for routing.
    let mut cache = reader.look_bindings.borrow_mut();
    let cached = &mut cache.entry(target).or_default().slot;
    if let Some((table, previous, row)) = *cached {
        if table == key && previous == name {
            return Ok(row);
        }
    }
    let row = crate::slots::find_slot_resource(key, |bytes| {
        let table = parse_slot_table(bytes)?;
        let Some(mut slot) = table.named_slot(name).copied() else {
            return Ok(None);
        };
        // A routing row never provides an animated joint, even if it names one.
        if table.routing.iter().any(|row| row.name_hash == name) {
            slot.bone_hash = 0;
        }
        Ok(Some(slot))
    })?
    .flatten();
    *cached = Some((key, name, row));
    Ok(row)
}

fn pose(reader: &Reader, guid: u64) -> Result<Option<NativeWorldPose>> {
    queried_pose_in(reader, guid).map_err(|()| anyhow!("unresolved LookAt pose for {guid:016X}"))
}

/// The queue uses the static pose of the target and the RSLT matrix. Joint
/// tracking belongs to the animator.
pub(super) fn resolve(
    reader: &Reader,
    target: u64,
    slot: u32,
    offset: [f32; 3],
) -> Result<[f32; 3]> {
    let owner = display_pose(reader, target)
        .map_err(|()| anyhow!("unresolved LookAt pose for {target:016X}"))?;
    let Some(owner) = owner else {
        return Ok(offset);
    };
    let Some(row) = named_slot(reader, target, slot)? else {
        return Ok(owner.transform_point(offset));
    };
    let mut local = crate::route_search::world_slots::local_matrix(&row);
    if row.flags.unwrap_or_default() & 0x0080_0000 != 0 {
        let water = reader
            .routing
            .as_ref()
            .and_then(|routing| routing.sea_level)
            .context("missing water height for LookAt slot")?;
        local[3][1] = water - owner.position[1];
    }
    let frame = owner.transform_affine(std::array::from_fn(|i| local.map(|vector| vector[i])));
    ensure!(
        frame.iter().flatten().all(|v| v.is_finite()),
        "invalid LookAt slot matrix"
    );
    let [x, y, z] = offset;
    Ok(frame.map(|[right, up, forward, origin]| x * right + origin + y * up + z * forward))
}

type Frame = [[f32; 4]; 3];

pub(super) fn resource(key: Tgi) -> Result<std::borrow::Cow<'static, [u8]>> {
    crate::object_factory::saved_or_catalog(key)?
        .with_context(|| format!("missing LookAt animation resource {key}"))
}

/// Non-Sim model joints use the active object tracks or a local clock rotation.
pub(super) fn object_joint(
    reader: &Reader,
    target: u64,
    key: Tgi,
    bone: u32,
) -> Result<Option<Frame>> {
    ensure!(
        key.type_id == oh_formats::types::RIG,
        "invalid LookAt skeleton"
    );
    let bytes = resource(key)?;
    let mut rig = oh_formats::rig::parse(&bytes)?;
    if !rig.bones.iter().any(|joint| joint.hash == bone) {
        return Ok(None);
    }
    let samples = reader
        .components
        .get(&target)
        .and_then(|item| item.samples())
        .unwrap_or_default();
    if let Some(clock) = reader.time_controllers.get(&target) {
        ensure!(
            samples.is_empty(),
            "mixed clock and CLIP tracks on LookAt target"
        );
        let tick = i64::try_from(crate::tasks::oh_task_now())?;
        let seconds = crate::ambient_world::seconds_of_day(tick);
        for joint in &mut rig.bones {
            if let Some(rotation) = clock.rotation_at(joint.hash, seconds) {
                joint.rotation = rotation;
            }
        }
    }
    let positions = reader
        .components
        .get(&target)
        .map(|c| c.positions(key))
        .unwrap_or_default();
    if samples.is_empty() && positions.is_empty() {
        return resting_bone_frame(&rig, bone)
            .context("invalid LookAt joint chain")
            .map(Some);
    }
    let skeleton = oh_anim::Skeleton::from_rig(&rig)?;
    let index = skeleton.slot(bone).context("missing LookAt joint")?;
    let pose = sample_pose(&skeleton, &samples, &[], resource)?;
    let pose = crate::sim_frame::pose::apply_joint_overrides(&skeleton, pose, &[], &positions)?;
    let [x, y, z, _] = pose.world()[index].transpose().to_cols_array_2d();
    Ok(Some([x, y, z]))
}

/// The bone where the rig itself puts it. `None` for an unknown bone.
pub(super) fn resting_joint(key: Tgi, bone: u32) -> Result<Option<Frame>> {
    let bytes = resource(key)?;
    let rig = oh_formats::rig::parse(&bytes)?;
    if !rig.bones.iter().any(|joint| joint.hash == bone) {
        return Ok(None);
    }
    let frame = resting_bone_frame(&rig, bone).context("invalid resting joint chain")?;
    Ok(Some(frame))
}

/// None outside means no pose has been built. None inside means a missing joint.
pub(super) fn sim_joint(reader: &Reader, target: u64, bone: u32) -> Result<Option<Option<Frame>>> {
    with_pose(reader, target, |skeleton, pose| {
        Ok(skeleton.slot(bone).map(|index| {
            let [x, y, z, _] = pose.world()[index].transpose().to_cols_array_2d();
            [x, y, z]
        }))
    })
}

/// The animator tracks a joint origin, independent of the task's slot offset.
/// Without a model the caller retains the previous world point. The point may be
/// non-finite: a model without geometry has an empty box whose height overflows.
/// That does not stop the gaze.
pub(super) fn current(
    reader: &Reader,
    target: u64,
    slot: u32,
    height_factor: f32,
) -> Result<Option<[f32; 3]>> {
    let Some(object) = reader
        .world
        .handle_for_guid(target)
        .and_then(|handle| reader.world.get(handle))
        .filter(|object| object.spatial.model)
    else {
        return Ok(None);
    };
    let Some(owner) = pose(reader, target)? else {
        return Ok(None);
    };
    let bone = named_slot(reader, target, slot)?.map_or(0, |row| row.bone_hash);
    if let Some(&(rig, _)) = reader.animation_rigs.get(&target).filter(|_| bone != 0) {
        let joint = if object.spatial.sim {
            let Some(frame) = sim_joint(reader, target, bone)? else {
                return Ok(None);
            };
            frame
        } else {
            object_joint(reader, target, rig, bone)?
        };
        if let Some(frame) = joint {
            let point = owner.transform_affine(frame).map(|row| row[3]);
            ensure!(
                point.into_iter().all(f32::is_finite),
                "invalid LookAt joint position"
            );
            return Ok(Some(point));
        }
    }
    // Only the minimum corner is transformed. Height is measured in model space.
    let [min, max] = super::map_tag::local_bounds(reader, object)?;
    let [x, _, z] = owner.position;
    let y = owner.transform_point(min)[1] + (max[1] - min[1]) * height_factor;
    Ok(Some([x, y, z]))
}

fn norm_squared([x, y, z, w]: [f32; 4]) -> f32 {
    (z * z + x * x) + (w * w + y * y)
}

#[derive(Debug)]
pub(super) struct LocalTarget {
    pub(super) point: [f32; 3],
    pub(super) unscaled: [f32; 3],
    pub(super) scale: [f32; 3],
}

/// The worker inverts the owner's translation and scale separately. In particular
/// only the world point is scaled before the two rotations. A basis without a
/// finite inverse, an all-zero one included, is refused with its values. The
/// world point is not judged here: without a finite distance the result has no
/// direction, which the pose solver answers itself.
pub(super) fn local_target(reader: &Reader, owner: u64, world: [f32; 3]) -> Result<LocalTarget> {
    let frame = pose(reader, owner)?.context("missing LookAt owner")?;
    let axes = [frame.x_axis(), frame.up, frame.z_axis()];
    let scale = axes.map(|[x, y, z]| (z * z + y * y + x * x).sqrt());
    let q = slot_rotation(axes[0], axes[1], axes[2]);
    let factor = inverse_sqrt(norm_squared(q), 2);
    let [x, y, z, w] = q.map(|value| value * factor);
    let inv_norm = reciprocal(norm_squared([x, y, z, w]));
    let inv = [-x, -y, -z, w].map(|value| value * inv_norm);
    let inv_scale = scale.map(reciprocal);
    let scaled = std::array::from_fn(|i| world[i] * inv_scale[i]);
    let point = rotate_vector(inv, scaled);
    let origin = rotate_vector(inv, frame.position);
    let point: [f32; 3] = std::array::from_fn(|i| point[i] - origin[i]);
    let unscaled = rotate_vector(inv, std::array::from_fn(|i| world[i] - frame.position[i]));
    if !inv
        .into_iter()
        .chain(scale)
        .chain(inv_scale)
        .all(f32::is_finite)
    {
        let parent = reader
            .world
            .handle_for_guid(owner)
            .and_then(|handle| reader.world.get(handle)?.transform?.parent)
            .map_or_else(
                || "none".to_owned(),
                |p| format!("{:016X} slot {:08X}", p.guid, p.slot_hash),
            );
        let [x, up, z] = axes;
        bail!(
            "invalid LookAt owner frame of {owner:016X}: position {:?} x {x:?} up {up:?} \
             z {z:?} scale {scale:?} parent {parent}",
            frame.position
        );
    }
    Ok(LocalTarget {
        point,
        unscaled,
        scale,
    })
}

#[cfg(test)]
pub(in crate::saved_native_reader) use tests::{
    rig as fixture_rig, table_with_flags as fixture_slots,
};

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::saved_native_reader::{NativeObjects, SavedNativeReader, READERS, TEST_WORLD};
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_formats::lot::RSLT_TYPE;
    use oh_world::native_objects::{NativeGroupFrame, NativeObjectState, NativeTransform};

    const SLOTS: Tgi = Tgi {
        type_id: RSLT_TYPE,
        group: 0,
        instance: 7,
    };

    pub(in crate::saved_native_reader) fn owner() -> NativeObjectState {
        NativeObjectState {
            guid: 11,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: Some(SLOTS),
            managed_record: None,
            transform: Some(NativeTransform {
                position: [10., 4., 30.],
                rotation: [0., 1., 0., 0.],
                parent: None,
            }),
            location: None,
        }
    }

    fn table() -> Vec<u8> {
        table_with_flags(0x0080_0000)
    }

    /// Bone 2 has a routing slot 9, bone 3 a containment slot 10.
    pub(in crate::saved_native_reader) fn table_with_flags(flags: u32) -> Vec<u8> {
        adjusted_table(flags, None)
    }

    /// `offset` moves the containment slot.
    fn adjusted_table(flags: u32, offset: Option<[f32; 3]>) -> Vec<u8> {
        let mut chunk = b"RSLT".to_vec();
        chunk.extend(
            [4u32, 1, 1, 0, 1, 0, 9, 2]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        let matrix = [0f32, 0., -1., 4., 0., 1., 0., 2., 1., 0., 0., 1.];
        chunk.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        chunk.extend(0u32.to_le_bytes());
        chunk.extend([10u32, 3, flags].into_iter().flat_map(u32::to_le_bytes));
        chunk.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        chunk.extend(u32::from(offset.is_some()).to_le_bytes());
        if let Some(offset) = offset {
            chunk.extend(0u32.to_le_bytes());
            let values = offset.into_iter().chain([0.; 3]);
            chunk.extend(values.flat_map(f32::to_le_bytes));
        }
        chunk.extend([11u32, 0].into_iter().flat_map(u32::to_le_bytes));
        chunk.extend(matrix.into_iter().flat_map(f32::to_le_bytes));
        chunk.extend([1u32, 0].into_iter().flat_map(u32::to_le_bytes));
        chunk.extend(
            [1f32, 0., 2., 0., 0., std::f32::consts::FRAC_PI_2]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        let mut data: Vec<_> = [3, 1, 0, 0, 1, 1, 0, RSLT_TYPE, 0, 44, chunk.len() as u32]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend(chunk);
        data
    }

    /// Bones 2 and 3. Bone 2 is the opposite of both.
    pub(crate) fn rig() -> Vec<u8> {
        let mut data: Vec<_> = [4u32, 2, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        for (id, parent, position) in [(2u32, u32::MAX, [0f32, 1., 0.]), (3, 0, [1., 0.5, 0.])] {
            data.extend(
                position
                    .into_iter()
                    .chain([0., 0., 0., 1., 1., 1., 1.])
                    .flat_map(f32::to_le_bytes),
            );
            data.extend(1u32.to_le_bytes());
            data.push(b'a' + id as u8);
            data.extend([0, parent, id, 0].into_iter().flat_map(u32::to_le_bytes));
        }
        data.extend(0u32.to_le_bytes());
        data
    }

    /// A newborn Sim keeps the slot table of a grown one, whose rows name bones
    /// that the rig of its age does not have.
    #[test]
    fn a_slot_whose_bone_the_rig_lacks_takes_its_record_frame() -> Result<()> {
        use crate::saved_native_reader::{object_display_position, slot_links::attach_with_offset};
        use oh_formats::types;
        use oh_world::native_objects::{NativeParent, NativeTransform};
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            ..SLOTS
        };
        // Row 10 names bone 3, and this rig has bones 2 and 4.
        let mut bones = rig();
        let last = bones.len() - 12;
        assert_eq!(bones[last], 3);
        bones[last] = 4;
        let mut package = PackageWriter::new();
        package.add(SLOTS, &table_with_flags(0), false)?;
        package.add(rig_key, &bones, false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let world = NativeObjects::from_saved([
            owner(),
            NativeObjectState {
                guid: 12,
                ..owner()
            },
        ])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.animation_rigs.insert(11, (rig_key, false));
        }
        let local = NativeTransform {
            position: [0., 2., 0.],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: 11,
                slot_hash: 10,
                flags: [0, 0],
            }),
        };
        assert_eq!(attach_with_offset(12, local, false), 0);
        // The owner's pose, the matrix of row 10 and two metres up.
        assert_eq!(object_display_position(12), [6., 8., 29.]);
        // Nothing moves the child, so no joint is followed.
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().slot_joints.is_empty());
        drop(readers);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn attached_child_tracks_the_animated_seat_until_detach() -> Result<()> {
        use crate::saved_native_reader::component_queries::{
            playback::ROUTE_PRIORITY, SavedComponents,
        };
        use crate::sim_frame::{pose::tests::linear_clip, SimSampleV1};
        use oh_formats::types;
        /// The owner's pose, the static frame of row 10 and two metres up.
        const ROW: [f32; 3] = [6., 8., 29.];
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            ..SLOTS
        };
        let clip_key = Tgi {
            type_id: types::CLIP,
            ..SLOTS
        };
        let mut package = PackageWriter::new();
        package.add(SLOTS, &table_with_flags(0), false)?;
        package.add(rig_key, &rig(), false)?;
        package.add(clip_key, &linear_clip()?.1, false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let mut target = owner();
        target.spatial.model = true;
        let world = NativeObjects::from_saved([
            target,
            NativeObjectState {
                guid: 12,
                ..owner()
            },
        ])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.animation_rigs.insert(11, (rig_key, false));
            reader
                .components
                .insert(11, SavedComponents::created_object(true));
        }
        let bind = |name, dy, occupy| {
            crate::saved_native_reader::slot_links::attach_bone(
                12,
                oh_world::native_objects::NativeTransform {
                    position: [0., dy, 0.],
                    rotation: [0., 0., 0., 1.],
                    parent: Some(oh_world::native_objects::NativeParent {
                        guid: 11,
                        slot_hash: name,
                        flags: [occupy, 1],
                    }),
                },
                false,
            )
        };
        assert_eq!(bind(999, 0., 0), 8);
        assert_eq!(bind(3, 0., 1), 5);
        let shown = || {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            world.world_pose(12).unwrap().position
        };
        // Scripts read the static pose, which animation never moves.
        let point = || {
            let point = crate::saved_native_reader::object_position(12);
            assert_eq!(
                crate::saved_native_reader::object_display_position(12),
                point
            );
            point
        };
        // No slot follows bone 2 except a routing row, which a bone lookup
        // skips: the child stands on the bone's rest pose.
        assert_eq!(bind(2, 2., 0), 0);
        assert_eq!((shown(), point()), ([10., 7., 30.], [10., 7., 30.]));
        // The containment row 10 follows bone 3 and lends its own frame.
        assert_eq!(bind(3, 2., 0), 0);
        assert_eq!((shown(), point()), ([9., 7.5, 30.], ROW));
        assert_eq!(bind(3, 0.5, 0), 1);
        assert_eq!(shown(), [9., 6., 30.]);
        assert_eq!(point(), [ROW[0], ROW[1] - 1.5, ROW[2]]);
        let link = crate::saved_native_reader::parent_attachment(12)
            .flatten()
            .unwrap();
        assert_eq!((link.guid, link.slot_hash, link.flags), (11, 3, [0, 1]));
        assert_eq!(crate::slots::attach_to_slot(12, 11, 10, 1, 0), 0);
        assert_eq!(shown(), [9., 5.5, 30.]);
        assert_eq!(point(), [ROW[0], ROW[1] - 2., ROW[2]]);
        for (seconds, y) in [(0.25, 6.), (0.75, 8.)] {
            let sample = SimSampleV1 {
                clip_instance: clip_key.instance,
                seconds,
                weight: 1.,
                priority: ROUTE_PRIORITY,
                ..Default::default()
            };
            READERS
                .lock()
                .unwrap()
                .active
                .as_mut()
                .unwrap()
                .components
                .get_mut(&11)
                .unwrap()
                .animation_mut()
                .unwrap()
                .route_samples(1, &[sample]);
            assert!(crate::saved_native_reader::component_queries::playback::advance(0.1, 0.1));
            assert_eq!(shown(), [10., y, 30.]);
            assert_eq!(point(), [ROW[0], ROW[1] - 2., ROW[2]]);
            // The look-at queue measures its angles between static poses.
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let target = resolve(reader, 12, 0, [0.; 3])?;
            assert_eq!(target, [ROW[0], ROW[1] - 2., ROW[2]]);
        }
        assert_eq!(crate::saved_native_reader::detach_from_parent(12), 1);
        crate::saved_native_reader::component_queries::stop_all_animation(11);
        assert!(crate::saved_native_reader::component_queries::playback::advance(0.1, 0.1));
        // The original writes back the static pose it read before the detach.
        assert_eq!(point(), [ROW[0], ROW[1] - 2., ROW[2]]);
        assert_eq!(shown(), point());
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A slot on a bone may add an adjustment. A child of the slot shows it in
    /// the frame of the bone; a clip that names the bone itself does not.
    #[test]
    fn an_adjusted_slot_on_a_bone_shows_its_child_beside_the_bone() -> Result<()> {
        use crate::saved_native_reader::{object_display_position, slot_links};
        use oh_formats::types;
        use oh_world::native_objects::{NativeParent, NativeTransform};
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            ..SLOTS
        };
        let mut package = PackageWriter::new();
        package.add(SLOTS, &adjusted_table(0, Some([0., 3., 0.])), false)?;
        package.add(rig_key, &rig(), false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let world = NativeObjects::from_saved([
            owner(),
            NativeObjectState {
                guid: 12,
                ..owner()
            },
        ])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.animation_rigs.insert(11, (rig_key, false));
        }
        let shown = || {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            world.world_pose(12).unwrap().position
        };
        // The bone is at (1, 1.5, 0) of an owner that looks back, the recorded
        // matrix at (4, 2, 1); the adjustment lifts both by 3.
        assert_eq!(slot_links::attach_to_slot(12, 11, 10, 1, 0), 0);
        assert_eq!(shown(), [9., 8.5, 30.]);
        assert_eq!(object_display_position(12), [6., 9., 29.]);
        let on_bone = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: 11,
                slot_hash: 3,
                flags: [0, 1],
            }),
        };
        assert_eq!(slot_links::attach_bone(12, on_bone, false), 0);
        assert_eq!(shown(), [9., 5.5, 30.]);
        // The same slot again: only a call with an offset writes the frame.
        let joint_shows = || {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let frame = reader.slot_joints[&12].frame(reader).unwrap();
            frame[1][3]
        };
        assert_eq!(slot_links::attach_to_slot(12, 11, 10, 1, 0), 0);
        assert_eq!(joint_shows(), 4.5);
        assert_eq!(slot_links::attach_to_slot(12, 11, 10, 1, 0), 1);
        assert_eq!((shown(), joint_shows()), ([9., 8.5, 30.], 4.5));
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A saved link to a bone follows the bone on the screen, like a link of a
    /// script or a clip. Scripts still read the static pose. Without the bone
    /// the object keeps its saved frame, and that refuses nothing.
    #[test]
    fn a_saved_object_on_a_bone_follows_the_animation() -> Result<()> {
        use crate::saved_native_reader::component_queries::{
            playback::{self, ROUTE_PRIORITY},
            SavedComponents,
        };
        use crate::sim_frame::{pose::tests::linear_clip, SimSampleV1};
        use oh_formats::types;
        use oh_world::native_objects::NativeParent;
        const FRAME: [[f32; 4]; 3] = [[1., 0., 0., 0.], [0., 1., 0., 9.], [0., 0., 1., 0.]];
        const STATIC: [f32; 3] = [10., 13., 30.];
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            ..SLOTS
        };
        let clip_key = Tgi {
            type_id: types::CLIP,
            ..SLOTS
        };
        let mut package = PackageWriter::new();
        package.add(SLOTS, &table_with_flags(0), false)?;
        package.add(rig_key, &rig(), false)?;
        package.add(clip_key, &linear_clip()?.1, false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let on_bone = |guid, bone| NativeObjectState {
            guid,
            transform: Some(NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: Some(NativeParent {
                    guid: 11,
                    slot_hash: bone,
                    flags: [0, 1],
                }),
            }),
            ..owner()
        };
        // Slot 10 is a table row that names bone 3.
        let mut in_slot = on_bone(14, 10);
        let link = in_slot.transform.as_mut().unwrap().parent.as_mut().unwrap();
        link.flags = [1, 0];
        let world = NativeObjects::from_saved_with_links(
            [owner(), on_bone(12, 3), on_bone(13, 999), in_slot],
            [
                ((11, 3, true), FRAME),
                ((11, 999, true), FRAME),
                ((11, 10, false), FRAME),
            ],
        )?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        mounted.set_visual_bindings(Default::default(), [(11, (rig_key, false))].into())?;
        let places = |guid| {
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            [world.world_pose(guid), world.transform_pose(guid)].map(|pose| pose.unwrap().position)
        };
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .components
            .insert(11, SavedComponents::created_object(true));
        assert!(playback::advance(0.1, 0.1));
        assert_eq!(places(12), [[9., 5.5, 30.], STATIC]);
        assert_eq!(places(14), [[9., 5.5, 30.], STATIC]);
        for (seconds, y) in [(0.25, 6.), (0.75, 8.)] {
            let sample = SimSampleV1 {
                clip_instance: clip_key.instance,
                seconds,
                weight: 1.,
                priority: ROUTE_PRIORITY,
                ..Default::default()
            };
            READERS
                .lock()
                .unwrap()
                .active
                .as_mut()
                .unwrap()
                .components
                .get_mut(&11)
                .unwrap()
                .animation_mut()
                .unwrap()
                .route_samples(1, &[sample]);
            assert!(playback::advance(0.1, 0.1));
            assert_eq!(places(12), [[10., y, 30.], STATIC]);
            assert_eq!(places(14), [[10., y, 30.], STATIC]);
        }
        assert_eq!(places(13), [STATIC; 2]);
        assert!(mounted.unsupported_calls()?.is_empty());

        // A bone that cannot be read later refuses nothing either: no script
        // attached the object. It keeps its last frame and follows again as
        // soon as the bone is back.
        let use_rig = |key| {
            let mut readers = READERS.lock().unwrap();
            let rigs = &mut readers.active.as_mut().unwrap().animation_rigs;
            rigs.insert(11, (key, false));
        };
        let missing = Tgi {
            instance: 77,
            ..rig_key
        };
        let last = places(12);
        use_rig(missing);
        for _ in 0..3 {
            assert!(playback::advance(0.1, 0.1));
            assert_eq!(places(12), last);
        }
        assert!(mounted.unsupported_calls()?.is_empty());
        use_rig(rig_key);
        assert!(playback::advance(0.1, 0.1));
        assert_eq!(places(12), last);

        // A script that sets the rig attaches the object anew, but the link
        // is still the saved one.
        assert_eq!(super::super::slot_links::set_rig(11, rig_key), 0);
        use_rig(missing);
        assert!(playback::advance(0.1, 0.1));
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn animator_uses_controller_time_instead_of_the_authored_frame() -> Result<()> {
        use crate::saved_native_reader::component_queries::{
            playback::ROUTE_PRIORITY, SavedComponents,
        };
        use crate::sim_frame::{pose::tests::linear_clip, SimSampleV1};
        use oh_formats::types;
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig_key = Tgi {
            type_id: types::RIG,
            ..SLOTS
        };
        let clip_key = Tgi {
            type_id: types::CLIP,
            ..SLOTS
        };
        let mut package = PackageWriter::new();
        package.add(SLOTS, &table(), false)?;
        package.add(rig_key, &rig(), false)?;
        package.add(clip_key, &linear_clip()?.1, false)?;
        let broken = Tgi {
            instance: 8,
            ..rig_key
        };
        package.add(broken, &[1; 6], false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let mut target = owner();
        target.spatial.model = true;
        let world = NativeObjects::from_saved([
            target,
            NativeObjectState {
                guid: 12,
                ..owner()
            },
        ])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for target in [0, 12, 99] {
            assert_eq!(current(reader, target, 10, 0.25)?, None);
        }
        assert_eq!(current(reader, 11, 10, 0.25)?, Some([10., 4.25, 30.]));
        reader.animation_rigs.insert(11, (rig_key, true));
        reader
            .components
            .insert(11, SavedComponents::created_object(true));
        for name in [0, 7, 9, 11] {
            assert_eq!(current(reader, 11, name, 0.25)?, Some([10., 4.25, 30.]));
        }
        assert_eq!(current(reader, 11, 10, 0.25)?, Some([9., 5.5, 30.]));
        for (seconds, y) in [(0.25, 6.), (0.75, 8.)] {
            let sample = SimSampleV1 {
                clip_instance: clip_key.instance,
                seconds,
                weight: 1.,
                priority: ROUTE_PRIORITY,
                ..Default::default()
            };
            reader
                .components
                .get_mut(&11)
                .unwrap()
                .animation_mut()
                .unwrap()
                .route_samples(1, &[sample]);
            // The CLIP replaces the entire local translation, including X.
            assert_eq!(current(reader, 11, 10, 0.25)?, Some([10., y, 30.]));
        }
        reader.animation_rigs.insert(11, (broken, false));
        assert!(current(reader, 11, 10, 0.25).is_err());
        let world = [7., 10., 33.];
        let local = local_target(reader, 11, world)?;
        assert_eq!(local.scale, [1.; 3]);
        for vector in [local.point, local.unscaled] {
            for (actual, expected) in vector.into_iter().zip([3., 6., -3.]) {
                // Two separately rotated positions round at world scale.
                assert!(
                    (actual - expected).abs() <= 4. * f32::EPSILON * 33.,
                    "{local:?}"
                );
            }
        }
        assert!(local_target(reader, 99, world).is_err());
        assert!(reader.look_bindings.borrow().contains_key(&11));
        drop(readers);
        assert!(crate::saved_native_reader::begin_initialization(
            mounted.handle()
        ));
        assert_eq!(crate::saved_native_reader::destroy_saved(11)?, Some(false));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(!reader.look_bindings.borrow().contains_key(&11));
        assert_eq!(current(reader, 11, 10, 0.25)?, None);
        Ok(())
    }

    #[test]
    fn owners_without_a_finite_inverse_frame_are_refused_with_their_values() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let child = |guid, slot_hash| NativeObjectState {
            guid,
            transform: Some(NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: Some(oh_world::native_objects::NativeParent {
                    guid: 11,
                    slot_hash,
                    flags: [1, 0],
                }),
            }),
            ..owner()
        };
        let flat = [[0.; 4]; 3];
        let flattened = [[0., 0., 0., 0.], [0., 4., 0., 0.], [0., 0., 8., 0.]];
        let world = NativeObjects::from_saved_with_slots(
            [owner(), child(12, 7), child(13, 8)],
            [((11, 7), flat), ((11, 8), flattened)],
        )?;
        let _mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let error = local_target(reader, 12, [20., 16., 40.]).unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "invalid LookAt owner frame of 000000000000000C: position [10.0, 4.0, 30.0] \
             x [0.0, 0.0, 0.0] up [0.0, 0.0, 0.0] z [0.0, 0.0, 0.0] scale [0.0, 0.0, 0.0] \
             parent 000000000000000B slot 00000007"
        );
        let error = local_target(reader, 13, [20., 16., 40.]).unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "invalid LookAt owner frame of 000000000000000D: position [10.0, 4.0, 30.0] \
             x [0.0, 0.0, 0.0] up [0.0, 4.0, 0.0] z [0.0, 0.0, -8.0] scale [0.0, 4.0, 8.0] \
             parent 000000000000000B slot 00000008"
        );
        Ok(())
    }

    /// The observer of a live refusal and a target whose model has no geometry:
    /// its VPXY box is the empty sentinel, finite in every corner.
    #[test]
    fn an_empty_model_box_gives_a_point_without_a_height_and_no_refusal() -> Result<()> {
        use oh_formats::lot::ModelBounds;
        use oh_world::native_objects::appearance::Appearance;
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let place = |guid, position, rotation| {
            let mut object = owner();
            object.guid = guid;
            object.spatial.model = true;
            object.transform = Some(NativeTransform {
                position,
                rotation,
                parent: None,
            });
            object
        };
        // A plain yaw: x = (0.40672737, 0, 0.9135496).
        let half = 0.913_549_6_f32.atan2(0.406_727_37) * -0.5;
        let position = [1352.2295, 11.024658, 1537.4152];
        let upright = [0., 0., 0., 1.];
        let mut world = NativeObjects::from_saved([
            place(11, position, [0., half.sin(), 0., half.cos()]),
            place(12, [1350., 11., 1537.], upright),
            place(13, [1350., 11., 1537.], upright),
        ])?;
        let unit = [[-0.5, 0., -0.5], [0.5, 1., 0.5]];
        for (guid, corners) in [(12, [[f32::MAX; 3], [-f32::MAX; 3]]), (13, unit)] {
            world.restore_appearance(
                guid,
                Appearance {
                    saved_model_bounds: Some(ModelBounds {
                        proxy_state: 0,
                        corners,
                    }),
                    ..Appearance::from_saved(Some(0), None)
                },
            );
        }
        let _mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let frame = pose(reader, 11)?.unwrap();
        for (axis, logged) in [
            (frame.x_axis(), [0.406_727_37, 0., 0.913_549_6]),
            (frame.z_axis(), [-0.913_549_6, 0., 0.406_727_37]),
        ] {
            for (actual, expected) in axis.into_iter().zip(logged) {
                assert!((actual - expected).abs() < 1e-6, "{axis:?}");
            }
        }
        let at = |target| current(reader, target, 0, 0.75).map(Option::unwrap);
        assert_eq!(at(12)?, [1350., f32::NEG_INFINITY, 1537.]);
        assert_eq!(at(13)?, [1350., 11.75, 1537.]);
        let known = |v: [f32; 3]| v.into_iter().all(f32::is_finite);
        for (target, finite) in [(13, true), (12, false)] {
            let local = local_target(reader, 11, at(target)?)?;
            assert!(local.scale.iter().all(|s| (s - 1.).abs() < 1e-6));
            assert_eq!(
                (known(local.point), known(local.unscaled)),
                (finite, finite)
            );
        }
        Ok(())
    }

    #[test]
    fn owner_scale_applies_to_the_point_before_subtracting_the_origin() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut parent = owner();
        parent.transform.as_mut().unwrap().rotation = [0., 0., 0., 1.];
        let child = NativeObjectState {
            guid: 12,
            transform: Some(NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: Some(oh_world::native_objects::NativeParent {
                    guid: 11,
                    slot_hash: 7,
                    flags: [1, 0],
                }),
            }),
            ..owner()
        };
        let matrix = [[2., 0., 0., 0.], [0., 4., 0., 0.], [0., 0., 8., 0.]];
        let world = NativeObjects::from_saved_with_slots([parent, child], [((11, 7), matrix)])?;
        let _mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let target = local_target(reader, 12, [20., 16., 40.])?;
        assert_eq!(target.scale, [2., 4., 8.]);
        for (actual, expected) in target
            .point
            .into_iter()
            .zip([0., 0., -25.])
            .chain(target.unscaled.into_iter().zip([10., 12., 10.]))
        {
            assert!((actual - expected).abs() < 1e-5, "{target:?}");
        }
        Ok(())
    }

    #[test]
    fn missing_target_is_absolute_and_missing_slot_keeps_the_owner_frame() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut package = PackageWriter::new();
        package.add(SLOTS, &table(), true)?;
        let bad = Tgi {
            instance: 8,
            ..SLOTS
        };
        package.add(bad, &[0; 12], false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let mut world = NativeObjects::from_saved([
            owner(),
            NativeObjectState {
                guid: 12,
                transform: None,
                ..owner()
            },
            NativeObjectState {
                guid: 13,
                slot_resource: Some(bad),
                ..owner()
            },
            NativeObjectState {
                guid: 14,
                slot_resource: None,
                ..owner()
            },
        ])?;
        world.set_slot_enabled(11, 9, false);
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.sea_level = Some(20.);
        let _mounted = SavedNativeReader::mount(
            world,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let offset = [1., 2., 3.];
        for target in [0, 12, 17] {
            assert_eq!(resolve(reader, target, 9, offset)?, offset);
        }
        for (target, name) in [(11, 0), (11, 99), (13, 0), (14, 9)] {
            assert_eq!(resolve(reader, target, name, offset)?, [9., 6., 27.]);
        }
        assert_eq!(resolve(reader, 11, 9, offset)?, [9., 8., 28.]);
        assert_eq!(resolve(reader, 11, 10, offset)?, [9., 22., 28.]);
        let adjusted = resolve(reader, 11, 11, offset)?;
        for (actual, expected) in adjusted.into_iter().zip([13., 5., 26.]) {
            assert!((actual - expected).abs() < 1e-5, "{adjusted:?}");
        }
        assert!(resolve(reader, 13, 9, offset).is_err());
        Ok(())
    }
}
