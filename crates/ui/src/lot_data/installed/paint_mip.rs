use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{texture, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;

/// Decodes the authored DDS level closest to the terrain bake's sampling footprint.
pub(in crate::lot_data) fn read(
    vfs: &Vfs,
    key: Tgi,
    lot_size: [u32; 2],
    output_size: [u32; 2],
    tile_metres: f32,
) -> Result<PreparedTexture> {
    ensure!(
        key.type_id == types::DDS,
        "expected a terrain color DDS key"
    );
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing terrain color texture {key}"))?;
    let bytes = vfs.read(&entry)?;
    prepare(&bytes, lot_size, output_size, tile_metres)
        .with_context(|| format!("prepare terrain color texture {key}"))
}

fn prepare(
    bytes: &[u8],
    lot_size: [u32; 2],
    output_size: [u32; 2],
    tile_metres: f32,
) -> Result<PreparedTexture> {
    ensure!(
        !lot_size.contains(&0)
            && !output_size.contains(&0)
            && tile_metres.is_finite()
            && tile_metres > 0.,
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
    let footprint = |texels, metres, pixels| {
        f64::from(texels) * f64::from(metres) / (f64::from(tile_metres) * f64::from(pixels))
    };
    let texels_per_pixel = footprint(width, lot_size[0], output_size[0]).max(footprint(
        height,
        lot_size[1],
        output_size[1],
    ));
    // At an integer LOD this matches the level used by trilinear sampling. The fixed
    // bake approximates fractional LODs with the nearest authored level.
    let level = texels_per_pixel
        .log2()
        .round()
        .clamp(0., (mips.len() - 1) as f64) as usize;
    let (width, height) = mips[level].dimensions();
    Ok(PreparedTexture {
        size: [width, height],
        row_pitch: width.checked_mul(4).context("texture pitch overflow")?,
        layout: PixelLayout::Rgba8,
        data: image.to_rgba8(level)?,
    })
}

#[cfg(test)]
mod tests {
    use super::prepare;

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
        let mip = prepare(&dds, [8, 8], [8, 2], 8.).unwrap();
        assert_eq!(mip.size, [4, 2]);
        assert_eq!(mip.row_pitch, 16);
        assert_eq!(mip.data, [0, 255, 0, 127].repeat(8));

        let finer_bake = prepare(&dds, [8, 8], [32, 32], 8.).unwrap();
        assert_eq!(finer_bake.size, [8, 4]);
    }

    #[test]
    fn rounds_fractional_footprints_and_clamps_to_the_authored_chain() {
        let dds = distinct_mips();
        let nearest = prepare(&dds, [16, 8], [5, 8], 8.).unwrap();
        assert_eq!(nearest.size, [2, 1]);
        assert_eq!(nearest.data, [0, 0, 255, 63].repeat(2));

        let coarse_bake = prepare(&dds, [64, 64], [1, 1], 8.).unwrap();
        assert_eq!(coarse_bake.data, nearest.data);
    }

    #[test]
    fn rejects_invalid_bake_parameters_and_cube_maps() {
        let dds = distinct_mips();
        assert!(prepare(&dds, [0, 8], [8, 8], 8.).is_err());
        assert!(prepare(&dds, [8, 8], [8, 0], 8.).is_err());
        assert!(prepare(&dds, [8, 8], [8, 8], f32::NAN).is_err());

        let mut cubemap = dds[..128].to_vec();
        cubemap[112..116].copy_from_slice(&0xfe00u32.to_le_bytes());
        cubemap.extend(dds[128..].repeat(6));
        assert!(prepare(&cubemap, [8, 8], [8, 8], 8.).is_err());
    }
}
