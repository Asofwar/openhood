use anyhow::{ensure, Context, Result};

use crate::preview::{PixelLayout, PreparedTexture};

use super::hsv::HsvVolume;

/// A color program evaluated on a repeating fabric texture.
#[derive(Clone, Copy)]
pub struct Fabric<'a> {
    pub base: [f32; 3],
    pub mask: Option<&'a PreparedTexture>,
    pub layers: &'a [(usize, FabricColor<'a>)],
    pub tiling: [f32; 2],
}

#[derive(Clone, Copy)]
pub enum FabricColor<'a> {
    Solid([f32; 3]),
    Hsv {
        image: &'a PreparedTexture,
        shift: [f32; 3],
    },
}

struct PreparedFabric<'a> {
    base: [f32; 3],
    mask: Option<&'a PreparedTexture>,
    tiling: [f32; 2],
    layers: Vec<(usize, PreparedColor<'a>)>,
}

enum PreparedColor<'a> {
    Solid([f32; 3]),
    Hsv(&'a PreparedTexture, HsvVolume),
}

/// Prepares the straight-alpha fabric layer described by a clothing recipe.
pub fn prepare_fabric(
    mask: &PreparedTexture,
    multiplier: &PreparedTexture,
    overlay: Option<&PreparedTexture>,
    stencils: &[PreparedTexture],
    fabrics: [Option<Fabric<'_>>; 4],
) -> Result<PreparedTexture> {
    size(mask)?;
    let [width, height] = size(multiplier)?;
    if let Some(overlay) = overlay {
        size(overlay)?;
    }
    for stencil in stencils {
        size(stencil)?;
    }
    let mut prepared = [None, None, None, None];
    for (target, fabric) in prepared.iter_mut().zip(fabrics) {
        *target = fabric.map(PreparedFabric::new).transpose()?;
    }
    let mut data = multiplier.data.clone();
    paint_rows(&mut data, width, |y, row| {
        for (x, rgba) in row.iter_mut().enumerate() {
            let uv = [
                (x as f32 + 0.5) / width as f32,
                (y as f32 + 0.5) / height as f32,
            ];
            let coverage = sample(mask, uv, false);
            let overlay = overlay.map_or([0.; 4], |texture| sample(texture, uv, false));
            let mut color = [1.; 3];
            for (fabric, alpha) in prepared.iter().zip(coverage) {
                if let Some(fabric) = fabric.as_ref().filter(|_| alpha != 0.) {
                    for (value, channel) in color.iter_mut().zip(fabric.color(uv)) {
                        *value += alpha * (channel - *value);
                    }
                }
            }
            for i in 0..3 {
                color[i] += overlay[3] * (overlay[i] - color[i]);
                color[i] = (2. * color[i] * f32::from(rgba[i]) / 255.).clamp(0., 1.);
            }
            for stencil in stencils {
                let [r, g, b, alpha] = sample(stencil, uv, false);
                for (value, channel) in color.iter_mut().zip([r, g, b]) {
                    *value += alpha * (channel - *value);
                }
            }
            rgba[..3].copy_from_slice(&color.map(byte));
            rgba[3] = byte(f32::from(rgba[3]) / 255. + overlay[3] * overlay[3]);
        }
    });
    Ok(PreparedTexture {
        size: multiplier.size,
        row_pitch: multiplier.row_pitch,
        layout: PixelLayout::Rgba8,
        data,
    })
}

/// Draws the hat target over the hair target using source alpha on all four channels.
pub fn apply_hat(hair: &mut PreparedTexture, hat: &PreparedTexture) -> Result<()> {
    let [width, height] = size(hair)?;
    let [hat_width, hat_height] = size(hat)?;
    for (index, pixel) in hair.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let uv = [(index % width) as f32 + 0.5, (index / width) as f32 + 0.5];
        let x = (uv[0] * hat_width as f32 / width as f32) as usize;
        let y = (uv[1] * hat_height as f32 / height as f32) as usize;
        let offset = 4 * (y.min(hat_height - 1) * hat_width + x.min(hat_width - 1));
        let source: [f32; 4] =
            std::array::from_fn(|channel| f32::from(hat.data[offset + channel]) / 255.);
        for (channel, source_channel) in pixel.iter_mut().zip(source) {
            let target = f32::from(*channel) / 255.;
            *channel = byte(target + source[3] * (source_channel - target));
        }
    }
    Ok(())
}

