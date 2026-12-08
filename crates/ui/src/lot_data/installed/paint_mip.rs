use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{texture, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;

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
    ensure!(
        key.type_id == types::DDS,
        "expected a terrain color DDS key"
    );
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing terrain color texture {key}"))?;
    let bytes = vfs.read(&entry)?;
    prepare(&bytes, lot_size, output_size, tile_metres, lot_axes)
        .with_context(|| format!("prepare terrain color texture {key}"))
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
    let image = texture::parse(bytes)?;
    // DDSCAPS2_CUBEMAP also marks legacy cubemaps with just one stored face.
    let caps2 = u32::from_le_bytes(bytes[112..116].try_into()?);
    ensure!(
        image.face_count() == 1 && caps2 & 0x200 == 0,
        "expected a 2D terrain color DDS"
    );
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
    let decode = |level: usize| -> Result<PreparedTexture> {
        let (width, height) = mips[level].dimensions();
        Ok(PreparedTexture {
            size: [width, height],
            row_pitch: width.checked_mul(4).context("texture pitch overflow")?,
            layout: PixelLayout::Rgba8,
            data: image.to_rgba8(level)?,
        })
    };
    let base = decode(level)?;
    let blend = if weight > 0.0 {
        Some(MipBlend {
            upper: decode(level + 1)?,
            weight,
        })
    } else {
        None
    };
    Ok(PaintMip { base, blend })
}

#[cfg(test)]
mod tests {
    use super::{prepare, LOCAL_AXES};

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
