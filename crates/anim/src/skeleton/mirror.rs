//! The other-handed version of a sampled pose. See docs/scriptcore/MirroredClips.md.

use anyhow::{ensure, Result};
use glam::Quat;
use oh_formats::rig::{self, mirror as bits};

use super::{Skeleton, Transform};

/// Bends the frame of an animal: its own parent is mirrored on X, but the
/// bones below it on Z.
const PELVIS_ROOT: &str = "b__ROOT_bind__";

/// A bone's part in a mirrored pose, as stored in the rig.
#[derive(Clone, Copy)]
pub(super) struct Mirror {
    opposite: Option<usize>,
    flags: u32,
}

impl From<&rig::Bone<'_>> for Mirror {
    fn from(bone: &rig::Bone<'_>) -> Self {
        Self {
            opposite: bone.opposite,
            flags: bone.flags,
        }
    }
}

impl Skeleton {
    /// Mirror the bones of an animal on Z. The sides of a human differ in X.
    pub fn set_animal(&mut self, animal: bool) {
        self.animal = animal;
    }

    pub fn is_animal(&self) -> bool {
        self.animal
    }

    /// Exchange the left and right sides of parent-local transforms. The
    /// second call restores the first pose. A rig without pairs changes nothing.
    pub fn mirror(&self, local: &mut [Transform]) -> Result<()> {
        ensure!(
            local.len() == self.joints.len(),
            "wrong mirrored pose length"
        );
        for (index, &Mirror { opposite, flags }) in self.mirror.iter().enumerate() {
            let Some(opposite) = opposite else { continue };
            let [mut own, mut other] = [local[index], local[opposite]];
            if flags & bits::SWAP_TRANSLATION != 0 {
                std::mem::swap(&mut own.translation, &mut other.translation);
            }
            if flags & bits::SWAP_ROTATION != 0 {
                std::mem::swap(&mut own.rotation, &mut other.rotation);
            }
            if flags & bits::SWAP_SCALE != 0 {
                std::mem::swap(&mut own.scale, &mut other.scale);
            }
            local[opposite] = other;
            let pelvis = self.animal && self.joints[index].name == PELVIS_ROOT;
            if flags & bits::REFLECT_TRANSLATION != 0 {
                if self.animal && index != 0 && !pelvis {
                    own.translation.z = -own.translation.z;
                } else {
                    own.translation.x = -own.translation.x;
                }
            }
            if flags & bits::REFLECT_ROTATION != 0 {
                let [x, y, z, w] = own.rotation.to_array();
                own.rotation = if pelvis {
                    Quat::from_xyzw(z, w, x, y)
                } else if self.animal && index != 0 {
                    Quat::from_xyzw(-x, -y, z, w)
                } else {
                    Quat::from_xyzw(x, -y, -z, w)
                };
            }
            local[index] = own;
        }
        Ok(())
    }

    /// Marks what the pose of these joints depends on: the joints above them,
    /// and the other side of each, since a mirrored clip exchanges the two.
    pub(crate) fn needed(&self, slots: impl IntoIterator<Item = usize>) -> Vec<bool> {
        let mut needed = vec![false; self.joints.len()];
        let mut open: Vec<_> = slots.into_iter().collect();
        while let Some(slot) = open.pop() {
            if std::mem::replace(&mut needed[slot], true) {
                continue;
            }
            open.extend(self.parents[slot]);
            open.extend(self.mirror.get(slot).and_then(|bone| bone.opposite));
            let others = self.mirror.iter().enumerate();
            open.extend(others.filter_map(|(i, bone)| (bone.opposite == Some(slot)).then_some(i)));
        }
        needed
    }

