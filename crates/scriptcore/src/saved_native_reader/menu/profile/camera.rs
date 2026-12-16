//! Fit the interaction camera from the installation's optical parameters.
use super::{number, positive, unique, ImageSection, Result};
use crate::sim_frame::UiSimCameraV1;

pub(in crate::saved_native_reader::menu) struct Settings {
    base: UiSimCameraV1,
    frame_fov: Option<f32>,
    /// Lift, juvenile and adult size for horse, cat, dog and small dog.
    pets: [[f32; 3]; 4],
}

impl Settings {
    pub(in crate::saved_native_reader::menu) fn for_bounds(&self) -> Option<UiSimCameraV1> {
        Some(UiSimCameraV1 {
            horizontal_fov: self.frame_fov?,
            ..self.base
        })
    }

    pub(in crate::saved_native_reader::menu) fn for_flags(&self, ags: u32) -> UiSimCameraV1 {
        let mut fit = self.base;
        let species = (ags & 0xcf00) >> 8;
        if (2..=5).contains(&species) {
            let [lift, juvenile, grown] = self.pets[(species - 2) as usize];
            fit.half_edge *= if ags & 0x60 == 0 { juvenile } else { grown };
            fit.lift = lift;
        }
        fit
    }
}

pub(super) fn decode(ro: &ImageSection, data: &ImageSection, refs: &[u32]) -> Result<Settings> {
    let depths = unique(
        refs.windows(22).filter_map(|r| depths(ro, r)),
        "camera depths",
    )?;
    let mut settings = unique(
        refs.windows(27).filter_map(|r| fit(ro, data, r, depths)),
        "camera fit",
    )?;
    settings.frame_fov = frame_fov(ro, refs);
    Ok(settings)
}

fn frame_fov(ro: &ImageSection, refs: &[u32]) -> Option<f32> {
    // Both box-fitting routines refer to the same angle immediately before
    // the private scene message name. Do not guess an angle on other builds.
    let name = b"CAS/HostMsg\0";
    let mut offsets = ro
        .bytes
        .windows(name.len())
        .enumerate()
        .filter_map(|(index, bytes)| {
            if bytes != name {
                return None;
            }
            let address = ro
                .address
                .checked_add(u32::try_from(index.checked_sub(4)?).ok()?)?;
            (refs.iter().filter(|&&p| p == address).count() == 2).then_some(address)
        });
    let angle = positive(ro, offsets.next()?)?;
    (offsets.next().is_none() && angle < 180.).then_some(angle)
}

fn depths(ro: &ImageSection, r: &[u32]) -> Option<[f32; 2]> {
    // Projection bounds follow the basis initializers and precede the six
    // equally spaced zoom cues. The second pair bounds the focus range.
    if !r[..12].iter().all(|&p| p == r[0])
        || number(ro, r[0])? != 1.
        || !r[16..]
            .windows(2)
            .all(|p| p[0].checked_add(24) == Some(p[1]))
    {
        return None;
    }
    let near = positive(ro, r[12])?;
    let far = positive(ro, r[13])?;
    let low = positive(ro, r[14])?;
    let high = positive(ro, r[15])?;
    (near < low && low < high && high < far).then_some([near, far])
}

fn fit(ro: &ImageSection, data: &ImageSection, r: &[u32], depths: [f32; 2]) -> Option<Settings> {
    // The field of view precedes a shared scale referenced twice. Two pets
    // share their lift. The remaining coefficients occupy adjacent slots.
    if r[17].checked_add(4)? != r[23]
        || r[23] != r[26]
        || r[18] != r[19]
        || r[4] != r[13]
        || r[15].checked_add(4)? != r[12]
        || r[12].checked_add(4)? != r[10]
        || r[10].checked_add(4)? != r[0]
        || number(ro, r[1])? != 0.5
        || number(ro, r[16])? != 2.
    {
        return None;
    }
    let base = UiSimCameraV1 {
        horizontal_fov: positive(data, r[17]).filter(|&fov| fov < 180.)?,
        scale: positive(data, r[23])?,
        half_edge: positive(ro, r[2])?,
        lift: number(ro, r[0])?,
        depths,
    };
    let pet = |index: usize| {
        Some([
            number(ro, r[index])?,
            positive(ro, r[index + 2])?,
            positive(ro, r[index + 1])?,
        ])
    };
    let pets = [pet(7)?, pet(4)?, pet(10)?, pet(13)?];
    Some(Settings {
        base,
        pets,
        frame_fov: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_box_fitters_must_share_the_same_installed_angle() {
        let ro = ImageSection {
            address: 40,
            bytes: [23_f32.to_le_bytes().as_slice(), b"CAS/HostMsg\0"].concat(),
        };
        assert_eq!(frame_fov(&ro, &[40, 40]), Some(23.));
        assert_eq!(frame_fov(&ro, &[40, 44]), None);
    }

    #[test]
    fn camera_is_selected_by_species_and_growth_from_writable_optics() {
        let mut ro = ImageSection {
            address: 0,
            bytes: vec![0; 120],
        };
        let mut refs = std::array::from_fn::<_, 27, _>(|i| (4 * i) as u32);
        refs[0] = 116;
        refs[10] = 112;
        refs[12] = 108;
        refs[15] = 104;
        refs[13] = refs[4];
        refs[17] = 256;
        refs[18] = refs[19];
        refs[23] = 260;
        refs[26] = 260;
        for (index, value) in [
            (0, 0.1f32),
            (1, 0.5),
            (2, 0.2),
            (4, -0.4),
            (5, 0.8),
            (6, 0.6),
            (7, -0.5),
            (8, 1.2),
            (9, 1.),
            (10, -0.3),
            (11, 0.9),
            (12, 0.7),
            (14, 0.4),
            (15, 0.2),
            (16, 2.),
        ] {
            let i = refs[index] as usize;
            ro.bytes[i..i + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut data = ImageSection {
            address: 256,
            bytes: [19f32, 2.].into_iter().flat_map(f32::to_le_bytes).collect(),
        };
        let depths = [0.1, 10.];
        let camera = fit(&ro, &data, &refs, depths).unwrap();
        let human = camera.for_flags(0x1120);
        assert_eq!(
            (human.horizontal_fov, human.scale, human.lift),
            (19., 2., 0.1)
        );
        assert_eq!(camera.for_flags(0x220).half_edge, 0.2 * 1.2);
        assert_eq!(camera.for_flags(0x304).half_edge, 0.2 * 0.6);
        assert_eq!(camera.for_flags(0x440).half_edge, 0.2 * 0.9);
        assert_eq!(camera.for_flags(0x504).half_edge, 0.2 * 0.2);
        data.bytes[..4].copy_from_slice(&180f32.to_le_bytes());
        assert!(fit(&ro, &data, &refs, depths).is_none());
        data.bytes.truncate(2);
        assert!(fit(&ro, &data, &refs, depths).is_none());
    }
}
