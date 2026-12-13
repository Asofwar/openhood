//! Read private scene parameters from the local installation. Recognize
//! related tables by their references and the joint names used together.
//! Nothing from the image is loaded for execution.

use std::sync::OnceLock;

use anyhow::{ensure, Context, Result};

use crate::installed_image::{installed_file, section, ImageSection, Section};

mod camera;

pub(super) struct Motion {
    pub head_rate: f32,
    pub eye_rate: f32,
    pub angles: [f32; 2],
}

pub(super) struct Mask {
    pub radius: f32,
    /// Toddler, child, teen, elder, default.
    pub human: [f32; 5],
    /// Horse, cat, dog and small dog. Each pair has juvenile and adult cuts.
    pub pet: [[[f32; 2]; 2]; 4],
}

impl Mask {
    pub(super) fn thresholds(&self, ags: u32) -> [f32; 2] {
        let species = ags & 0xcf00;
        match species {
            0 | 0x100 => {
                let age = match ags & 0x7f {
                    2 => 0,
                    4 => 1,
                    8 => 2,
                    64 => 3,
                    _ => 4,
                };
                [self.human[age], 0.]
            }
            0x200..=0x500 => self.pet[((species >> 8) - 2) as usize][usize::from(ags & 0x60 != 0)],
            _ => [0.; 2],
        }
    }
}

pub(super) struct Profile {
    pub camera: Option<camera::Settings>,
    pub axes: [f32; 2],
    pub depth: f32,
    pub eye_limit: f32,
    pub human: Motion,
    pub pet: Motion,
    pub mask: Mask,
}

pub(super) fn installed() -> Option<&'static Profile> {
    static PROFILE: OnceLock<Option<Profile>> = OnceLock::new();
    PROFILE.get_or_init(|| load().ok()).as_ref()
}

fn load() -> Result<Profile> {
    let mut file = installed_file()?;
    decode(
        &section(&mut file, Section::Text)?,
        &section(&mut file, Section::ReadOnly)?,
        &section(&mut file, Section::Data)?,
    )
}

fn bytes(image: &ImageSection, address: u32) -> Option<&[u8]> {
    image
        .bytes
        .get(address.checked_sub(image.address)? as usize..)
}

fn number(image: &ImageSection, address: u32) -> Option<f32> {
    let value = f32::from_le_bytes(bytes(image, address)?.get(..4)?.try_into().ok()?);
    value.is_finite().then_some(value)
}

fn positive(image: &ImageSection, address: u32) -> Option<f32> {
    number(image, address).filter(|value| *value > 0.)
}

fn unique<T>(mut values: impl Iterator<Item = T>, name: &str) -> Result<T> {
    let value = values
        .next()
        .with_context(|| format!("missing menu {name}"))?;
    ensure!(values.next().is_none(), "ambiguous menu {name}");
    Ok(value)
}

fn decode(text: &ImageSection, ro: &ImageSection, data: &ImageSection) -> Result<Profile> {
    // A reference can start on any byte. Only aligned in-file destinations
    // can name a float or a joint in these tables.
    let refs = text
        .bytes
        .windows(4)
        .filter_map(|window| {
            let p = u32::from_le_bytes(window.try_into().ok()?);
            (p % 4 == 0
                && ((p.wrapping_sub(ro.address) as usize) < ro.bytes.len()
                    || (p.wrapping_sub(data.address) as usize) < data.bytes.len()))
            .then_some(p)
        })
        .collect::<Vec<_>>();
    let eye_limit = unique(
        refs.windows(14).filter_map(|r| eye_limit(ro, r)),
        "eye limit",
    )?;
    let mask = unique(
        refs.windows(18).filter_map(|r| mask(ro, data, r)),
        "head mask",
    )?;
    let (axes, depth, human, pet) = unique(
        refs.windows(33).filter_map(|r| motion(ro, data, r)),
        "motion parameters",
    )?;
    Ok(Profile {
        // Missing optics must not disable the independent pose controllers.
        camera: camera::decode(ro, data, &refs).ok(),
        axes,
        depth,
        eye_limit,
        human,
        pet,
        mask,
    })
}

