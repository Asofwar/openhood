use std::borrow::Cow;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{texture, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;

use super::world_ground::{linear_to_srgb, srgb_to_linear};

const LOCAL_AXES: [[f32; 2]; 2] = [[1.0, 0.0], [0.0, 1.0]];

/// Authored mip levels needed to sample a terrain color texture.
#[derive(Debug)]
pub(in crate::lot_data) struct PaintMip {
    pub base: PreparedTexture,
    pub blend: Option<MipBlend>,
}

/// The coarser authored mip and its trilinear weight.
#[derive(Debug)]
pub(in crate::lot_data) struct MipBlend {
    pub(super) upper: PreparedTexture,
    pub(super) weight: f32,
}

/// Decodes the DDS levels needed for the lot's fixed local bake footprint.
pub(in crate::lot_data) fn read(
    vfs: &Vfs,
    key: Tgi,
    lot_size: [u32; 2],
    output_size: [u32; 2],
    tile_metres: f32,
) -> Result<PaintMip> {
    read_world(vfs, key, lot_size, output_size, tile_metres, LOCAL_AXES)
}

/// Decodes the DDS levels for a lot whose sampling axes are in world space.
pub(super) fn read_world(
    vfs: &Vfs,
    key: Tgi,
    lot_size: [u32; 2],
    output_size: [u32; 2],
    tile_metres: f32,
    lot_axes: [[f32; 2]; 2],
) -> Result<PaintMip> {
    let bytes = read_dds(vfs, key)?;
    prepare(&bytes, lot_size, output_size, tile_metres, lot_axes)
        .with_context(|| format!("prepare terrain color texture {key}"))
}

/// Decodes every authored 2D mip as tightly packed sRGB RGBA8, largest first.
pub(in crate::lot_data) fn read_chain(
    vfs: &Vfs,
    key: Tgi,
    budget: usize,
) -> Result<Vec<PreparedTexture>> {
    let bytes = read_dds(vfs, key)?;
    prepare_chain(&bytes, budget).with_context(|| format!("prepare terrain color texture {key}"))
}

fn read_dds(vfs: &Vfs, key: Tgi) -> Result<Cow<'_, [u8]>> {
    ensure!(
        key.type_id == types::DDS,
        "expected a terrain color DDS key"
    );
    let entry = vfs
        .find(&key)
        .with_context(|| format!("missing terrain color texture {key}"))?;
    vfs.read(&entry)
}

fn prepare(
    bytes: &[u8],
    lot_size: [u32; 2],
    output_size: [u32; 2],
    tile_metres: f32,
    lot_axes: [[f32; 2]; 2],
) -> Result<PaintMip> {
    ensure!(
        !lot_size.contains(&0)
            && !output_size.contains(&0)
            && tile_metres.is_finite()
            && tile_metres > 0.
            && lot_axes.iter().flatten().all(|axis| axis.is_finite()),
        "invalid terrain color sampling footprint"
    );
    let image = parse_2d(bytes)?;
    let mips = image.mips();
    let (width, height) = mips[0].dimensions();
    let footprint = |axis: usize| {
        // Lot axes are unit vectors, so heading cannot change the texel density
        // of square textures. Keeping this exact also preserves integral LODs.
        let texels_per_tile = if width == height {
            f64::from(width)
        } else {
            let [u, v] = lot_axes[axis].map(f64::from);
            (u * f64::from(width)).hypot(v * f64::from(height))
        };
        texels_per_tile * f64::from(lot_size[axis])
            / (f64::from(tile_metres) * f64::from(output_size[axis]))
    };
    let lod = footprint(0)
        .max(footprint(1))
        .log2()
        .clamp(0.0, (mips.len() - 1) as f64);
    let level = lod.floor() as usize;
    let weight = (lod - level as f64) as f32;
    let base = decode(&image, level)?;
    let blend = if weight > 0.0 {
        Some(MipBlend {
            upper: decode(&image, level + 1)?,
            weight,
        })
    } else {
        None
    };
    Ok(PaintMip { base, blend })
}

