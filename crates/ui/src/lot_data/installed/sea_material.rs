//! Installed clear-noon inputs for the sea surface.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{texture, types};
use oh_render::preview::{PixelLayout, PreparedCube, PreparedTexture};
use oh_vfs::Vfs;

use super::daylight;
use crate::viewer_data::load_sky_reflection_placeholder;

const WAVE_KEY: Tgi = Tgi {
    type_id: types::DDS,
    group: 0,
    instance: 0xcde7_4891_27c9_f9bb,
};
const SIDE: u32 = 256;
const LEVELS: usize = 9;
const WAVE_BYTES: u64 = 349_524;
const REFLECTION_BYTES: u64 = 6 * WAVE_BYTES;

pub(in crate::lot_data) struct PreparedSeaMaterial {
    /// Authored signed RGBA bytes, stored unchanged for an Rgba8Snorm upload.
    pub waves: Vec<PreparedTexture>,
    pub reflection: PreparedCube,
    pub water_color: [f32; 3],
    pub shore_depth_start: f32,
    pub shore_depth_end: f32,
    pub bytes: u64,
}

/// Loads sea inputs after the caller verifies the installed clear-noon world profile.
pub(in crate::lot_data) fn load(
    root: &Path,
    vfs: &Vfs,
    max_dimension: u32,
    budget: u64,
) -> Result<PreparedSeaMaterial> {
    let bytes = WAVE_BYTES + REFLECTION_BYTES;
    ensure!(
        max_dimension >= SIDE,
        "sea textures exceed the GPU dimension limit"
    );
    ensure!(budget >= bytes, "sea textures exceed the payload budget");

    let path = root.join("GameData/Shared/NonPackaged/Ini/Sea.ini");
    let sea = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let [shore_depth_start, shore_depth_end] =
        shore_depths(&sea).with_context(|| format!("parse {}", path.display()))?;
    let water_color = daylight::clear_noon_water_color(root)?;
    let resource = vfs.get(&WAVE_KEY).context("missing seaWaterSigned DDS")?;
    let raw = vfs.read(&resource).context("read seaWaterSigned DDS")?;
    let waves = wave_mips(&raw).context("parse seaWaterSigned DDS")?;
    // The shared cube loader takes an exclusive byte limit.
    let (reflection, reflection_bytes) =
        load_sky_reflection_placeholder(vfs, SIDE, REFLECTION_BYTES + 1)?;
    ensure!(
        reflection_bytes == REFLECTION_BYTES
            && reflection
                .faces
                .iter()
                .all(|face| face.len() == LEVELS && face[0].size == [SIDE; 2]),
        "expected the authored 256 by 256 sea reflection cube and its nine mips"
    );
    Ok(PreparedSeaMaterial {
        waves,
        reflection,
        water_color,
        shore_depth_start,
        shore_depth_end,
        bytes,
    })
}

fn wave_mips(data: &[u8]) -> Result<Vec<PreparedTexture>> {
    let image = texture::parse(data)?;
    let caps2 = u32::from_le_bytes(data[112..116].try_into()?);
    ensure!(
        image.format() == texture::Format::Q8W8V8U8
            && image.face_count() == 1
            && caps2 & 0x200 == 0
            && image.mips().len() == LEVELS
            && image.mips()[0].dimensions() == (SIDE, SIDE),
        "expected the authored 256 by 256 signed RGBA wave texture and its nine mips"
    );
    image
        .mips()
        .iter()
        .map(|mip| {
            let (width, height) = mip.dimensions();
            let row_pitch = width * 4;
            ensure!(
                mip.row_pitch() == row_pitch as usize
                    && mip.data().len() == (row_pitch * height) as usize,
                "unexpected sea wave mip pitch"
            );
            // The generic RGBA decoder biases signed lanes, so preserve the raw byte order.
            Ok(PreparedTexture {
                size: [width, height],
                row_pitch,
                layout: PixelLayout::Rgba8,
                data: mip.data().to_vec(),
            })
        })
        .collect()
}

