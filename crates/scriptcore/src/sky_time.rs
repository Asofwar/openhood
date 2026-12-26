//! World clock settings copied from the saved world's installed sky configuration.

use anyhow::{ensure, Context, Result};

#[cfg(native_stubs)]
use oh_dbpf::Tgi;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SkyTimes {
    pub(crate) sunrise: f32,
    pub(crate) sunset: f32,
}

impl SkyTimes {
    pub(crate) const UNLOADED: Self = Self {
        sunrise: 6.0,
        sunset: 6.0,
    };
}

#[cfg(native_stubs)]
const KEY: Tgi = Tgi {
    type_id: 0x1f88_6ead,
    group: 0,
    instance: 0x5e20_253a_f53e_517f,
};

#[cfg(native_stubs)]
pub(crate) fn for_save(slot: &crate::save_slot::IndexedSaveSlot) -> Result<SkyTimes> {
    ensure!(
        !slot
            .active_world()
            .entries()
            .iter()
            .any(|entry| entry.tgi == KEY),
        "active save overrides the installed SkyCommon.ini"
    );
    for_world(slot.installed_base()?, shared)
}

/// The sky of an installed world, played from a save or new. Some worlds have no
/// `SkyCommon.ini` of their own and use the one all worlds share.
#[cfg(native_stubs)]
pub(crate) fn for_world(
    package: &oh_dbpf::Package,
    shared: impl FnOnce() -> Option<Vec<u8>>,
) -> Result<SkyTimes> {
    let mut entries = package.entries().iter().filter(|entry| entry.tgi == KEY);
    if let Some(entry) = entries.next() {
        ensure!(entries.next().is_none(), "duplicate SkyCommon.ini");
        return parse(&package.read(entry)?);
    }
    let bytes = shared().context("no SkyCommon.ini in the world or the settings of the game")?;
    parse(&bytes)
}

/// The `SkyCommon.ini` that all worlds share, a loose file of the game. No
/// package holds a shared one: a copy in a package belongs to one world.
#[cfg(native_stubs)]
pub(crate) fn shared() -> Option<Vec<u8>> {
    crate::resources::game_file("GameData/Shared/NonPackaged/Ini/SkyCommon.ini")
}

fn parse(bytes: &[u8]) -> Result<SkyTimes> {
    let text = std::str::from_utf8(bytes).context("SkyCommon.ini must be UTF-8")?;
    let mut misc_sky = false;
    let mut sunrise = None;
    let mut sunset = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|name| name.strip_suffix(']'))
        {
            misc_sky = section.trim().eq_ignore_ascii_case("MiscSkyParams");
        } else if misc_sky {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let output = if name.eq_ignore_ascii_case("SunriseTime") {
                &mut sunrise
            } else if name.eq_ignore_ascii_case("SunsetTime") {
                &mut sunset
            } else {
                continue;
            };
            ensure!(output.is_none(), "duplicate {name} in SkyCommon.ini");
            let time = value
                .trim()
                .parse::<f32>()
                .with_context(|| format!("invalid {name} in SkyCommon.ini"))?;
            ensure!(time.is_finite(), "non-finite {name} in SkyCommon.ini");
            *output = Some(time);
        }
    }
    Ok(SkyTimes {
        sunrise: sunrise.unwrap_or(6.0),
        sunset: sunset.unwrap_or(18.0),
    })
}

#[cfg(native_stubs)]
pub(crate) fn sunrise() -> f32 {
    crate::save_resource_scope::sky_times().map_or_else(
        || {
            crate::saved_native_reader::record_unimplemented("World_GetSunriseTime");
            0.0
        },
        |times| times.sunrise,
    )
}

#[cfg(native_stubs)]
pub(crate) fn sunset() -> f32 {
    crate::save_resource_scope::sky_times().map_or_else(
        || {
            crate::saved_native_reader::record_unimplemented("World_GetSunsetTime");
            0.0
        },
        |times| times.sunset,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_decimal_clock_hours_from_the_sky_section() -> Result<()> {
        let times = parse(b"[other]\r\nSunriseTime=10\r\n[MiscSkyParams] \r\nSunriseTime=6.0\r\nSunsetTime=18.1 ; decimal hours\r\n")?;
        assert_eq!(
            times,
            SkyTimes {
                sunrise: 6.0,
                sunset: 18.1
            }
        );
        assert_eq!(
            parse(b"[MiscSkyParams]\nSunsetTime=19\n")?,
            SkyTimes {
                sunrise: 6.0,
                sunset: 19.0
            }
        );
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_or_invalid_values() {
        assert!(parse(b"[MiscSkyParams]\nSunsetTime=12\nSunsetTime=13\n").is_err());
        assert!(parse(b"[MiscSkyParams]\nSunriseTime=NaN\n").is_err());
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires the P01 Aurora Skies save and installed world"]
    fn p01_uses_its_installed_world_sky_tuning() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
        assert_eq!(
            for_save(&slot)?,
            SkyTimes {
                sunrise: 6.0,
                sunset: 18.1
            }
        );
        Ok(())
    }

    /// Sunset Valley has no sky of its own, so a save of it takes the shared one.
    #[cfg(native_stubs)]
    #[test]
    fn a_world_without_its_own_sky_takes_the_shared_one() -> Result<()> {
        let empty = oh_dbpf::Package::from_bytes(oh_dbpf::PackageWriter::new().finish()?)?;
        let shared = || Some(b"[MiscSkyParams]\nSunriseTime=6.0\nSunsetTime=18.0\n".to_vec());
        let times = for_world(&empty, shared)?;
        assert_eq!((times.sunrise, times.sunset), (6.0, 18.0));
        assert!(for_world(&empty, || None).is_err());
        Ok(())
    }

    /// Other worlds of the installation bring their own `SkyCommon.ini`. The
    /// first of them once answered for Sunset Valley.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn the_shared_sky_is_not_the_sky_of_another_world() -> Result<()> {
        crate::resources::configure_for_tests()?;
        let of_a_world = crate::resources::find_installed_resource(KEY)?;
        let of_a_world = of_a_world.context("no installed world has its own sky")?;
        let shared = shared().context("no shared sky")?;
        ensure!(*of_a_world != *shared, "the two files are the same");
        assert_eq!(
            parse(&shared)?,
            SkyTimes {
                sunrise: 6.0,
                sunset: 18.0
            }
        );
        Ok(())
    }
}