impl<'a> PreparedFabric<'a> {
    fn new(fabric: Fabric<'a>) -> Result<Self> {
        if let Some(mask) = fabric.mask {
            size(mask)?;
        }
        ensure!(
            fabric
                .tiling
                .iter()
                .all(|value| value.is_finite() && *value >= 0.),
            "invalid fabric tiling"
        );
        let mut layers = Vec::with_capacity(fabric.layers.len());
        for &(channel, paint) in fabric.layers {
            ensure!(channel < 4, "invalid fabric channel");
            let paint = match paint {
                FabricColor::Solid(rgb) => PreparedColor::Solid(rgb),
                FabricColor::Hsv { image, shift } => {
                    size(image)?;
                    ensure!(shift.into_iter().all(f32::is_finite), "invalid HSV shift");
                    PreparedColor::Hsv(image, HsvVolume::new(shift))
                }
            };
            layers.push((channel, paint));
        }
        Ok(Self {
            base: fabric.base,
            mask: fabric.mask,
            tiling: fabric.tiling,
            layers,
        })
    }

    fn color(&self, uv: [f32; 2]) -> [f32; 3] {
        let mut color = self.base;
        if let Some(mask) = self.mask {
            let [u, v] = self.tiling;
            let tiled = [uv[0] * u, uv[1] * v];
            let alpha = sample(mask, tiled, true);
            for (channel, paint) in &self.layers {
                let coverage = alpha[*channel];
                if coverage == 0. {
                    continue;
                }
                let paint = match paint {
                    PreparedColor::Solid(rgb) => *rgb,
                    PreparedColor::Hsv(image, volume) => {
                        let [r, g, b, _] = sample(image, tiled, true);
                        volume.sample([r, g, b])
                    }
                };
                for (value, paint) in color.iter_mut().zip(paint) {
                    *value += coverage * (paint - *value);
                }
            }
        }
        color
    }
}

/// Calls `paint` for every row of an RGBA image of `width` pixels. The rows of a
/// large image are shared among threads: a Sim who appears waits for its atlases,
/// and with it the frame and the simulation step.
pub(super) fn paint_rows(
    data: &mut [u8],
    width: usize,
    paint: impl Fn(usize, &mut [[u8; 4]]) + Sync,
) {
    /// Below this many bytes starting the threads costs about what they save.
    const LARGE: usize = 4 * 128 * 128;
    let threads = if data.len() < LARGE {
        1
    } else {
        (std::thread::available_parallelism().map_or(1, usize::from) / 2).clamp(1, 8)
    };
    let pitch = 4 * width;
    let share = (data.len() / pitch).div_ceil(threads);
    let run = |(part, rows): (usize, &mut [u8])| {
        for (y, row) in rows.chunks_exact_mut(pitch).enumerate() {
            paint(part * share + y, row.as_chunks_mut::<4>().0);
        }
    };
    let run = &run;
    std::thread::scope(|scope| {
        let mut parts = data.chunks_mut(share * pitch).enumerate();
        let own = parts.next();
        for part in parts {
            scope.spawn(move || run(part));
        }
        own.map(run);
    });
}

pub(super) fn size(texture: &PreparedTexture) -> Result<[usize; 2]> {
    let [width, height] = texture.size.map(|n| n as usize);
    let pitch = width.checked_mul(4).context("fabric row size overflow")?;
    ensure!(
        texture.layout == PixelLayout::Rgba8
            && width > 0
            && height > 0
            && pitch == texture.row_pitch as usize
            && pitch.checked_mul(height) == Some(texture.data.len()),
        "invalid tightly packed fabric image"
    );
    Ok([width, height])
}

pub(super) fn sample(texture: &PreparedTexture, uv: [f32; 2], repeat: bool) -> [f32; 4] {
    let [width, height] = texture.size.map(|value| value as usize);
    let (x0, x1, u) = samples(uv[0], width, repeat);
    let (y0, y1, v) = samples(uv[1], height, repeat);
    std::array::from_fn(|channel| {
        let pixel = |x, y| f32::from(texture.data[4 * (y * width + x) + channel]);
        let top = pixel(x0, y0) * (1. - u) + pixel(x1, y0) * u;
        let bottom = pixel(x0, y1) * (1. - u) + pixel(x1, y1) * u;
        (top * (1. - v) + bottom * v) / 255.
    })
}

pub(super) fn samples(uv: f32, size: usize, repeat: bool) -> (usize, usize, f32) {
    let position = if repeat {
        uv.rem_euclid(1.) * size as f32 - 0.5
    } else {
        (uv * size as f32 - 0.5).clamp(0., (size - 1) as f32)
    };
    let lower = position.floor();
    let fraction = position - lower;
    if repeat {
        let lower = lower as isize;
        (
            lower.rem_euclid(size as isize) as usize,
            (lower + 1).rem_euclid(size as isize) as usize,
            fraction,
        )
    } else {
        let lower = lower as usize;
        (lower, (lower + 1).min(size - 1), fraction)
    }
}