    /// The weights of a track mask for a mirrored clip: each bone takes the
    /// weight of its opposite.
    pub fn mirror_mask(&self, mask: &[f32]) -> Vec<f32> {
        (0..mask.len())
            .map(|index| {
                self.mirror
                    .get(index)
                    .and_then(|bone| mask.get(bone.opposite?))
                    .copied()
                    .unwrap_or(mask[index])
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use oh_formats::rig::{Bone, Rig};

    const REFLECT: u32 = bits::REFLECT_TRANSLATION | bits::REFLECT_ROTATION;
    const SWAP: u32 = bits::SWAP_TRANSLATION | bits::SWAP_ROTATION | bits::SWAP_SCALE;

    /// A root, the pelvis root, a spine and two hands. The left hand comes first.
    fn skeleton(animal: bool) -> Skeleton {
        let bone = |name: &'static str, parent, opposite, flags, hash| Bone {
            name: name.into(),
            parent,
            opposite: Some(opposite),
            flags,
            hash,
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            scale_shear: None,
            inverse_bind: None,
        };
        let mut skeleton = Skeleton::from_rig(&Rig {
            major: 4,
            minor: 2,
            name: "example".into(),
            bones: vec![
                bone("root", None, 0, REFLECT, 1),
                bone(PELVIS_ROOT, Some(0), 1, REFLECT, 2),
                bone("spine", Some(1), 2, REFLECT, 3),
                bone("left", Some(2), 4, REFLECT | SWAP, 4),
                bone("right", Some(2), 3, REFLECT, 5),
            ],
        })
        .unwrap();
        skeleton.set_animal(animal);
        skeleton
    }

    fn pose() -> Vec<Transform> {
        (1..=5u8)
            .map(|n| {
                let n = f32::from(n);
                Transform {
                    translation: Vec3::new(n, 0.5 * n, 0.25 - n),
                    rotation: Quat::from_xyzw(0.1 * n, 0.3, -0.2, 0.8).normalize(),
                    scale: Vec3::new(1., n, 1.),
                }
            })
            .collect()
    }

    #[test]
    fn a_joint_needs_its_parents_and_the_other_side() {
        let skeleton = skeleton(false);
        assert_eq!(skeleton.needed([1]), [true, true, false, false, false]);
        assert_eq!(skeleton.needed([3]), [true; 5]);
        assert_eq!(skeleton.needed([4]), [true; 5]);
        assert_eq!(skeleton.needed([]), [false; 5]);
    }

    #[test]
    fn a_mirrored_pose_is_the_reflection_of_the_other_side() -> Result<()> {
        for animal in [false, true] {
            let skeleton = skeleton(animal);
            let before = pose();
            let mut after = before.clone();
            skeleton.mirror(&mut after)?;
            let [old, new] = [&before, &after].map(|local| skeleton.evaluate(local).unwrap());
            // Seen from the actor, a bone is where its opposite was, with X negated.
            for (index, opposite) in [0, 1, 2, 4, 3].into_iter().enumerate() {
                let mut expected = old.world()[opposite].w_axis;
                expected.x = -expected.x;
                assert!(
                    new.world()[index].w_axis.abs_diff_eq(expected, 1e-4),
                    "bone {index}, animal {animal}"
                );
            }
            assert_eq!(after[3].scale, before[4].scale);
            skeleton.mirror(&mut after)?;
            assert_eq!(after, before);
        }
        Ok(())
    }

    #[test]
    fn a_mask_follows_the_pairs_and_a_rig_without_them_keeps_its_pose() -> Result<()> {
        assert_eq!(
            skeleton(false).mirror_mask(&[0., 0.1, 0.2, 0.3, 0.4]),
            [0., 0.1, 0.2, 0.4, 0.3]
        );
        let plain = Skeleton::from_json(br#"{"version":1,"joints":[{"id":1,"name":"root"}]}"#)?;
        let mut local = pose()[..1].to_vec();
        plain.mirror(&mut local)?;
        assert_eq!(local, pose()[..1]);
        assert_eq!(plain.mirror_mask(&[0.5]), [0.5]);
        assert!(plain.mirror(&mut pose()).is_err());
        Ok(())
    }
}