pub(super) fn prepare_chain(bytes: &[u8], budget: usize) -> Result<Vec<PreparedTexture>> {
    let image = parse_2d(bytes)?;
    let size = image.mips().iter().try_fold(0usize, |total, level| {
        let (width, height) = level.dimensions();
        (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .and_then(|level| total.checked_add(level))
            .context("terrain color mip chain size overflow")
    })?;
    ensure!(size <= budget, "terrain color mip chain exceeds budget");
    (0..image.mips().len())
        .map(|level| decode(&image, level))
        .collect()
}

/// Bytes of the levels of one image.
pub(in crate::lot_data) fn bytes(chain: &[PreparedTexture]) -> usize {
    chain.iter().map(|level| level.data.len()).sum()
}

/// Gives color images one size and every level down to one texel, as a texture
/// array needs them. The worlds mix sizes from 16 to 2048 texels and some
/// images end early, while the game binds each image on its own.
///
/// All take the largest size that leaves half of the `budget` to the rest. An
/// authored level stays as it is. A level above the largest authored one looks
/// like that one magnified, and a level that the image lacks is averaged.
pub(in crate::lot_data) fn match_sizes(
    chains: &mut [Vec<PreparedTexture>],
    budget: usize,
) -> Result<()> {
    let mut side = 0;
    for level in chains.iter().flatten() {
        let [width, height] = level.size;
        ensure!(
            level.layout == PixelLayout::Rgba8 && level.row_pitch == width * 4,
            "terrain color image is not packed RGBA"
        );
        side = side.max(width.max(height));
    }
    let size = |chain: &Vec<PreparedTexture>| chain.first().map(|level| level.size);
    let Some(first) = chains.first().map(size) else {
        return Ok(());
    };
    let whole = |chain: &Vec<PreparedTexture>| {
        size(chain) == first && chain.len() == side.ilog2() as usize + 1
    };
    if side > 0 && chains.iter().all(whole) {
        return Ok(());
    }
    ensure!(
        (chains.iter()).all(|chain| {
            chain
                .first()
                .is_some_and(|top| top.size[0] == top.size[1] && top.size[0].is_power_of_two())
        }),
        "terrain color images of different shapes need square powers of two"
    );
    let total = |side: u32| {
        let levels = (0..=side.ilog2()).map(|level| ((side >> level) as usize).pow(2) * 4);
        levels.sum::<usize>() * chains.len()
    };
    while side > 1 && total(side) > budget / 2 {
        side /= 2;
    }
    ensure!(
        total(side) <= budget,
        "terrain color images exceed the budget"
    );
    let colors = Colors::new();
    for chain in chains {
        while let Some(last) = chain.last().filter(|last| last.size[0] > 1) {
            chain.push(colors.halve(last));
        }
        while chain[0].size[0] > side {
            chain.remove(0);
        }
        while chain[0].size[0] < side {
            chain.insert(0, colors.double(&chain[0]));
        }
    }
    Ok(())
}

/// Filters sRGB images in linear light, as the card does.
struct Colors {
    linear: [f32; 256],
    encoded: Vec<u8>,
}

impl Colors {
    fn new() -> Self {
        Self {
            linear: std::array::from_fn(|byte| srgb_to_linear(byte as u8)),
            encoded: (0..=1 << 14)
                .map(|step| linear_to_srgb(step as f32 / (1 << 14) as f32))
                .collect(),
        }
    }

    fn halve(&self, image: &PreparedTexture) -> PreparedTexture {
        let taps = [(0, 0.5), (1, 0.5)];
        self.resize(image, image.size[0] / 2, |texel| {
            taps.map(|(offset, weight)| (texel * 2 + offset, weight))
        })
    }

    fn double(&self, image: &PreparedTexture) -> PreparedTexture {
        let side = image.size[0];
        // The image repeats, so its last texel lies before the first one.
        self.resize(image, side * 2, |texel| {
            let next = if texel % 2 == 0 { side - 1 } else { 1 };
            [(texel / 2, 0.75), ((texel / 2 + next) % side, 0.25)]
        })
    }

    /// Weighs two texels of `image` along each axis for a texel of the result.
    fn resize(
        &self,
        image: &PreparedTexture,
        side: u32,
        taps: impl Fn(u32) -> [(u32, f32); 2],
    ) -> PreparedTexture {
        let mut data = Vec::with_capacity((side * side * 4) as usize);
        for y in 0..side {
            let rows = taps(y);
            for x in 0..side {
                let mut sum = [0.; 4];
                for (column, across) in taps(x) {
                    for (row, down) in rows {
                        let start = ((row * image.size[0] + column) * 4) as usize;
                        let texel = &image.data[start..start + 4];
                        for (channel, (sum, &byte)) in sum.iter_mut().zip(texel).enumerate() {
                            let value = if channel < 3 {
                                self.linear[usize::from(byte)]
                            } else {
                                f32::from(byte)
                            };
                            *sum += value * across * down;
                        }
                    }
                }
                let color = |value: f32| self.encoded[(value * (1 << 14) as f32).round() as usize];
                let [r, g, b, a] = sum;
                data.extend([color(r), color(g), color(b), a.round() as u8]);
            }
        }
        PreparedTexture {
            size: [side; 2],
            row_pitch: side * 4,
            layout: PixelLayout::Rgba8,
            data,
        }
    }
}

fn parse_2d(bytes: &[u8]) -> Result<texture::Texture<'_>> {
    let image = texture::parse(bytes)?;
    // DDSCAPS2_CUBEMAP also marks legacy cubemaps with just one stored face.
    let caps2 = u32::from_le_bytes(bytes[112..116].try_into()?);
    ensure!(
        image.face_count() == 1 && caps2 & 0x200 == 0,
        "expected a 2D terrain color DDS"
    );
    Ok(image)
}

