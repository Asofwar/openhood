//! The pictures of the sun, the moon, the stars and the clouds.
use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::types;
use oh_render::preview::{PreparedCube, PreparedTexture, SkyMaterialSource};
use oh_vfs::Vfs;

use super::{paint_mip::prepare_chain, water_settings::instance};
use crate::viewer_data::load_dds_cube;

/// The moon from the full one on. The pack with the lunar cycle has the others.
const MOONS: [&str; 8] = [
    "moon", "moon2", "moon3", "moon4", "moon5", "moon6", "moon7", "moon8",
];
const STAR_NOISE: &str = "StarNoiseBase";
/// More than any of the pictures takes.
const BUDGET: usize = 16 << 20;

pub(in crate::lot_data) struct Material {
    star_noise: PreparedCube,
    star_field: Vec<PreparedTexture>,
    moons: Vec<Vec<PreparedTexture>>,
    moon_normals: Vec<PreparedTexture>,
    sun_halo: Vec<PreparedTexture>,
    moon_halo: Vec<PreparedTexture>,
    clouds: Vec<PreparedTexture>,
}

impl Material {
    pub fn source(&self) -> SkyMaterialSource<'_> {
        SkyMaterialSource {
            star_noise: &self.star_noise,
            star_field: &self.star_field,
            moons: std::array::from_fn(|phase| {
                let moon = self.moons.get(phase).unwrap_or(&self.moons[0]);
                moon.as_slice()
            }),
            moon_normals: &self.moon_normals,
            sun_halo: &self.sun_halo,
            moon_halo: &self.moon_halo,
            clouds: &self.clouds,
        }
    }
}

pub(in crate::lot_data) fn load(vfs: &Vfs, max_dimension: u32) -> Result<Material> {
    let find = |name: &str| {
        vfs.get(&Tgi {
            type_id: types::DDS,
            group: 0,
            instance: instance(name),
        })
    };
    let picture = |name: &str| {
        let entry = find(name).with_context(|| format!("missing {name} DDS"))?;
        prepare_chain(&vfs.read(&entry)?, BUDGET).with_context(|| format!("read {name} DDS"))
    };
    // Without the pack there is only the full moon and no halo round it.
    let phases = find(MOONS[1]).is_some();
    let (star_noise, _) = load_dds_cube(
        vfs,
        max_dimension,
        BUDGET as u64,
        instance(STAR_NOISE),
        STAR_NOISE,
    )?;
    Ok(Material {
        star_noise,
        star_field: picture("NightSkyStarsFlat")?,
        moons: MOONS[..if phases { 8 } else { 1 }]
            .iter()
            .map(|name| picture(name))
            .collect::<Result<_>>()?,
        moon_normals: picture("moon_norm")?,
        sun_halo: picture("Sky_SunHalo")?,
        moon_halo: picture(if phases {
            "Sky_MoonHalo"
        } else {
            "Sky_SunHalo"
        })?,
        clouds: picture("CloudNoiseBase")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::ensure;

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed sky"]
    fn the_installed_sky_has_its_pictures() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = oh_vfs::GameInstall::discover(std::path::Path::new(&root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let material = load(&vfs, 2048)?;
        let source = material.source();
        let size = |picture: &[PreparedTexture]| picture[0].size;
        println!(
            "stars {:?} {:?}, moons {:?}, normals {:?}, halos {:?} {:?}, clouds {:?}",
            size(&source.star_noise.faces[0]),
            size(source.star_field),
            source.moons.map(size),
            size(source.moon_normals),
            size(source.sun_halo),
            size(source.moon_halo),
            size(source.clouds)
        );
        // The normals of the moon point at the viewer in its middle.
        let normals = &source.moon_normals[0];
        let [width, height] = normals.size;
        let middle = ((height / 2 * width + width / 2) * 4) as usize;
        ensure!(normals.data[middle + 2] > 200, "the moon is flat");
        // Neither the noise of the clouds nor the stars are even.
        for picture in [source.clouds, source.star_field] {
            let reds = picture[0].data.iter().step_by(4);
            let (low, high) = (reds.clone().min(), reds.max());
            ensure!(low < high, "an even picture: {low:?} to {high:?}");
        }
        Ok(())
    }
}
