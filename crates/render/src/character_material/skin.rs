use anyhow::{ensure, Result};

use super::fabric::{byte, sample, size};
use crate::preview::PreparedTexture;

/// Composes the selected TONE shade, detail maps and optional skin overlay.
pub fn prepare_skin_tone(
    ramp: &PreparedTexture,
    light: &PreparedTexture,
    dark: Option<&PreparedTexture>,
    overlay: Option<&PreparedTexture>,
    position: f32,
) -> Result<PreparedTexture> {
    ensure!((0. ..=1.).contains(&position), "invalid skin tone position");
    size(ramp)?;
    let [width, height] = size(light)?;
    for texture in [dark, overlay].into_iter().flatten() {
        size(texture)?;
    }
    let tint = sample(ramp, [1., position], false);
    let mut data = light.data.clone();
    for (index, pixel) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let uv = [
            ((index % width) as f32 + 0.5) / width as f32,
            ((index / width) as f32 + 0.5) / height as f32,
        ];
        let light = pixel.map(|channel| f32::from(channel) / 255.);
        let dark = dark.map_or(light, |texture| sample(texture, uv, false));
        let overlay = overlay.map_or([0.; 4], |texture| sample(texture, uv, false));
        for channel in 0..3 {
            let detail = light[channel] + (dark[channel] - light[channel]) * position;
            let skin = detail * tint[channel];
            pixel[channel] = byte(skin + (overlay[channel] - skin) * overlay[3]);
        }
        pixel[3] = 255;
    }
    Ok(PreparedTexture {
        size: light.size,
        row_pitch: light.row_pitch,
        layout: light.layout,
        data,
    })
}

/// The size of the atlas that the scripts ask for when they dress the Sim of a
/// catalogue picture.
const ATLAS: u32 = 1024;
/// Every other tone of the installation has a detail map of 256 pixels or more.
const PLAIN: u32 = 128;

/// Gives the skin of a plain tone the size of an atlas. The grey tone of the
/// catalogue pictures has a detail map of a few pixels, and hair or a tattoo
/// painted on it would be lost.
pub fn enlarge_plain_skin(skin: PreparedTexture) -> Result<PreparedTexture> {
    let [width, height] = size(&skin)?;
    if width.max(height) >= PLAIN as usize {
        return Ok(skin);
    }
    let place = |n: u32| (n as f32 + 0.5) / ATLAS as f32;
    let mut data = Vec::with_capacity((ATLAS * ATLAS * 4) as usize);
    for y in 0..ATLAS {
        for x in 0..ATLAS {
            data.extend(sample(&skin, [place(x), place(y)], false).map(byte));
        }
    }
    Ok(PreparedTexture {
        size: [ATLAS; 2],
        row_pitch: ATLAS * 4,
        layout: skin.layout,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::PixelLayout;

    fn rgba(size: [u32; 2], data: &[u8]) -> PreparedTexture {
        PreparedTexture {
            size,
            row_pitch: size[0] * 4,
            layout: PixelLayout::Rgba8,
            data: data.to_vec(),
        }
    }

    #[test]
    fn skin_samples_the_right_ramp_edge_then_applies_overlay() {
        let ramp = rgba(
            [2, 2],
            &[
                0, 0, 0, 255, 255, 64, 0, 255, 255, 255, 255, 255, 0, 64, 255, 255,
            ],
        );
        let light = rgba([1, 1], &[200, 160, 100, 255]);
        let dark = rgba([1, 1], &[100, 80, 40, 255]);
        let overlay = rgba([1, 1], &[0, 0, 255, 128]);
        let middle = prepare_skin_tone(&ramp, &light, Some(&dark), Some(&overlay), 0.5).unwrap();
        assert_eq!(middle.data, [37, 15, 145, 255]);
        let low = prepare_skin_tone(&ramp, &light, Some(&dark), None, 0.).unwrap();
        let high = prepare_skin_tone(&ramp, &light, Some(&dark), None, 1.).unwrap();
        assert_eq!(low.data, [200, 40, 0, 255]);
        assert_eq!(high.data, [0, 20, 40, 255]);
    }

    #[test]
    fn a_plain_skin_gets_room_for_hair_and_a_detailed_one_stays() {
        let plain = enlarge_plain_skin(rgba([2, 1], &[90, 90, 90, 255, 30, 30, 30, 255]));
        let plain = plain.unwrap();
        assert_eq!((plain.size, plain.row_pitch), ([1024; 2], 4096));
        assert_eq!(plain.data.len(), 1024 * 1024 * 4);
        assert_eq!(plain.data[..4], [90, 90, 90, 255]);
        assert_eq!(plain.data[4092..4096], [30, 30, 30, 255]);
        let detailed = rgba([512, 1], &[7; 2048]);
        assert_eq!(enlarge_plain_skin(detailed).unwrap().size, [512, 1]);
    }
}