fn decode(image: &texture::Texture<'_>, level: usize) -> Result<PreparedTexture> {
    let (width, height) = image.mips()[level].dimensions();
    Ok(PreparedTexture {
        size: [width, height],
        row_pitch: width.checked_mul(4).context("texture pitch overflow")?,
        layout: PixelLayout::Rgba8,
        data: image.to_rgba8(level)?,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        match_sizes, prepare, prepare_chain, srgb_to_linear, PixelLayout, PreparedTexture,
        LOCAL_AXES,
    };

    /// Bilinear sample of a repeating image in linear light.
    fn sample(image: &PreparedTexture, [u, v]: [f32; 2]) -> [f32; 4] {
        let side = image.size[0] as i32;
        let [x, y] = [u, v].map(|at| at * side as f32 - 0.5);
        std::array::from_fn(|channel| {
            let texel = |x: i32, y: i32| {
                let start = (y.rem_euclid(side) * side + x.rem_euclid(side)) as usize * 4;
                let byte = image.data[start + channel];
                if channel < 3 {
                    srgb_to_linear(byte)
                } else {
                    f32::from(byte) / 255.
                }
            };
            let (left, top) = (x.floor(), y.floor());
            let row = |y: i32| {
                let next = x - left;
                texel(left as i32, y) * (1. - next) + texel(left as i32 + 1, y) * next
            };
            row(top as i32) * (1. - (y - top)) + row(top as i32 + 1) * (y - top)
        })
    }

    /// Moonlight Falls mixes 512 and 1024 texels, Starlight Shores has an image
    /// of four levels, and Sims University one of 16 texels.
    #[test]
    fn images_of_any_size_share_an_array_and_keep_their_look() {
        let image = |side: u32| PreparedTexture {
            size: [side; 2],
            row_pitch: side * 4,
            layout: PixelLayout::Rgba8,
            data: (0..side * side)
                .flat_map(|at| [at * 37, at * 91 + 40, at * 5 + 200, at * 53].map(|v| v as u8))
                .collect(),
        };
        let chain = |side: u32, levels: u32| -> Vec<_> {
            (0..levels).map(|level| image(side >> level)).collect()
        };
        let authored = [chain(16, 5), chain(4, 3), chain(16, 2)];
        let shapes = |chains: &[Vec<PreparedTexture>]| -> Vec<Vec<u32>> {
            let sides = |chain: &Vec<PreparedTexture>| chain.iter().map(|l| l.size[0]).collect();
            chains.iter().map(sides).collect()
        };
        let mut chains = authored.clone();
        match_sizes(&mut chains, 1 << 20).unwrap();
        assert_eq!(shapes(&chains), vec![vec![16, 8, 4, 2, 1]; 3]);
        // What the images have stays, at the footprint it was made for.
        for (level, given) in authored[0].iter().enumerate() {
            assert_eq!(chains[0][level].data, given.data);
        }
        for (level, given) in authored[1].iter().enumerate() {
            assert_eq!(chains[1][level + 2].data, given.data);
        }
        for (level, given) in authored[2].iter().enumerate() {
            assert_eq!(chains[2][level].data, given.data);
        }
        // The new upper level is the small image magnified. Between its texels
        // the card draws straight lines, at them it meets the small image.
        for texel in [[0, 0], [3, 7], [7, 2]] {
            let at = texel.map(|texel| (texel as f32 + 0.5) / 8.);
            let (new, old) = (sample(&chains[1][1], at), sample(&authored[1][0], at));
            for (new, old) in new.iter().zip(old) {
                assert!((new - old).abs() < 0.006, "{new} instead of {old}");
            }
        }
        // Without room for the largest size every image gives up the same levels.
        let mut chains = authored.clone();
        let half: usize = [8usize, 4, 2, 1]
            .iter()
            .map(|side| side * side * 4 * 3)
            .sum();
        match_sizes(&mut chains, half * 2).unwrap();
        assert_eq!(shapes(&chains), vec![vec![8, 4, 2, 1]; 3]);
        assert_eq!(chains[0][0].data, authored[0][1].data);
        assert!(match_sizes(&mut authored.clone(), 4).is_err());
        // Whole images of one size are left alone, whatever the budget.
        let mut chains = vec![chain(16, 5); 2];
        match_sizes(&mut chains, 0).unwrap();
        assert_eq!(shapes(&chains), vec![vec![16, 8, 4, 2, 1]; 2]);
        // Their shape does not matter then, but nothing else fits beside them.
        let wide: Vec<_> = [[4, 2], [2, 1], [1, 1]]
            .map(|[width, height]| PreparedTexture {
                size: [width, height],
                row_pitch: width * 4,
                layout: PixelLayout::Rgba8,
                data: vec![7; (width * height * 4) as usize],
            })
            .into();
        let mut chains = vec![wide.clone(), wide.clone()];
        match_sizes(&mut chains, 0).unwrap();
        assert_eq!(shapes(&chains), vec![vec![4, 2, 1]; 2]);
        assert!(match_sizes(&mut [wide, chain(4, 3)], 1 << 20).is_err());
    }

    fn distinct_mips() -> Vec<u8> {
        let mut bytes = vec![0; 128];
        bytes[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124u32),
            (8, 0x1007),
            (12, 4),
            (16, 8),
            (28, 3),
            (76, 32),
            (80, 65),
            (88, 32),
            (92, 0xff),
            (96, 0xff00),
            (100, 0xff0000),
            (104, 0xff000000),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes.extend([255, 0, 0, 255].repeat(32));
        bytes.extend([0, 255, 0, 127].repeat(8));
        bytes.extend([0, 0, 255, 63].repeat(2));
        bytes
    }

    #[test]
    fn retains_all_authored_mips_and_alpha_within_budget() {
        let dds = distinct_mips();
        let expected = [
            ([8, 4], 32, [255u8, 0, 0, 255], 32),
            ([4, 2], 16, [0, 255, 0, 127], 8),
            ([2, 1], 8, [0, 0, 255, 63], 2),
        ];
        let budget = 168;
        let chain = prepare_chain(&dds, budget).unwrap();
        assert_eq!(chain.len(), expected.len());
        for (mip, (size, pitch, pixel, count)) in chain.iter().zip(expected) {
            assert_eq!(mip.size, size);
            assert_eq!(mip.row_pitch, pitch);
            assert!(matches!(mip.layout, PixelLayout::Rgba8));
            assert_eq!(mip.data, pixel.repeat(count));
        }
        let error = prepare_chain(&dds, budget - 1).unwrap_err();
        assert!(error.to_string().contains("budget"));
    }

    #[test]
    fn selects_an_authored_mip_by_the_larger_axis_footprint() {
        let dds = distinct_mips();
        let mip = prepare(&dds, [8, 8], [8, 2], 8., LOCAL_AXES).unwrap();
        assert_eq!(mip.base.size, [4, 2]);
        assert_eq!(mip.base.row_pitch, 16);
        assert_eq!(mip.base.data, [0, 255, 0, 127].repeat(8));
        assert!(mip.blend.is_none());

        let finer_bake = prepare(&dds, [8, 8], [32, 32], 8., LOCAL_AXES).unwrap();
        assert_eq!(finer_bake.base.size, [8, 4]);
        assert!(finer_bake.blend.is_none());
    }

    #[test]
    fn brackets_fractional_footprints_and_clamps_to_the_authored_chain() {
        let dds = distinct_mips();
        let paint = prepare(&dds, [16, 8], [5, 8], 8., LOCAL_AXES).unwrap();
        assert_eq!(paint.base.size, [4, 2]);
        let blend = paint.blend.unwrap();
        assert!((blend.weight - (3.2_f32.log2() - 1.0)).abs() < 1e-6);
        assert_eq!(blend.upper.size, [2, 1]);
        assert_eq!(blend.upper.data, [0, 0, 255, 63].repeat(2));

        let coarse_bake = prepare(&dds, [64, 64], [1, 1], 8., LOCAL_AXES).unwrap();
        assert_eq!(coarse_bake.base.data, blend.upper.data);
        assert!(coarse_bake.blend.is_none());
    }

    #[test]
    fn rotated_world_axes_use_the_texture_dimensions_along_each_bake_step() {
        let dds = distinct_mips();
        let rotated = [[0.0, -1.0], [1.0, 0.0]];
        let paint = prepare(&dds, [8, 8], [8, 2], 8., rotated).unwrap();
        assert_eq!(paint.base.size, [2, 1]);
        assert!(paint.blend.is_none());
    }

    #[test]
    fn rejects_invalid_bake_parameters_and_cube_maps() {
        let dds = distinct_mips();
        assert!(prepare(&dds, [0, 8], [8, 8], 8., LOCAL_AXES).is_err());
        assert!(prepare(&dds, [8, 8], [8, 0], 8., LOCAL_AXES).is_err());
        assert!(prepare(&dds, [8, 8], [8, 8], f32::NAN, LOCAL_AXES).is_err());

        let mut cubemap = dds[..128].to_vec();
        cubemap[112..116].copy_from_slice(&0xfe00u32.to_le_bytes());
        cubemap.extend(dds[128..].repeat(6));
        assert!(prepare(&cubemap, [8, 8], [8, 8], 8., LOCAL_AXES).is_err());
    }
}
