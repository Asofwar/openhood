//! Some camera names are optional in the standard and widescreen tables.
//! Read the two fallback views and their common clipping range from the
//! installation. No code is loaded and no absolute addresses are assumed.
use super::{Profile, Shot, Tuning};
use crate::installed_image::{installed_file, section, ImageSection, Section};
use glam::{Quat, Vec3};
use std::sync::OnceLock;

pub(super) struct Defaults {
    pub tuning: Tuning,
    pub ends: [Shot; 2],
    pub depths: [f32; 2],
}

pub(super) fn installed() -> Option<&'static Defaults> {
    static DATA: OnceLock<Option<Defaults>> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut file = installed_file().ok()?;
        decode(
            &section(&mut file, Section::Text).ok()?,
            &section(&mut file, Section::ReadOnly).ok()?,
            &section(&mut file, Section::Data).ok()?,
        )
    })
    .as_ref()
}

fn at(image: &ImageSection, address: u32) -> Option<&[u8]> {
    image
        .bytes
        .get(address.checked_sub(image.address)? as usize..)
}

fn number(image: &ImageSection, address: u32) -> Option<f32> {
    let value = f32::from_le_bytes(at(image, address)?.get(..4)?.try_into().ok()?);
    value.is_finite().then_some(value)
}

fn decode(text: &ImageSection, ro: &ImageSection, data: &ImageSection) -> Option<Defaults> {
    // Gather only aligned references inside the two initialized sections.
    let refs = text
        .bytes
        .windows(4)
        .filter_map(|bytes| {
            let address = u32::from_le_bytes(bytes.try_into().ok()?);
            (address % 4 == 0 && (at(ro, address).is_some() || at(data, address).is_some()))
                .then_some(address)
        })
        .collect::<Vec<_>>();
    let marker = "FOV\0LookAt\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let mut matches = refs.windows(32).filter_map(|r| {
        // The close-up half-angle and height are adjacent to the field
        // names. The zoom maximum and momentum share one settings record.
        if r[31].checked_add(4)? != r[27]
            || !at(ro, r[27].checked_add(4)?)?.starts_with(&marker)
            || r[9] != r[12]
            || r[9].checked_add(8)? != r[11]
            || r[6] != r[30]
            || r[8] != r[2]
            || number(ro, r[2])? != -1.
            || number(ro, r[5])? != 1.
            || number(ro, r[6])? != 0.5
            || number(ro, r[28])? != 2.
        {
            return None;
        }
        let depths = [number(ro, r[0])?, number(ro, r[1])?];
        let z = number(ro, r[23])?;
        if !(0. < depths[0] && depths[0] < z && z < depths[1]) {
            return None;
        }
        let shot = |x, y, angle| {
            Some(Shot {
                eye: Vec3::new(number(ro, x)?, number(ro, y)?, z),
                rotation: Quat::IDENTITY,
                span: Profile::span(angle)?,
            })
        };
        let tuning = Tuning {
            fraction: number(data, r[11])?,
            rate: number(data, r[11].checked_add(4)?)?,
            exponent: number(data, r[11].checked_add(8)?)?,
            ease: *at(data, r[11].checked_add(12)?)?.first()? != 0,
            low: 0.,
            high: number(data, r[9])?,
        };
        Some(Defaults {
            depths,
            tuning: tuning.valid()?,
            ends: [
                shot(r[24], r[25], number(data, r[29])?)?,
                shot(r[26], r[27], 2. * number(ro, r[31])?)?,
            ],
        })
    });
    let found = matches.next()?;
    matches.next().is_none().then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_two_fallback_views_only_when_the_projection_record_is_unique() {
        let mut ro = ImageSection {
            address: 4096,
            bytes: vec![0; 256],
        };
        let mut data = ImageSection {
            address: 8192,
            bytes: vec![0; 256],
        };
        for (i, value) in [0.4_f32, 612., -1., 1., 0.5, 2., 8., -3., 2.4, 1.3, 0.1, 1.2]
            .into_iter()
            .enumerate()
        {
            ro.bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (i, value) in [0.8_f32, 0., 3.1, 2.2, 4., 0., 0.9].into_iter().enumerate() {
            data.bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        let marker = "FOV\0LookAt\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        ro.bytes[48..48 + marker.len()].copy_from_slice(&marker);
        let mut refs = [ro.address; 32];
        for (slot, i) in [
            (1, 1),
            (2, 2),
            (5, 3),
            (6, 4),
            (8, 2),
            (23, 6),
            (24, 7),
            (25, 8),
            (26, 9),
            (27, 11),
            (28, 5),
            (30, 4),
            (31, 10),
        ] {
            refs[slot] = ro.address + 4 * i;
        }
        for (slot, i) in [(9, 0), (11, 2), (12, 0), (29, 6)] {
            refs[slot] = data.address + 4 * i;
        }
        let mut text = ImageSection {
            address: 0,
            bytes: refs
                .into_iter()
                .flat_map(|p| p.to_le_bytes().into_iter().chain([255; 4]))
                .collect(),
        };
        let profile = decode(&text, &ro, &data).unwrap();
        assert_eq!(profile.depths, [0.4, 612.]);
        assert_eq!(profile.ends[0].eye, Vec3::new(-3., 2.4, 8.));
        assert_eq!(profile.ends[1].eye, Vec3::new(1.3, 1.2, 8.));
        assert!((profile.ends[1].lens() - 0.2).abs() < 1e-6);
        text.bytes.extend_from_within(..);
        assert!(decode(&text, &ro, &data).is_none());
    }
}
