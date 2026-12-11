use anyhow::{ensure, Result};
use glam::{Vec2, Vec3};
use oh_render::{
    preview::{PixelLayout, PreparedTexture},
    terrain::PaintLayer,
};

use super::{
    paint_mip::MipBlend,
    world_ground::{linear_to_srgb, sample_paint, srgb_to_linear},
};

pub(in crate::lot_data) const TILE_METRES: f32 = 8.;

/// Composes the installed lot's local paint on the already projected terrain.
///
/// The mip blend slice is either empty or follows the same order as the layers.
pub(crate) fn compose(
    layers: &[PaintLayer<'_>],
    blends: &[Option<&MipBlend>],
    lot_size: [u32; 2],
    base: &PreparedTexture,
) -> Result<PreparedTexture> {
    ensure!(
        lot_size.into_iter().all(|side| (1..=1024).contains(&side)),
        "invalid lot paint dimensions"
    );
    validate_rgba(base)?;
    ensure!(
        blends.is_empty() || blends.len() == layers.len(),
        "invalid lot paint mip blend count"
    );
    for blend in blends.iter().flatten() {
        validate_rgba(&blend.upper)?;
    }
    let mask_size = lot_size.map(|side| 4 * side + 1);
    for layer in layers {
        ensure!(
            layer.size == mask_size
                && layer.coverage.len() == (mask_size[0] * mask_size[1]) as usize,
            "invalid installed lot paint mask"
        );
        validate_rgba(layer.image)?;
    }

    let linear = std::array::from_fn(|i| srgb_to_linear(i as u8));
    let [width, depth] = base.size.map(|side| side as usize);
    let mut data = base.data.clone();
    let local_step = Vec2::from_array([
        lot_size[0] as f32 / width as f32,
        lot_size[1] as f32 / depth as f32,
    ]);
    let (pixels, _) = data.as_chunks_mut::<4>();
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let local = (Vec2::new((index % width) as f32, (index / width) as f32) + Vec2::splat(0.5))
            * local_step;
        let uv = local / TILE_METRES;
        let mask_position = local * 4. - Vec2::splat(0.5);
        let mut color = Vec3::new(
            linear[pixel[0] as usize],
            linear[pixel[1] as usize],
            linear[pixel[2] as usize],
        );
        for (group, pass) in layers.chunks(4).enumerate() {
            let mut weight_sum = 0.;
            let mut rgb_sum = Vec3::ZERO;
            for (index, layer) in pass.iter().enumerate() {
                let weight = sample_weight(layer, mask_position);
                if weight > 0. {
                    let blend = blends.get(group * 4 + index).copied().flatten();
                    rgb_sum += sample_paint(layer.image, blend, uv, &linear).truncate() * weight;
                    weight_sum += weight;
                }
            }
            color = (rgb_sum + color * (1. - weight_sum.min(1.))).min(Vec3::ONE);
        }
        pixel[..3].copy_from_slice(&color.to_array().map(linear_to_srgb));
    }
    Ok(PreparedTexture {
        size: base.size,
        row_pitch: base.row_pitch,
        layout: PixelLayout::Rgba8,
        data,
    })
}

fn validate_rgba(texture: &PreparedTexture) -> Result<()> {
    let [width, depth] = texture.size;
    ensure!(
        texture.layout == PixelLayout::Rgba8
            && (1..=i32::MAX as u32).contains(&width)
            && (1..=i32::MAX as u32).contains(&depth)
            && width.checked_mul(4) == Some(texture.row_pitch)
            && (texture.row_pitch as usize).checked_mul(depth as usize) == Some(texture.data.len()),
        "invalid RGBA texture for lot paint"
    );
    Ok(())
}

