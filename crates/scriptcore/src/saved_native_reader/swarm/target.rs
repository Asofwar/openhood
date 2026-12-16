//! An effect's second endpoint has its own object and slot. It never acquires
//! a child slot or changes the effect's primary Transform parent.

use anyhow::{ensure, Result};
use oh_formats::lot::{parse_slot_table, StaticSlot};
use oh_world::{native_objects::rotate_vector, particles::ParticlePose};

use super::super::{look_target, queried_pose_in, Reader, READERS};
use super::{attachment, graph};

const KEEP_UPRIGHT: u32 = 0x4000_0000;

pub(super) struct Target {
    owner: u64,
    row: StaticSlot,
    cache: Option<Box<attachment::Binding>>,
    pub(super) frame: Option<ParticlePose>,
}

fn local_frame(mut row: StaticSlot, joint: Option<ParticlePose>) -> ParticlePose {
    // A joint offset follows its animated axes. A static RSLT adjustment
    // instead acts on the authored matrix in the object's frame.
    if joint.is_some() {
        row.matrix = graph::IDENTITY;
    }
    let columns = crate::route_search::world_slots::local_matrix(&row);
    let local = std::array::from_fn(|i| columns.map(|axis| axis[i]));
    joint.map_or(local, |joint| graph::compose(joint, local))
}

/// Rotate the joint basis to world Y without moving the attachment point.
fn upright(mut frame: ParticlePose) -> ParticlePose {
    let [x, y, z] = frame.map(|axis| axis[1]);
    let length = (x * x + y * y + z * z).sqrt();
    if length == 0. {
        return frame;
    }
    let q = [-z, 0., x, y + length];
    let norm = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    let rotation = if norm > 0. {
        q.map(|v| v / norm)
    } else {
        [1., 0., 0., 0.]
    };
    for i in 0..3 {
        let axis = rotate_vector(rotation, frame.map(|row| row[i]));
        for (row, value) in frame.iter_mut().zip(axis) {
            row[i] = value;
        }
    }
    frame
}

impl Target {
    fn bind(reader: &Reader, owner: u64, name: u32, bone: bool) -> Result<Option<Self>> {
        let Some(key) = reader
            .world
            .handle_for_guid(owner)
            .and_then(|handle| reader.world.get(handle))
            .filter(|object| object.has_slots())
            .and_then(|object| object.slot_resource)
        else {
            return Ok(None);
        };
        let Some(table) =
            crate::slots::find_slot_resource(key, |data| Ok(parse_slot_table(data)?))?
        else {
            return Ok(None);
        };
        let row = if bone {
            let Some(mut row) = table.bone_slot(name).copied() else {
                return Ok(None);
            };
            // Bone selection addresses the joint origin, including when the
            // first matching slot has an authored translation of its own.
            row.offset = None;
            row.flags = row.flags.map(|flags| flags & KEEP_UPRIGHT);
            row
        } else {
            let Some(mut row) = table.named_slot(name).copied() else {
                return Ok(None);
            };
            if table.routing.iter().any(|slot| slot.name_hash == name) {
                row.bone_hash = 0;
            }
            row
        };
        let mut target = Self {
            owner,
            row,
            cache: None,
            frame: None,
        };
        // Bone lookup requires a matching joint, but the owner may still be
        // waiting for a world pose. Keep the binding until its first frame.
        let joint = target.joint(reader)?;
        if bone && joint.is_none() {
            return Ok(None);
        }
        target.frame = target.world_frame(reader, joint)?;
        Ok(Some(target))
    }

    fn joint(&mut self, reader: &Reader) -> Result<Option<ParticlePose>> {
        let owner = self.owner;
        let bone = self.row.bone_hash;
        if bone == 0 {
            return Ok(None);
        }
        let Some(&(rig, _)) = reader.animation_rigs.get(&owner) else {
            return Ok(None);
        };
        if reader.components.get(&owner).is_some_and(|c| c.is_sim()) {
            if let Some(joint) = attachment::target_joint(reader, owner, rig, bone, &mut self.cache)
            {
                return Ok(Some(joint));
            }
        }
        look_target::object_joint(reader, owner, rig, bone)
    }

    fn world_frame(
        &self,
        reader: &Reader,
        joint: Option<ParticlePose>,
    ) -> Result<Option<ParticlePose>> {
        if self.row.bone_hash != 0 && joint.is_none() {
            return Ok(None);
        }
        let Some(pose) = queried_pose_in(reader, self.owner).ok().flatten() else {
            return Ok(None);
        };
        let mut frame = pose.transform_affine(local_frame(self.row, joint));
        if joint.is_some() && self.row.flags.unwrap_or_default() & KEEP_UPRIGHT != 0 {
            frame = upright(frame);
        }
        ensure!(
            frame.iter().flatten().all(|n| n.is_finite()),
            "invalid beam frame"
        );
        Ok(Some(frame))
    }

    fn update(&mut self, reader: &mut Reader, guid: u64) {
        // Keep the last submitted matrix while the target has no world frame.
        if let Ok(Some(frame)) = self
            .joint(reader)
            .and_then(|joint| self.world_frame(reader, joint))
        {
            self.frame = Some(frame);
            if let Some(instance) = reader.particle_scene.instances.get_mut(&guid) {
                instance.runtime.set_target(frame);
            }
        }
    }
}

/// The managed call carries a translation argument. The component uses
/// the resolved slot's own adjustment for this particular message.
pub(crate) fn set(guid: u64, owner: u64, name: u32, _translation: [f32; 3], bone: bool) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.world.effect(guid).is_none() {
        return 0;
    }
    let target = match Target::bind(reader, owner, name, bone) {
        Ok(Some(target)) => target,
        Ok(None) => return 0,
        Err(error) => {
            eprintln!("Swarm target {owner:016X}/{name:08X}: {error:#}");
            return 0;
        }
    };
    if let (Some(frame), Some(instance)) =
        (target.frame, reader.particle_scene.instances.get_mut(&guid))
    {
        instance.runtime.set_target(frame);
    }
    reader.particle_scene.targets.insert(guid, target);
    1
}

pub(super) fn refresh_one(reader: &mut Reader, guid: u64) {
    if let Some(mut target) = reader.particle_scene.targets.remove(&guid) {
        target.update(reader, guid);
        reader.particle_scene.targets.insert(guid, target);
    }
}

pub(super) fn refresh(reader: &mut Reader) {
    let mut targets = std::mem::take(&mut reader.particle_scene.targets);
    for (&guid, target) in &mut targets {
        if reader.particle_scene.instances.contains_key(&guid) {
            target.update(reader, guid);
        }
    }
    reader.particle_scene.targets = targets;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_replaces_authored_frame_with_joint_before_slot_adjustment() {
        let mut row = StaticSlot {
            name_hash: 8,
            bone_hash: 5,
            flags: None,
            matrix: graph::IDENTITY,
            offset: Some([1., 2., 3., 0., 0., 0.]),
        };
        row.matrix[0][3] = 9.;
        let joint = [[0., -1., 0., 4.], [1., 0., 0., 0.], [0., 0., 1., 0.]];
        assert_eq!(local_frame(row, None).map(|r| r[3]), [10., 2., 3.]);
        let anchored = local_frame(row, Some(joint));
        assert_eq!(anchored.map(|r| r[3]), [2., 1., 3.]);
        let up = upright(anchored);
        assert_eq!(up.map(|r| r[3]), [2., 1., 3.]);
        assert!((up[1][1] - 1.).abs() < 1e-6);
    }
}
