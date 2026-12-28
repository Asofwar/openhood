//! The picture of one tattoo. It is the flat pattern that the template of the
//! game paints, without a body under it.
use image::{imageops, RgbaImage};
use oh_formats::{character_materials::parse_complate, texture};

use super::{super::encode_png, resources, Tgi};

const TEMPLATE: &str = "TattooTemplate";
/// The mask and the colors for its four channels.
type Pattern = (Tgi, [[f32; 3]; 4]);

fn pattern(xml: &[u8]) -> Option<Pattern> {
    let material = parse_complate(xml).ok()??;
    if material.name != TEMPLATE {
        return None;
    }
    let mut colors = [[0.; 3]; 4];
    for (color, channel) in colors.iter_mut().zip(["R", "G", "B", "A"]) {
        *color = material.color(&format!("Layer1Color{channel}"))?;
    }
    Some((material.texture("Layer1Mask")?, colors))
}

/// Every channel paints its color over the ones before it. The picture is as
/// opaque as the channels are together.
fn paint(mask: &RgbaImage, colors: &[[f32; 3]; 4], [width, height]: [u32; 2]) -> RgbaImage {
    let mut picture = imageops::resize(mask, width, height, imageops::FilterType::Triangle);
    for pixel in picture.pixels_mut() {
        let weights = pixel.0.map(|value| f32::from(value) / 255.);
        let mut ink = [0.; 3];
        for (color, weight) in colors.iter().zip(weights) {
            for (value, wanted) in ink.iter_mut().zip(color) {
                *value += (wanted - *value) * weight;
            }
        }
        let [r, g, b] = ink;
        let alpha = weights.iter().sum::<f32>();
        pixel.0 = [r, g, b, alpha].map(|value| (value.clamp(0., 1.) * 255.).round() as u8);
    }
    picture
}

/// The PNG of a tattoo, or nothing for a part of another template.
pub(super) fn picture(xml: &[u8], extent: [u32; 2]) -> Option<Vec<u8>> {
    let (key, colors) = pattern(xml)?;
    let bytes = resources::read_installed_resource(key).ok()?;
    let mask = texture::parse(&bytes).ok()?;
    let (width, height) = mask.mips().first()?.dimensions();
    let mask = RgbaImage::from_raw(width, height, mask.to_rgba8(0).ok()?)?;
    encode_png(&paint(&mask, &colors, extent), extent).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tattoo_is_as_opaque_as_its_mask_and_later_channels_lie_over_earlier() {
        let mask = RgbaImage::from_raw(
            4,
            1,
            vec![0, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 51, 0, 102, 0, 0],
        );
        let colors = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., 1.]];
        let picture = paint(&mask.unwrap(), &colors, [4, 1]);
        assert_eq!(picture.get_pixel(0, 0).0[3], 0);
        assert_eq!(picture.get_pixel(1, 0).0, [255, 0, 0, 255]);
        assert_eq!(picture.get_pixel(2, 0).0, [204, 0, 51, 255]);
        assert_eq!(picture.get_pixel(3, 0).0, [0, 102, 0, 102]);
    }

    #[test]
    fn only_the_template_of_a_single_tattoo_is_flat() {
        let xml = |name: &str| {
            let colors = ["R", "G", "B", "A"]
                .map(|c| format!(r#"<value key="Layer1Color{c}" value="0.5,0,0,1"/>"#))
                .concat();
            format!(
                r#"<preset><complate name="{name}" reskey="key:0333406C:00000000:0000000000000001"><value key="Layer1Mask" value="key:00B2D882:00000000:0000000000000002"/>{colors}</complate></preset>"#
            )
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
        };
        let (mask, colors) = pattern(&xml(TEMPLATE)).unwrap();
        assert_eq!((mask.instance, colors[3]), (2, [0.5, 0., 0.]));
        assert!(pattern(&xml("Tattoo")).is_none());
    }

    /// The game ships drawn pictures for most of its tattoos.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_tattoos_look_like_the_pictures_of_the_game() {
        resources::configure_for_tests().unwrap();
        let vfs = resources::player_vfs().unwrap();
        let small = |bytes: &[u8]| {
            let picture = image::load_from_memory(bytes).unwrap().into_rgba8();
            imageops::resize(&picture, 8, 8, imageops::FilterType::Triangle)
        };
        let shipped = vfs
            .iter_type(0x626f_60ce)
            .map(|row| ((row.tgi().instance, row.tgi().group & 0xffff), row))
            .collect::<std::collections::BTreeMap<_, _>>();
        let (mut drawn, mut missing, mut worst) = (0, 0, 0.);
        for row in vfs.iter_type(oh_formats::types::CASP) {
            // Some records of the packages are marks of deletion.
            let Ok(bytes) = vfs.read(&row) else { continue };
            let Ok(part) = oh_formats::casp::parse(&bytes) else {
                continue;
            };
            for preset in &part.presets {
                if pattern(preset.xml_utf16le).is_none() {
                    continue;
                }
                let ours = small(&picture(preset.xml_utf16le, [256; 2]).unwrap());
                drawn += 1;
                let Some(row) = shipped.get(&(row.tgi().instance, preset.marker)) else {
                    missing += 1;
                    continue;
                };
                let theirs = small(&vfs.read(row).unwrap());
                let apart = |(a, b): (&image::Rgba<u8>, &image::Rgba<u8>)| {
                    f32::from(a.0[3].abs_diff(b.0[3])) / 255.
                };
                let apart = ours.pixels().zip(theirs.pixels()).map(apart).sum::<f32>() / 64.;
                worst = f32::max(worst, apart);
            }
        }
        println!("TATTOO drawn {drawn}, missing {missing}, worst {worst}");
        assert!(drawn > missing && missing > 0 && worst < 0.1);
    }
}
