use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Quat, Vec3};
use oh_anim::Skeleton;
use oh_dbpf::Tgi;
use oh_formats::{lot::ParentSlot, rcol, rig, slots, types};
use oh_vfs::Vfs;
use oh_world::lot::{LotSpec, ObjectSpec};

use super::object_spec;

pub(crate) struct Owner {
    pub native_id: u64,
    pub id: u32,
    pub slots: Option<Tgi>,
}

pub(crate) struct Child {
    pub owner: Owner,
    pub model: Tgi,
    pub position: Vec3,
    pub rotation: Quat,
}

#[derive(Default)]
pub(crate) struct Resources {
    roots: Vec<Owner>,
    children: BTreeMap<u64, Vec<(ParentSlot, Child)>>,
}

impl Resources {
    pub(crate) fn pending(&self) -> usize {
        self.children.values().map(Vec::len).sum()
    }

    pub(crate) fn add_root(&mut self, owner: Owner) {
        self.roots.push(owner);
    }

    pub(crate) fn add_child(&mut self, parent: ParentSlot, child: Child) {
        self.children
            .entry(parent.object_id)
            .or_default()
            .push((parent, child));
    }

    pub(crate) fn apply(mut self, lot: &mut LotSpec, vfs: &Vfs) -> Vec<String> {
        let mut issues = Vec::new();
        let mut ready = self.roots;
        let mut object_index: BTreeMap<_, _> = lot
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.id, index))
            .collect();
        let mut cache = BTreeMap::new();
        while let Some(owner) = ready.pop() {
            let Some(children) = self.children.remove(&owner.native_id) else {
                continue;
            };
            let Some(&index) = object_index.get(&owner.id) else {
                continue;
            };
            for (link, child) in children {
                let result = attach(
                    lot,
                    &lot.objects[index],
                    &owner,
                    &link,
                    &child,
                    vfs,
                    &mut cache,
                );
                match result {
                    Ok(object) => {
                        object_index.insert(object.id, lot.objects.len());
                        ready.push(child.owner);
                        lot.objects.push(object);
                    }
                    Err(error) => {
                        issues.push(format!("Object {} attachment: {error:#}", child.owner.id))
                    }
                }
            }
        }
        let unresolved: usize = self.children.values().map(Vec::len).sum();
        if unresolved > 0 {
            issues.push(format!(
                "Skipped {unresolved} attachments without a resolved parent"
            ));
        }
        issues
    }
}

fn attach(
    lot: &LotSpec,
    parent: &ObjectSpec,
    owner: &Owner,
    link: &ParentSlot,
    child: &Child,
    vfs: &Vfs,
    cache: &mut BTreeMap<Tgi, Result<BTreeMap<u32, Mat4>>>,
) -> Result<ObjectSpec> {
    let slot_key = owner.slots.context("parent has no containment resource")?;
    let slots = cache
        .entry(slot_key)
        .or_insert_with(|| slot_poses(vfs, slot_key));
    let slot = slots
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error:#}"))?
        .get(&link.slot_hash)
        .with_context(|| format!("unsupported slot {:08X}", link.slot_hash))?;
    let (scale, offset_rotation, offset_position) = slot.to_scale_rotation_translation();
    ensure!(
        scale.abs_diff_eq(Vec3::ONE, 0.001),
        "nonrigid attachment slot"
    );
    let parent_rotation =
        Quat::from_rotation_y(parent.yaw) * parent.tilt.map_or(Quat::IDENTITY, Quat::from_array);
    let rotation = parent_rotation * offset_rotation * child.rotation;
    let position = Vec3::from_array(parent.position)
        + parent_rotation * (offset_position + offset_rotation * child.position);
    object_spec(
        lot.size,
        child.owner.id,
        parent.level,
        child.model,
        position,
        rotation,
    )
    .context("attachment pose is outside the supported lot transform")
}

fn slot_poses(vfs: &Vfs, key: Tgi) -> Result<BTreeMap<u32, Mat4>> {
    let slots_entry = vfs
        .find(&key)
        .with_context(|| format!("missing slots {key}"))?;
    let bytes = vfs.read(&slots_entry)?;
    let slots = slots::parse_containment(&rcol::parse(&bytes)?)?;
    let rig_key = Tgi {
        type_id: types::RIG,
        ..key
    };
    let rig_entry = vfs
        .find(&rig_key)
        .with_context(|| format!("missing parent rig {rig_key}"))?;
    let bytes = vfs.read(&rig_entry)?;
    let skeleton = Skeleton::from_rig(&rig::parse(&bytes)?)?;
    let pose = skeleton.rest_pose()?;
    Ok(slots
        .into_iter()
        .filter_map(|(id, slot)| {
            if slot.offset.is_some() {
                return None;
            }
            let bone = skeleton.slot(slot.bone)?;
            Some((id, pose.world()[bone]))
        })
        .collect())
}