fn shore_depths(source: &str) -> Result<[f32; 2]> {
    let mut in_sea = false;
    let mut values = [None, None];
    for raw in source.trim_start_matches('\u{feff}').lines() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|label| label.strip_suffix(']'))
        {
            in_sea = section.trim() == "MiscSeaParams";
        } else if in_sea {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let depth = match key.trim() {
                "ShoreDepthStart" => &mut values[0],
                "ShoreDepthEnd" => &mut values[1],
                _ => continue,
            };
            ensure!(depth.is_none(), "duplicate Sea.ini key {}", key.trim());
            *depth = Some(
                value
                    .trim()
                    .parse::<f32>()
                    .with_context(|| format!("invalid Sea.ini key {}", key.trim()))?,
            );
        }
    }
    let [Some(start), Some(end)] = values else {
        anyhow::bail!("missing Sea.ini shore depth keys");
    };
    ensure!(
        start.is_finite() && end.is_finite() && end >= 0. && start > end,
        "invalid Sea.ini shore depth interval"
    );
    Ok([start, end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_mips_keep_raw_signed_lanes() -> Result<()> {
        let mut bytes = vec![0; 128 + WAVE_BYTES as usize];
        bytes[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124),
            (8, 0x2_1007),
            (12, SIDE),
            (16, SIDE),
            (28, LEVELS as u32),
            (76, 32),
            (80, 0x8_0000),
            (88, 32),
            (92, 0xff),
            (96, 0xff00),
            (100, 0xff0000),
            (104, 0xff000000),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let signed = [0x80, 0xfe, 0, 0x7f];
        bytes[128..132].copy_from_slice(&signed);
        let tail = bytes.len() - 4;
        bytes[tail..].copy_from_slice(&signed);
        let mips = wave_mips(&bytes)?;
        assert_eq!(mips.len(), LEVELS);
        assert_eq!(mips[0].size, [SIDE, SIDE]);
        assert_eq!(mips[0].row_pitch, SIDE * 4);
        assert_eq!(&mips[0].data[..4], &signed);
        assert_eq!(mips[LEVELS - 1].size, [1, 1]);
        assert_eq!(mips[LEVELS - 1].data, signed);
        bytes[80..84].copy_from_slice(&0u32.to_le_bytes());
        assert!(wave_mips(&bytes).is_err());
        Ok(())
    }

    #[test]
    fn reads_only_unambiguous_shore_depths_in_the_sea_section() -> Result<()> {
        let ini = "[Other]\nShoreDepthStart=99\n[MiscSeaParams] \n\
                   ShoreDepthStart = 2.5; comment\nShoreDepthEnd = 0.5;\n\
                   [Another]\nShoreDepthEnd=99";
        assert_eq!(shore_depths(ini)?, [2.5, 0.5]);
        let section = "[MiscSeaParams]\n";
        for keys in [
            "ShoreDepthStart=2",
            "ShoreDepthStart=2\nShoreDepthStart=3\nShoreDepthEnd=0",
            "ShoreDepthStart=NaN\nShoreDepthEnd=0",
            "ShoreDepthStart=0\nShoreDepthEnd=2",
            "ShoreDepthStart=2\nShoreDepthEnd=-1",
        ] {
            assert!(shore_depths(&format!("{section}{keys}")).is_err());
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with installed sea resources"]
    fn installed_sea_material_preserves_authored_waves_and_shore_profile() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = oh_vfs::GameInstall::discover(Path::new(&root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let material = load(Path::new(&root), &vfs, SIDE, 2_446_668)?;
        assert_eq!(material.bytes, 2_446_668);
        assert_eq!(material.water_color, [10. / 255., 25. / 255., 40. / 255.]);
        assert_eq!(
            [material.shore_depth_start, material.shore_depth_end],
            [2., 0.]
        );
        let source = vfs.read(&vfs.get(&WAVE_KEY).context("missing wave resource")?)?;
        let image = texture::parse(&source)?;
        for (level, wave) in material.waves.iter().enumerate() {
            assert_eq!(wave.data.as_slice(), image.mips()[level].data());
        }
        assert!(load(Path::new(&root), &vfs, SIDE, 2_446_667).is_err());
        Ok(())
    }
}
