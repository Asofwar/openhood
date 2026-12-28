//! The settings of a world for its sea and its ponds under a clear sky at noon.
//!
//! A file comes from the package of the world, then from the packages of the
//! game and last from the loose directory, as the original looks it up.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::environment_map::{self, EnvironmentMap, Row};
use oh_vfs::Vfs;

use super::daylight;

const INI: u32 = 0x1f88_6ead;

pub(super) struct WaterSettings {
    pub water_color: [f32; 3],
    /// Horizon away from the sun and towards it.
    pub horizon: [[f32; 3]; 2],
    /// Depths where the sea is opaque and where it starts.
    pub shore: [f32; 2],
    /// Repeats per metre of the two wave layers of a pond along world X and Z.
    pub pond_scales: [f32; 4],
    /// How steep each of these layers is.
    pub pond_slopes: [f32; 2],
}

struct Files<'a> {
    world: Package,
    vfs: &'a Vfs,
    root: &'a Path,
}

/// The lower-case name without the extension, hashed with 64-bit FNV-1.
pub(super) fn instance(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    })
}

impl Files<'_> {
    fn resource(&self, key: Tgi) -> Result<Option<Vec<u8>>> {
        let entries = self.world.entries();
        if let Some(entry) = entries.iter().find(|e| e.tgi == key && e.has_stream()) {
            return Ok(Some(self.world.read(entry)?.into_owned()));
        }
        let Some(entry) = self.vfs.get(&key) else {
            return Ok(None);
        };
        Ok(Some(self.vfs.read(&entry)?.into_owned()))
    }

    fn ini(&self, name: &str) -> Result<Option<String>> {
        let key = Tgi {
            type_id: INI,
            group: 0,
            instance: instance(name),
        };
        let bytes = match self.resource(key)? {
            Some(bytes) => bytes,
            None => {
                let directory = self.root.join("GameData/Shared/NonPackaged/Ini");
                let path = directory.join(format!("{name}.ini"));
                match std::fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(error) => {
                        return Err(error).with_context(|| format!("read {}", path.display()))
                    }
                }
            }
        };
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn needed(&self, name: &str) -> Result<String> {
        self.ini(name)?
            .with_context(|| format!("missing {name}.ini"))
    }
}

/// Reads the settings of an installed world. The world modes of the future and
/// the renamed maps of two store worlds are not told apart.
pub(super) fn load(world: &Path, vfs: &Vfs, root: &Path) -> Result<WaterSettings> {
    let world = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let files = Files { world, vfs, root };
    let map = files.resource(Tgi {
        type_id: environment_map::TYPE,
        group: environment_map::GROUP,
        instance: instance("WorldEnvt_Clear"),
    })?;
    let (water_color, horizon) = match map {
        Some(map) => {
            let map = EnvironmentMap::parse(&map).context("unsupported WorldEnvt_Clear")?;
            let horizon = [Row::HorizonDark, Row::HorizonLight].map(|row| map.noon(row));
            (map.noon(Row::Water), horizon)
        }
        None => (
            daylight::noon_water_color(&files.needed("Sky_ClearSea")?)
                .context("parse Sky_ClearSea.ini")?,
            daylight::noon_horizon_sides(&files.needed("Sky_ClearSky")?)
                .context("parse Sky_ClearSky.ini")?,
        ),
    };
    let sea = files.needed("Sea")?;
    let number = |key| section_number(&sea, "MiscSeaParams", key);
    let shore = [number("ShoreDepthStart")?, number("ShoreDepthEnd")?];
    let [Some(start), Some(end)] = shore else {
        anyhow::bail!("missing Sea.ini shore depth keys");
    };
    ensure!(
        end >= 0. && start > end,
        "invalid Sea.ini shore depth interval"
    );
    let pond = files.ini("Pond")?.unwrap_or_default();
    let (pond_scales, pond_slopes) = pond_waves(&pond).context("parse Pond.ini")?;
    Ok(WaterSettings {
        water_color,
        horizon,
        shore: [start, end],
        pond_scales,
        pond_slopes,
    })
}