pub(super) fn byte(value: f32) -> u8 {
    (255. * value.clamp(0., 1.)).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(data: [u8; 4]) -> PreparedTexture {
        PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: data.to_vec(),
        }
    }

    #[test]
    fn solid_fabric_uses_ordered_mask_channels_and_preserves_coverage() {
        let mask = rgba([255, 128, 0, 0]);
        let multiplier = rgba([128, 128, 128, 64]);
        let paint = |base| Fabric {
            base,
            mask: None,
            layers: &[],
            tiling: [1., 1.],
        };
        let colors = [
            Some(paint([1., 0., 0.])),
            Some(paint([0., 0., 1.])),
            None,
            None,
        ];
        let prepared = prepare_fabric(&mask, &multiplier, None, &[], colors).unwrap();
        assert_eq!(prepared.data, [127, 0, 129, 64]);
    }

    #[test]
    fn fabric_tiles_its_own_rgba_mask_inside_the_outer_clothing_mask() {
        let outer = rgba([255, 0, 0, 0]);
        let tile = PreparedTexture {
            size: [2, 1],
            row_pitch: 8,
            layout: PixelLayout::Rgba8,
            data: vec![255, 0, 0, 255, 0, 0, 255, 255],
        };
        let multiplier = PreparedTexture {
            size: [4, 1],
            row_pitch: 16,
            layout: PixelLayout::Rgba8,
            data: [128, 128, 128, 64].repeat(4),
        };
        let fabric = Fabric {
            base: [0.; 3],
            mask: Some(&tile),
            tiling: [2., 1.],
            layers: &[
                (0, FabricColor::Solid([1., 0., 0.])),
                (2, FabricColor::Solid([0., 0., 1.])),
            ],
        };
        let prepared = prepare_fabric(
            &outer,
            &multiplier,
            None,
            &[],
            [Some(fabric), None, None, None],
        )
        .unwrap();
        assert_eq!(prepared.data, [255, 0, 0, 64, 0, 0, 255, 64].repeat(2));
    }

    #[test]
    fn hsv_recolors_source_rgb_before_blending_through_destination_mask() {
        let outer = rgba([255, 0, 0, 0]);
        let inner = rgba([0, 128, 0, 0]);
        let image = rgba([255, 0, 0, 0]);
        let multiplier = rgba([128, 128, 128, 64]);
        let fabric = Fabric {
            base: [0., 0., 1.],
            mask: Some(&inner),
            tiling: [1., 1.],
            layers: &[(
                1,
                FabricColor::Hsv {
                    image: &image,
                    shift: [1. / 3., 0., 0.],
                },
            )],
        };
        let prepared = prepare_fabric(
            &outer,
            &multiplier,
            None,
            &[],
            [Some(fabric), None, None, None],
        )
        .unwrap();
        assert_eq!(prepared.data, [0, 129, 127, 64]);
    }

    #[test]
    fn stencils_blend_in_order_after_multiplier_and_keep_coverage() {
        let outer = rgba([0; 4]);
        let multiplier = rgba([0, 0, 0, 64]);
        let stencils = [rgba([255, 0, 0, 255]), rgba([0, 0, 255, 128])];
        let prepared = prepare_fabric(&outer, &multiplier, None, &stencils, [None; 4]).unwrap();
        assert_eq!(prepared.data, [127, 0, 128, 64]);
    }

    /// The bytes were recorded from the loop that painted on one thread. A row
    /// painted at the place of another one changes the sum.
    #[test]
    fn an_atlas_painted_on_several_threads_keeps_every_byte() {
        let noise = |width: u32, height: u32, mut seed: u32| PreparedTexture {
            size: [width, height],
            row_pitch: 4 * width,
            layout: PixelLayout::Rgba8,
            data: (0..4 * width * height)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect(),
        };
        let sum = |texture: &PreparedTexture| {
            texture.data.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &b| {
                (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
            })
        };
        let (pattern, picture) = (noise(16, 16, 1), noise(32, 8, 2));
        let shift = [0.3, 0.1, -0.2];
        let layers = [
            (0, FabricColor::Solid([0.2, 0.5, 0.9])),
            (
                2,
                FabricColor::Hsv {
                    image: &picture,
                    shift,
                },
            ),
        ];
        let fabric = Fabric {
            base: [0.7, 0.4, 0.1],
            mask: Some(&pattern),
            layers: &layers,
            tiling: [3., 5.],
        };
        let mut atlas = prepare_fabric(
            &noise(64, 64, 3),
            &noise(128, 259, 4),
            Some(&noise(32, 32, 5)),
            &[noise(48, 20, 6)],
            [Some(fabric), None, Some(fabric), None],
        )
        .unwrap();
        assert_eq!(sum(&atlas), 416_343_784_506_757_864);
        crate::character_material::apply_face_tint(
            &mut atlas,
            &noise(64, 32, 7),
            [0.3, 0.6, 0.9],
            0.5,
        )
        .unwrap();
        assert_eq!(sum(&atlas), 10_349_462_353_487_399_935);
    }

    #[test]
    fn hat_blends_both_color_and_alpha_over_hair() {
        let mut hair = rgba([255, 0, 0, 0]);
        apply_hat(&mut hair, &rgba([0, 0, 255, 128])).unwrap();
        assert_eq!(hair.data, [127, 0, 128, 64]);
    }
}