fn sample_weight(layer: &PaintLayer<'_>, position: Vec2) -> f32 {
    let [width, depth] = layer.size.map(|side| side as usize);
    let p = position.clamp(
        Vec2::ZERO,
        Vec2::new((width - 1) as f32, (depth - 1) as f32),
    );
    let x = p.x as usize;
    let z = p.y as usize;
    let next_x = (x + 1).min(width - 1);
    let next_z = (z + 1).min(depth - 1);
    let at = |x, z| f32::from(layer.coverage[z * width + x]);
    let dx = p.x - x as f32;
    let dz = p.y - z as f32;
    let top = at(x, z) * (1. - dx) + at(next_x, z) * dx;
    let bottom = at(x, next_z) * (1. - dx) + at(next_x, next_z) * dx;
    (top * (1. - dz) + bottom * dz) / 255.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(size: [u32; 2], data: Vec<u8>) -> PreparedTexture {
        PreparedTexture {
            size,
            row_pitch: size[0] * 4,
            layout: PixelLayout::Rgba8,
            data,
        }
    }

    #[test]
    fn paint_repeats_every_eight_metres_and_ignores_dds_alpha() -> Result<()> {
        let base = rgba([4, 1], [0, 0, 0, 211].repeat(4));
        let paint = rgba([2, 1], vec![255, 0, 0, 0, 0, 255, 0, 17]);
        let layer = PaintLayer {
            image: &paint,
            coverage: &[255; 65 * 5],
            size: [65, 5],
        };
        let result = compose(&[layer], &[], [16, 1], &base)?;
        assert_eq!(
            result.data,
            [255, 0, 0, 211, 0, 255, 0, 211, 255, 0, 0, 211, 0, 255, 0, 211]
        );
        Ok(())
    }

    #[test]
    fn paint_mixes_rgb_between_authored_mips_and_preserves_base_alpha() -> Result<()> {
        let base = rgba([1, 1], vec![0, 0, 0, 211]);
        let black = rgba([2, 2], [0, 0, 0, 255].repeat(4));
        let layer = PaintLayer {
            image: &black,
            coverage: &[255; 25],
            size: [5, 5],
        };
        let blend = MipBlend {
            upper: rgba([1, 1], vec![255, 255, 255, 0]),
            weight: 0.5,
        };
        assert_eq!(
            compose(&[layer], &[Some(&blend)], [1, 1], &base)?.data,
            [188, 188, 188, 211],
        );
        Ok(())
    }

    #[test]
    fn paint_uses_linear_weights_in_groups_of_four() -> Result<()> {
        let base = rgba([1, 1], vec![0, 0, 255, 255]);
        let red = rgba([1, 1], vec![255, 0, 0, 0]);
        let green = rgba([1, 1], vec![0, 255, 0, 0]);
        let layers = [
            PaintLayer {
                image: &red,
                coverage: &[128; 25],
                size: [5, 5],
            },
            PaintLayer {
                image: &green,
                coverage: &[64; 25],
                size: [5, 5],
            },
        ];
        assert_eq!(
            compose(&layers, &[], [1, 1], &base)?.data,
            [
                linear_to_srgb(128. / 255.),
                linear_to_srgb(64. / 255.),
                linear_to_srgb(63. / 255.),
                255
            ]
        );
        let layers = [0, 1, 2, 3, 4].map(|index| PaintLayer {
            image: if index < 4 { &red } else { &green },
            coverage: &[128; 25],
            size: [5, 5],
        });
        assert_eq!(
            compose(&layers, &[], [1, 1], &base)?.data,
            [
                linear_to_srgb(127. / 255.),
                linear_to_srgb(128. / 255.),
                0,
                255
            ]
        );
        Ok(())
    }

    #[test]
    fn paint_samples_masks_half_a_texel_behind_grid_coordinates() -> Result<()> {
        let base = rgba([1, 1], vec![0, 0, 0, 255]);
        let white = rgba([1, 1], vec![255; 4]);
        let mut coverage = [0; 25];
        coverage[2 * 5 + 1] = 255;
        let layers = [PaintLayer {
            image: &white,
            coverage: &coverage,
            size: [5, 5],
        }];
        let pixel = linear_to_srgb(0.25);
        assert_eq!(
            compose(&layers, &[], [1, 1], &base)?.data,
            [pixel, pixel, pixel, 255]
        );
        assert!(compose(&layers, &[], [2, 1], &base).is_err());
        assert!(compose(&layers, &[None, None], [1, 1], &base).is_err());
        Ok(())
    }
}
