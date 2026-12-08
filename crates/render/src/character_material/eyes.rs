use anyhow::{ensure, Result};

use super::{
    fabric::{byte, sample, size},
    pelt::blend,
};
use crate::preview::PreparedTexture;

/// Prepares the colorizable face overlay with its original coverage.
pub fn prepare_solid_eye(overlay: &PreparedTexture, color: [f32; 3]) -> Result<PreparedTexture> {
    size(overlay)?;
    let mut data = overlay.data.clone();
    for pixel in data.as_chunks_mut::<4>().0 {
        for (channel, paint) in pixel[..3].iter_mut().zip(color) {
            *channel = byte(2. * f32::from(*channel) * paint / 255.);
        }
    }
    Ok(PreparedTexture {
        size: overlay.size,
        row_pitch: overlay.row_pitch,
        layout: overlay.layout,
        data,
    })
}

/// Paints the pet eye mask onto the existing coat atlas, keeping its original opacity.
pub fn apply_eye_mask(
    base: &mut PreparedTexture,
    overlay: &PreparedTexture,
    mask: &PreparedTexture,
    colors: [Option<[f32; 3]>; 4],
    opacity: f32,
) -> Result<()> {
    let [width, height] = size(base)?;
    size(overlay)?;
    size(mask)?;
    ensure!((0. ..=1.).contains(&opacity), "invalid eye overlay opacity");
    for (index, pixel) in base.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let uv = [
            ((index % width) as f32 + 0.5) / width as f32,
            ((index / width) as f32 + 0.5) / height as f32,
        ];
        let detail = sample(overlay, uv, false);
        let alpha = detail[3] * opacity;
        if alpha == 0. {
            continue;
        }
        let original = std::array::from_fn(|channel| f32::from(pixel[channel]) / 255.);
        let mut paint = original;
        for (color, weight) in colors.into_iter().zip(sample(mask, uv, false)) {
            if let Some(color) = color {
                blend(&mut paint, color, weight);
            }
        }
        for (channel, detail) in paint.iter_mut().zip(detail) {
            *channel *= detail;
        }
        let mut color = original;
        blend(&mut color, paint, alpha);
        for (channel, value) in pixel.iter_mut().zip(color) {
            *channel = byte(value);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::PixelLayout;

    fn pair(pixels: [u8; 8]) -> PreparedTexture {
        PreparedTexture {
            size: [2, 1],
            row_pitch: 8,
            layout: PixelLayout::Rgba8,
            data: pixels.to_vec(),
        }
    }

    #[test]
    fn eye_mask_tints_channels_independently_and_keeps_uncovered_pixels() {
        let mut base = pair([64, 128, 192, 255, 12, 34, 56, 255]);
        let mask = pair([255, 128, 0, 0, 0, 255, 0, 0]);
        let detail = pair([128, 0, 255, 255, 0, 0, 0, 0]);
        let colors = [Some([1., 0., 0.]), Some([0., 0., 1.]), None, None];
        apply_eye_mask(&mut base, &detail, &mask, colors, 0.5).unwrap();
        assert_eq!(base.data, [64, 64, 160, 255, 12, 34, 56, 255]);
    }

    #[test]
    fn solid_eye_multiplies_rgb_without_changing_the_coverage() {
        let overlay = pair([128, 64, 255, 72, 255, 255, 255, 81]);
        let prepared = prepare_solid_eye(&overlay, [0.5, 1., 0.]).unwrap();
        assert_eq!(prepared.data, [128, 128, 0, 72, 255, 255, 0, 81]);
    }
}