/// The original has a value of its own for each key that the file lacks.
fn pond_waves(source: &str) -> Result<([f32; 4], [f32; 2])> {
    let number = |key, default| -> Result<f32> {
        Ok(section_number(source, "LiquidPondParams", key)?.unwrap_or(default))
    };
    let scales = [
        number("Level1ScaleU", 0.1)?,
        number("Level1ScaleV", 0.2)?,
        number("Level2ScaleU", 0.3)?,
        number("Level2ScaleV", 0.4)?,
    ];
    let slopes = [
        number("Level1NormalScale", 1.)?,
        number("Level2NormalScale", 1.)?,
    ];
    Ok((scales, slopes))
}

fn section_number(source: &str, section: &str, key: &str) -> Result<Option<f32>> {
    let mut inside = false;
    let mut found = None;
    for raw in source.trim_start_matches('\u{feff}').lines() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if let Some(name) = (line.strip_prefix('[')).and_then(|line| line.strip_suffix(']')) {
            inside = name.trim().eq_ignore_ascii_case(section);
            continue;
        }
        let Some((name, value)) = line.split_once('=').filter(|_| inside) else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(key) {
            ensure!(found.is_none(), "duplicate key {key}");
            let value = (value.trim().parse::<f32>().ok()).filter(|value| value.is_finite());
            found = Some(value.with_context(|| format!("invalid key {key}"))?);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_comes_from_its_own_section() -> Result<()> {
        let ini = "[Other]\nShoreDepthStart=99\n[MiscSeaParams] \n\
                   ShoreDepthStart = 2.5; comment\nShoreDepthEnd = 0.5;\n\
                   [Another]\nShoreDepthEnd=99";
        let number = |ini: &str, key| section_number(ini, "MiscSeaParams", key);
        assert_eq!(number(ini, "ShoreDepthStart")?, Some(2.5));
        assert_eq!(number(ini, "ShoreDepthEnd")?, Some(0.5));
        assert_eq!(number(ini, "WaterDepthFactor")?, None);
        for value in ["NaN", "deep", "1\nShoreDepthEnd=2"] {
            let ini = format!("[MiscSeaParams]\nShoreDepthEnd={value}");
            assert!(number(&ini, "ShoreDepthEnd").is_err(), "{value}");
        }
        Ok(())
    }

    #[test]
    fn a_pond_without_settings_has_the_waves_of_the_original() -> Result<()> {
        assert_eq!(pond_waves("")?, ([0.1, 0.2, 0.3, 0.4], [1.; 2]));
        let ini = "[LiquidPondParams]\nLevel2ScaleV=0.07\nLevel1NormalScale=0.12\n\
                   [FrozenPondParams]\nLevel1NormalScale=0.05";
        assert_eq!(pond_waves(ini)?, ([0.1, 0.2, 0.3, 0.07], [0.12, 1.]));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed worlds"]
    fn every_installed_world_has_settings_for_its_water() -> Result<()> {
        let (root, sources, worlds) = super::super::installed_worlds()?;
        let vfs = Vfs::new(sources)?;
        let mut count = 0;
        for path in worlds {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let settings = load(&path, &vfs, &root).with_context(|| name.clone())?;
            assert_eq!(settings.shore, [2., 0.], "{name}");
            assert_eq!(settings.pond_scales, [0.1, 0.1, 0.07, 0.07], "{name}");
            assert_eq!(settings.pond_slopes, [0.12, 0.15], "{name}");
            let byte = |color: [f32; 3]| color.map(|value| (value * 255.).round());
            match name.as_str() {
                // The base game keeps its colors in loose files.
                "Sunset Valley" => {
                    assert_eq!(byte(settings.water_color), [10., 25., 40.]);
                    assert_eq!(settings.horizon[0], settings.horizon[1]);
                }
                "IslaParadiso" => {
                    assert_eq!(settings.water_color, [7., 51., 74.].map(|v| v / 255. * 1.5));
                }
                _ => {}
            }
            eprintln!("{name}: {:?} {:?}", settings.water_color, settings.horizon);
            count += 1;
        }
        assert!(count > 1);
        Ok(())
    }
}
