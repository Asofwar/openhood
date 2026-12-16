//! Local offsets in rig order. These are additive deltas, not a posed skeleton.
use std::{collections::BTreeMap, ffi::c_void, ptr, sync::Arc};

use oh_assets::{
    game_character::GameCharacter,
    morphs::{builder_bone_morphs, WeightedBoneDelta},
};
use oh_dbpf::Tgi;
use oh_formats::{
    casp,
    morphs::{parse_bone_deltas, BoneDelta},
    rig, types,
};
use oh_vfs::Vfs;

use super::{model, with};
use crate::resources;

#[derive(Clone, Copy, Default)]
struct Offset {
    position: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}

struct Bone {
    name: Vec<u16>,
    hash: u32,
    rest: [f32; 3],
    offset: Offset,
}

pub(crate) struct Pose {
    pub(crate) rig: Tgi,
    bones: Vec<Bone>,
}

fn identity(flags: u32) -> u32 {
    let one = |mask| {
        let value: u32 = flags & mask;
        if value == 0 {
            1
        } else {
            value & value.wrapping_neg()
        }
    };
    let species = match flags & 0xcf00 {
        0 => 0x100,
        other => other,
    };
    one(0x7f) | one(0x3000) | species
}

impl Pose {
    fn read(vfs: &Vfs, key: Tgi) -> Option<Self> {
        let bytes = vfs.read(&vfs.get(&key)?).ok()?;
        let data = rig::parse(&bytes).ok()?;
        let bones = data
            .bones
            .into_iter()
            .map(|bone| Bone {
                name: bone.name.encode_utf16().collect(),
                hash: bone.hash,
                rest: bone.translation,
                offset: Offset::default(),
            })
            .collect();
        Some(Self { rig: key, bones })
    }

    pub(crate) fn adjustments(&self) -> Vec<WeightedBoneDelta> {
        self.bones
            .iter()
            .filter(|bone| {
                let offset = bone.offset;
                offset.position != [0.; 3] || offset.rotation != [0.; 4] || offset.scale != [0.; 3]
            })
            .map(|bone| WeightedBoneDelta {
                weight: 1.,
                delta: BoneDelta {
                    hash: bone.hash,
                    translation: bone.offset.position,
                    rotation: bone.offset.rotation,
                    scale: bone.offset.scale,
                },
            })
            .collect()
    }

    fn apply_face(&mut self, adjustments: Vec<WeightedBoneDelta>) {
        let indices: BTreeMap<_, _> = self
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.hash, i))
            .collect();
        for WeightedBoneDelta { delta, weight } in adjustments {
            let Some(&index) = indices.get(&delta.hash) else {
                continue;
            };
            let offset = &mut self.bones[index].offset;
            for axis in 0..3 {
                offset.position[axis] += delta.translation[axis] * weight;
                offset.scale[axis] += delta.scale[axis] * weight;
            }
            for axis in 0..4 {
                offset.rotation[axis] += delta.rotation[axis] * weight;
            }
        }
    }

    fn apply_slots(&mut self, vfs: &Vfs, part: Tgi, weights: [f32; 5]) -> Option<()> {
        let bytes = vfs.read(&vfs.get(&part)?).ok()?;
        let part = casp::parse(&bytes).ok()?;
        let slots = part
            .links
            .iter()
            .filter(|link| link.role == casp::Role::BoneDelta)
            .take(5);
        let mut inputs = Vec::new();
        for (i, (link, weight)) in slots.zip(weights).enumerate() {
            if i > 0 && weight <= 0. {
                continue;
            }
            let Some(key) = link.target.filter(|k| k.type_id == types::BONE_DELTA) else {
                continue;
            };
            let Some(bytes) = vfs.get(&key).and_then(|entry| vfs.read(&entry).ok()) else {
                continue;
            };
            let Ok(deltas) = parse_bone_deltas(&bytes) else {
                continue;
            };
            inputs.push((
                weight,
                deltas
                    .into_iter()
                    .map(|d| (d.hash, d.translation))
                    .collect::<BTreeMap<_, _>>(),
            ));
        }
        for bone in &mut self.bones {
            let hash = bone.hash;
            let slots = inputs
                .iter()
                .filter_map(|(weight, map)| Some((*weight, *map.get(&hash)?)));
            bone.apply_slot(slots);
        }
        Some(())
    }
}

impl Bone {
    fn apply_slot(&mut self, samples: impl Iterator<Item = (f32, [f32; 3])>) {
        let mut position = [0f32; 3];
        for (weight, target) in samples {
            for axis in 0..3 {
                position[axis] += (target[axis] - self.rest[axis]) * weight;
            }
        }
        let length = |[x, y, z]: [f32; 3]| z * z + y * y + x * x;
        // Keep the first part on a tie. Part offsets do not accumulate.
        if length(position) > length(self.offset.position) {
            self.offset.position = position;
        }
    }
}

fn slot_weights([a, b, c]: [f32; 3], d: f32) -> [f32; 5] {
    let d = d.min(1. - a);
    [1. - (a + b + d + c), a, b, c, d]
}

pub(crate) fn build(vfs: &Vfs, character: &GameCharacter) -> Option<Pose> {
    let appearance = &character.outfit.appearance;
    let flags = identity(appearance.age_gender_species());
    let key = resources::managed_key(resources::sim_rig_key(flags));
    let mut pose = Pose::read(vfs, key).or_else(|| Pose::read(vfs, character.rig_key()?))?;
    let weights = slot_weights(
        appearance.body_weights.unwrap_or_default(),
        appearance.morph_d.unwrap_or_default(),
    );
    for part in &character.spec.parts {
        let _ = pose.apply_slots(vfs, part.key, weights);
    }
    pose.apply_face(builder_bone_morphs(vfs, &character.outfit, flags).adjustments);
    Some(pose)
}

pub(crate) fn get(handle: u32) -> Option<Arc<Pose>> {
    let (pose, server, flags) = with(handle, |b| {
        Some((
            model::pose(b),
            b.part_cache.as_ref()?.server(),
            identity(b.age_gender_species),
        ))
    })?;
    pose.or_else(|| {
        let key = resources::managed_key(resources::sim_rig_key(flags));
        Pose::read(server.vfs(), key).map(Arc::new)
    })
}

pub(crate) fn count(handle: u32) -> u32 {
    get(handle).map_or(0, |pose| pose.bones.len() as u32)
}

/// # Safety
/// Each non-null argument must be writable for a Vector3 or XYZW quaternion
/// respectively. The managed return string uses the LPWStr task allocator.
#[allow(unsafe_code)]
pub(crate) unsafe fn query(
    handle: u32,
    index: u32,
    position: *mut c_void,
    orientation: *mut c_void,
    scale: *mut c_void,
) -> *mut c_void {
    let Some(pose) = get(handle) else {
        return ptr::null_mut();
    };
    let Some(bone) = pose.bones.get(index as usize) else {
        return ptr::null_mut();
    };
    for (target, value) in [(position, bone.offset.position), (scale, bone.offset.scale)] {
        if !target.is_null() {
            // SAFETY: this output holds a possibly unaligned managed Vector3.
            unsafe {
                target.cast::<[f32; 3]>().write_unaligned(value);
            }
        }
    }
    if !orientation.is_null() {
        // SAFETY: the orientation output is a possibly unaligned quaternion.
        unsafe {
            orientation
                .cast::<[f32; 4]>()
                .write_unaligned(bone.offset.rotation);
        }
    }
    resources::task_string(&bone.name, 0u16).map_or(ptr::null_mut(), |name| name.cast())
}

#[cfg(test)]
mod tests;
