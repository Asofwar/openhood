use anyhow::{ensure, Result};

use super::{
    fabric::{byte, paint_rows, sample, size},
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
    size(mask)?;
    paint_face(base, overlay, opacity, |original, detail, coverage, uv| {
        let mut paint = *original;
        for (color, weight) in colors.into_iter().zip(sample(mask, uv, false)) {
            if let Some(color) = color {
                blend(&mut paint, color, weight);
            }
        }
        for (channel, detail) in paint.iter_mut().zip(detail) {
            *channel *= detail;
        }
        blend(original, paint, coverage);
    })
}

/// Applies a tintable skin detail as a multiplicative pass followed by an alpha blend.
pub fn apply_face_tint(
    base: &mut PreparedTexture,
    overlay: &PreparedTexture,
    tint: [f32; 3],
    opacity: f32,
) -> Result<()> {
    paint_face(base, overlay, opacity, |original, detail, coverage, _| {
        for ((channel, tint), detail) in original.iter_mut().zip(tint).zip(detail) {
            *channel *= (1. - coverage + tint).min(1.);
            *channel += coverage * (detail * tint - *channel);
        }
    })
}

/// Draws a straight-alpha detail over the face, preserving atlas coverage.
pub fn apply_face_detail(base: &mut PreparedTexture, overlay: &PreparedTexture) -> Result<()> {
    paint_face(base, overlay, 1., |original, detail, coverage, _| {
        blend(original, detail, coverage);
    })
}

fn paint_face(
    base: &mut PreparedTexture,
    overlay: &PreparedTexture,
    opacity: f32,
    paint: impl Fn(&mut [f32; 3], [f32; 3], f32, [f32; 2]) + Sync,
) -> Result<()> {
    let [width, height] = size(base)?;
    size(overlay)?;
    ensure!(
        (0. ..=1.).contains(&opacity),
        "invalid face overlay opacity"
    );
    paint_rows(&mut base.data, width, |y, row| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let uv = [
                (x as f32 + 0.5) / width as f32,
                (y as f32 + 0.5) / height as f32,
            ];
            let [red, green, blue, coverage] = sample(overlay, uv, false);
            let alpha = coverage * opacity;
            if alpha == 0. {
                continue;
            }
            let mut color = std::array::from_fn(|channel| f32::from(pixel[channel]) / 255.);
            paint(&mut color, [red, green, blue], alpha, uv);
            for (channel, value) in pixel.iter_mut().zip(color) {
                *channel = byte(value);
            }
        }
    });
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

    #[test]
    fn face_tint_multiplies_then_blends_and_keeps_alpha() {
        let mut base = pair([200, 160, 120, 77, 12, 34, 56, 88]);
        let detail = pair([0, 255, 0, 255, 255, 255, 255, 0]);
        apply_face_tint(&mut base, &detail, [0.25, 0.5, 1.], 0.5).unwrap();
        assert_eq!(base.data, [75, 144, 60, 77, 12, 34, 56, 88]);
    }
}