fn eye_limit(ro: &ImageSection, r: &[u32]) -> Option<f32> {
    // The two eye routines share the same angular bounds and normalizer.
    if r[..7] != r[7..]
        || number(ro, r[1])? != 1.
        || number(ro, r[2])? != 0.5
        || number(ro, r[3])? != -1.
        || number(ro, r[4])? != std::f32::consts::TAU
        || number(ro, r[5])? != 0.
        || number(ro, r[6])? != 2.
    {
        return None;
    }
    positive(ro, r[0]).filter(|limit| *limit < std::f32::consts::FRAC_PI_2)
}

fn motion(
    ro: &ImageSection,
    data: &ImageSection,
    r: &[u32],
) -> Option<([f32; 2], f32, Motion, Motion)> {
    // Both solvers refer to one contiguous writable parameter block.
    let order = [2, 1, 0, 14, 13, 12, 9, 32, 30, 29, 28, 25];
    let mut params = [0.; 12];
    for (i, slot) in order.into_iter().enumerate() {
        if r[slot] != r[2].checked_add(i as u32 * 4)? {
            return None;
        }
        params[i] = positive(data, r[slot])?;
    }
    for (slot, bone) in [
        (4, "b__Neck0__"),
        (5, "b__Neck1__"),
        (6, "b__Neck2__"),
        (7, "b__Neck3__"),
        (8, "b__Head__"),
        (19, "b__LeftEye__"),
        (20, "b__RightEye__"),
        (22, "b__Root__"),
        (23, "b__Neck__"),
        (24, "b__Head__"),
    ] {
        let name = bytes(ro, r[slot])?.strip_prefix(bone.as_bytes())?;
        if name.first() != Some(&0) {
            return None;
        }
    }
    let [vertical, depth, horizontal, weight, pet_eye, pet_head, pet_rate, pitch, yaw, eye, head, rate] =
        params;
    let pet_angle = weight * positive(ro, r[15])?;
    let human = Motion {
        head_rate: head * rate,
        eye_rate: eye * rate,
        angles: [yaw, -pitch],
    };
    let pet = Motion {
        head_rate: pet_head * pet_rate,
        eye_rate: pet_eye * pet_rate,
        angles: [pet_angle; 2],
    };
    if [
        human.head_rate,
        human.eye_rate,
        pet.head_rate,
        pet.eye_rate,
        pet_angle,
    ]
    .iter()
    .any(|value| !value.is_finite())
    {
        return None;
    }
    Some(([horizontal, vertical], depth, human, pet))
}

fn mask(ro: &ImageSection, data: &ImageSection, r: &[u32]) -> Option<Mask> {
    if !r[..5]
        .windows(2)
        .all(|pair| pair[0].checked_sub(4) == Some(pair[1]))
        || r[5] != r[15]
        || r[7] != r[17]
        || r[9] != r[12]
        || r[13].checked_add(4)? != r[6]
    {
        return None;
    }
    let mut human = [0.; 5];
    for (field, &address) in human.iter_mut().zip(r) {
        *field = positive(data, address)?;
    }
    // The radius precedes the unbounded distance and the two adjacent cuts.
    if number(ro, r[13].checked_sub(4)?)? != f32::MAX {
        return None;
    }
    let radius = positive(ro, r[13].checked_sub(8)?)?;
    let read = |slot: usize| positive(ro, r[slot]);
    let pet = [
        [[read(11)?, read(9)?], [read(10)?, read(8)?]],
        [[read(7)?, 0.], [read(6)?, read(5)?]],
        [[read(14)?, 0.], [read(13)?, read(12)?]],
        [[read(17)?, 0.], [read(16)?, read(15)?]],
    ];
    Some(Mask { radius, human, pet })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads only the installed executable's parameter tables"]
    fn identifies_a_single_profile_in_the_installed_image() -> Result<()> {
        let profile = load()?;
        let camera = profile.camera.context("missing installed camera")?;
        assert!(camera.for_flags(0x220).half_edge > camera.for_flags(0x204).half_edge);
        assert!(camera.for_flags(0x104).lift > camera.for_flags(0x320).lift);
        assert!(profile.depth.is_finite() && profile.mask.radius > 0.);
        Ok(())
    }

    #[test]
    fn ambiguous_or_unmapped_parameters_are_rejected() {
        assert!(unique([1, 2].into_iter(), "candidate").is_err());
        let bad = ImageSection {
            address: 16,
            bytes: f32::NAN.to_le_bytes().to_vec(),
        };
        assert!(number(&bad, 15).is_none());
        assert!(number(&bad, 16).is_none());
        assert!(number(&bad, 17).is_none());
        assert!(decode(&bad, &bad, &bad).is_err());
    }
}
