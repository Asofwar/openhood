use anyhow::{ensure, Context, Result};

use super::fabric::{byte, sample, size};
use crate::preview::{PixelLayout, PreparedTexture};

/// One coat layer's decoded mask, channel colors and optional placement.
pub struct PeltLayer<'a> {
    pub mask: &'a PreparedTexture,
    pub colors: [Option<[f32; 3]>; 4],
    pub opacity: f32,
    pub marking: Option<Marking<'a>>,
}

/// Placement of one movable marking, with atlas-space edge coverage.
pub struct Marking<'a> {
    pub border: &'a PreparedTexture,
    pub center: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
}

/// Evaluates coat layers in the supplied order at the base mask resolution.
pub fn paint_pelt(layers: &[PeltLayer<'_>]) -> Result<PreparedTexture> {
    let base = layers.first().context("empty coat recipe")?.mask;
    let [width, height] = size(base)?;
    for layer in layers {
        size(layer.mask)?;
        ensure!((0. ..=1.).contains(&layer.opacity), "invalid coat opacity");
        if let Some(marking) = &layer.marking {
            size(marking.border)?;
            ensure!(
                marking.center.iter().all(|v| v.is_finite())
                    && marking.scale.iter().all(|v| v.is_finite() && *v > 0.)
                    && marking.rotation.is_finite(),
                "invalid coat marking placement"
            );
        }
    }
    let sin_cos: Vec<_> = layers
        .iter()
        .map(|layer| {
            layer
                .marking
                .as_ref()
                .map(|marking| marking.rotation.sin_cos())
        })
        .collect();
    let mut data = Vec::with_capacity(base.data.len());
    for y in 0..height {
        for x in 0..width {
            let uv = pixel_center(x, y, [width, height]);
            let mut color = [0.; 3];
            for (layer, rotation) in layers.iter().zip(&sin_cos) {
                let mut local = uv;
                let mut edge = 1.;
                if let (Some(marking), Some((sin, cos))) = (&layer.marking, rotation) {
                    let x = (uv[0] - marking.center[0]) / marking.scale[0];
                    let y = (uv[1] - marking.center[1]) / marking.scale[1];
                    if x.abs() > 0.5 || y.abs() > 0.5 {
                        continue;
                    }
                    local = [0.5 + cos * x + sin * y, 0.5 - sin * x + cos * y];
                    edge = sample(marking.border, uv, false)[0];
                }
                let mask = sample(layer.mask, local, false);
                let mut painted = color;
                for (channel, paint) in layer.colors.iter().zip(mask) {
                    if let Some(channel) = channel {
                        blend(&mut painted, *channel, paint * layer.opacity);
                    }
                }
                blend(&mut color, painted, edge);
            }
            data.extend(color.map(byte));
            data.push(255);
        }
    }
    Ok(PreparedTexture {
        size: base.size,
        row_pitch: base.row_pitch,
        layout: PixelLayout::Rgba8,
        data,
    })
}

/// Applies AnimalBody's alpha overlay and masked double multiplication.
pub fn apply_animal_body(
    coat: &PreparedTexture,
    multiplier: &PreparedTexture,
    overlay: Option<&PreparedTexture>,
) -> Result<PreparedTexture> {
    size(coat)?;
    let [width, height] = size(multiplier)?;
    if let Some(overlay) = overlay {
        size(overlay)?;
    }
    let mut data = Vec::with_capacity(multiplier.data.len());
    for y in 0..height {
        for x in 0..width {
            let uv = pixel_center(x, y, [width, height]);
            let [r, g, b, _] = sample(coat, uv, false);
            let mut color = [r, g, b];
            if let Some(overlay) = overlay {
                let [r, g, b, alpha] = sample(overlay, uv, false);
                blend(&mut color, [r, g, b], alpha);
            }
            let index = 4 * (y * width + x);
            let detail = &multiplier.data[index..index + 4];
            if detail[3] > 127 {
                for (value, channel) in color.iter_mut().zip(detail) {
                    *value *= 2. * f32::from(*channel) / 255.;
                }
            }
            data.extend(color.map(byte));
            data.push(255);
        }
    }
    Ok(PreparedTexture {
        size: multiplier.size,
        row_pitch: multiplier.row_pitch,
        layout: PixelLayout::Rgba8,
        data,
    })
}

/// Tints hair, then applies its diffuse detail and alpha coverage.
pub fn apply_hair(
    diffuse: &PreparedTexture,
    control: &PreparedTexture,
    [base, root, highlight, tip]: [[f32; 3]; 4],
) -> Result<PreparedTexture> {
    let [width, height] = size(diffuse)?;
    size(control)?;
    let mut data = diffuse.data.clone();
    for y in 0..height {
        for x in 0..width {
            let index = 4 * (y * width + x);
            let rgba = &mut data[index..index + 4];
            if rgba[3] <= 1 {
                rgba.fill(0);
                continue;
            }
            let weights = sample(control, pixel_center(x, y, [width, height]), false);
            let mut color = base;
            for (color_input, weight) in [root, highlight, tip].into_iter().zip(weights) {
                blend(&mut color, color_input, weight);
            }
            for (byte_value, color) in rgba[..3].iter_mut().zip(color) {
                *byte_value = byte(f32::from(*byte_value) * color / 255.);
            }
        }
    }
    Ok(PreparedTexture {
        size: diffuse.size,
        row_pitch: diffuse.row_pitch,
        layout: PixelLayout::Rgba8,
        data,
    })
}

fn pixel_center(x: usize, y: usize, [width, height]: [usize; 2]) -> [f32; 2] {
    [
        (x as f32 + 0.5) / width as f32,
        (y as f32 + 0.5) / height as f32,
    ]
}

pub(super) fn blend(previous: &mut [f32; 3], next: [f32; 3], alpha: f32) {
    for (previous, next) in previous.iter_mut().zip(next) {
        *previous += alpha * (next - *previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(data: [[u8; 4]; 2]) -> PreparedTexture {
        PreparedTexture {
            size: [2, 1],
            row_pitch: 8,
            layout: PixelLayout::Rgba8,
            data: data.into_iter().flatten().collect(),
        }
    }

    #[test]
    fn coat_marking_combines_opacity_border_and_body_mask() {
        let mask = rgba([[255, 0, 0, 0]; 2]);
        let border = rgba([[128, 0, 0, 0]; 2]);
        let layers = [
            PeltLayer {
                mask: &mask,
                colors: [Some([1., 0., 0.]), None, None, None],
                opacity: 1.,
                marking: None,
            },
            PeltLayer {
                mask: &mask,
                colors: [Some([0., 0., 1.]), None, None, None],
                opacity: 0.5,
                marking: Some(Marking {
                    border: &border,
                    center: [0.75, 0.5],
                    scale: [0.5, 1.],
                    rotation: 0.,
                }),
            },
        ];
        let coat = paint_pelt(&layers).unwrap();
        assert_eq!(coat.data, [255, 0, 0, 255, 191, 0, 64, 255]);
        let multiplier = rgba([[0, 0, 0, 127], [128, 0, 0, 128]]);
        let overlay = rgba([[0, 255, 0, 128], [0, 0, 0, 0]]);
        let body = apply_animal_body(&coat, &multiplier, Some(&overlay)).unwrap();
        assert_eq!(body.data, [127, 128, 0, 255, 192, 0, 0, 255]);
    }

    #[test]
    fn animal_hair_uses_control_channels_in_order_and_preserves_diffuse_alpha() {
        let diffuse = rgba([[128, 64, 32, 255], [255, 255, 255, 0]]);
        let control = rgba([[255, 255, 128, 255], [255, 255, 255, 255]]);
        let colors = [[1., 1., 1.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let result = apply_hair(&diffuse, &control, colors).unwrap();
        assert_eq!(result.data, [0, 32, 16, 255, 0, 0, 0, 0]);
    }
}
