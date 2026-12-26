//! Scripted save-menu operations. Only the save namespace may supply a
//! writable directory. None of the paths from the marshaller are opened.

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::save_metadata::{self, ActiveHousehold, HouseholdMetadata};

const KEY: Tgi = Tgi {
    type_id: save_metadata::RESOURCE_TYPE,
    group: 0,
    instance: 1,
};
const MAX_METADATA: u32 = 1024 * 1024;

fn world_stem(stem: &str) -> &str {
    stem.rsplit_once('_')
        .filter(|(_, id)| {
            id.len() == 10
                && id.get(..2).is_some_and(|v| v.eq_ignore_ascii_case("0x"))
                && id.as_bytes()[2..].iter().all(u8::is_ascii_hexdigit)
        })
        .map_or(stem, |(name, _)| name)
}

fn slot_has_world(slot: &Path, requested: &str) -> Result<bool> {
    ensure!(
        crate::game_strings::valid(&requested.encode_utf16().collect::<Vec<_>>()),
        "invalid world name"
    );
    let requested = Path::new(requested);
    let name = if requested
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("world") || v.eq_ignore_ascii_case("nhd"))
    {
        requested.file_stem()
    } else {
        requested.file_name()
    }
    .and_then(OsStr::to_str)
    .context("empty world")?
    .to_lowercase();
    for entry in fs::read_dir(slot)? {
        let entry = entry?;
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("nhd"))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(OsStr::to_str) {
            if stem.to_lowercase() == name || world_stem(stem).to_lowercase() == name {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A travel history query includes the inactive NHDs, independently of
/// which world was most recently selected by the marker.
pub(crate) fn has_world(world: Option<OsString>, save: Option<OsString>) -> i8 {
    let Some(world) = world.as_deref().and_then(OsStr::to_str) else {
        return 0;
    };
    let Some(save) = save.filter(|s| !s.is_empty()) else {
        return 0;
    };
    let save = if Path::new(&save)
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("sims3"))
    {
        save
    } else {
        let mut full = save;
        full.push(".sims3");
        full
    };
    i8::from(
        crate::save_changes::resolve(&save)
            .is_some_and(|slot| slot_has_world(&slot, world).unwrap_or(false)),
    )
}

/// Build fields for slots without a prior header. The EP content field is
/// specifically the first expansion's assets. The game version belongs to
/// the newest enabled product, which can be different from the engine build.
pub(crate) fn installed_versions() -> [String; 4] {
    use crate::resources::{game_file, installed_product_flags, PRODUCT_PACKS};

    fn property(bytes: Option<&[u8]>, name: &str, separator: char) -> String {
        bytes
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| {
                text.trim_start_matches('\u{feff}')
                    .lines()
                    .find_map(|line| {
                        let (field, value) = line.split_once(separator)?;
                        field
                            .trim()
                            .eq_ignore_ascii_case(name)
                            .then(|| value.trim().to_owned())
                    })
            })
            .unwrap_or_default()
    }
    let enabled = installed_product_flags();
    let base = game_file("Game/Bin/skuversion.txt");
    let first = (enabled & 2 != 0)
        .then(|| game_file("EP1/Game/Bin/skuversion.txt"))
        .flatten();
    let game = PRODUCT_PACKS
        .iter()
        .enumerate()
        .rev()
        .find(|(index, _)| enabled & (1 << (*index + 1)) != 0)
        .map_or_else(
            || property(base.as_deref(), "GameVersion", '='),
            |(_, pack)| {
                let active = game_file(&format!("{pack}/Game/Bin/skuversion.txt"));
                property(active.as_deref(), "GameVersion", '=')
            },
        );
    [
        property(base.as_deref(), "Code", ':'),
        property(base.as_deref(), "Asset", ':'),
        property(first.as_deref(), "Asset", ':'),
        game,
    ]
}

fn rewritten(package: Option<&Package>, info: &HouseholdMetadata, home: &str) -> Result<Vec<u8>> {
    let mut writer = PackageWriter::new();
    let mut replaced = false;
    let mut size = 0u32;
    if let Some(source) = package {
        for entry in source.entries() {
            size = size
                .checked_add(entry.mem_size)
                .context("overflowing metadata")?;
            ensure!(
                size <= MAX_METADATA && entry.file_size <= MAX_METADATA,
                "oversized save metadata"
            );
            let bytes = source.read(entry)?;
            if entry.tgi == KEY {
                ensure!(!replaced, "duplicate save metadata");
                let bytes = save_metadata::update_household_metadata(
                    Some(&bytes),
                    info,
                    home,
                    installed_versions,
                )?;
                ensure!(
                    bytes.len() <= MAX_METADATA as usize,
                    "oversized new metadata"
                );
                writer.add(KEY, &bytes, entry.compressed)?;
                replaced = true;
            } else {
                writer.add(entry.tgi, &bytes, entry.compressed)?;
            }
        }
    }
    if !replaced {
        let bytes = save_metadata::update_household_metadata(None, info, home, installed_versions)?;
        ensure!(
            bytes.len() <= MAX_METADATA as usize,
            "oversized new metadata"
        );
        writer.add(KEY, &bytes, true)?;
    }
    Ok(writer.finish()?)
}

fn write(slot: &Path, mut info: HouseholdMetadata, home: &str) -> Result<()> {
    let file = slot.join("Meta.data");
    let package = match fs::symlink_metadata(&file) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.file_attributes() & 0x400 == 0,
                "unsafe save metadata file"
            );
            Some(Package::open(&file)?)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    if info.world_name.is_empty() {
        if let Some(pkg) = &package {
            if let Some(entry) = pkg.entries().iter().find(|e| e.tgi == KEY) {
                ensure!(
                    entry.mem_size <= MAX_METADATA && entry.file_size <= MAX_METADATA,
                    "oversized save metadata"
                );
                info.world_name =
                    save_metadata::parse_household_metadata(&pkg.read(entry)?)?.world_name;
            }
        }
    }
    let bytes = rewritten(package.as_ref(), &info, home)?;
    drop(package);
    let pending = slot.join(format!("meta-{}.tmp", std::process::id()));
    let mut out = fs::File::create_new(&pending)?;
    let result = (|| -> io::Result<()> {
        out.write_all(&bytes)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&pending, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    Ok(result?)
}

pub(crate) fn set(fields: [Option<OsString>; 4], household_id: u64, lot_id: u64, travel: bool) {
    let [save, household, bio, home] = fields;
    let Some(save) = save.filter(|name| !name.is_empty()) else {
        return;
    };
    let name = if travel {
        OsStr::new("CurrentGame.sims3")
    } else {
        save.as_os_str()
    };
    let file = crate::save_resource_scope::file_name().unwrap_or_default();
    let world = Path::new(&file)
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    let info = HouseholdMetadata {
        world_name: world_stem(world).to_owned(),
        household_name: household.unwrap_or_default().to_string_lossy().into_owned(),
        household_bio: bio.unwrap_or_default().to_string_lossy().into_owned(),
        active_household: ActiveHousehold {
            household_id,
            lot_id,
        },
    };
    let home = home.unwrap_or_default();
    if let Err(e) =
        crate::save_changes::metadata(name, |slot| write(slot, info, &home.to_string_lossy()))
    {
        eprintln!("Cannot publish saved household metadata: {e:#}");
        crate::saved_native_reader::record_unimplemented("UIManager_SetSaveGameMetadataImpl");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travel_lookup_accepts_world_names_without_crossing_directories() -> Result<()> {
        let slot = tempfile::tempdir()?;
        fs::write(slot.path().join("Town.v2_0x1234abcd.nhd"), [])?;
        fs::write(slot.path().join("Other.nhd"), [])?;
        assert!(slot_has_world(slot.path(), "Town.v2.world")?);
        assert!(slot_has_world(slot.path(), "other")?);
        assert!(!slot_has_world(slot.path(), "town")?);
        assert!(slot_has_world(slot.path(), "../other").is_err());
        Ok(())
    }

    #[test]
    fn preserves_unrelated_metadata_and_replaces_bio_and_ids() -> Result<()> {
        let slot = tempfile::tempdir()?;
        let other = Tgi { instance: 7, ..KEY };
        let mut original = PackageWriter::new();
        original.add(other, b"extra", true)?;
        let file = slot.path().join("Meta.data");
        fs::write(&file, original.finish()?)?;
        let mut info = HouseholdMetadata {
            world_name: "X".to_owned(),
            household_name: "Y".to_owned(),
            household_bio: String::new(),
            active_household: ActiveHousehold {
                household_id: 4,
                lot_id: 9,
            },
        };
        write(slot.path(), info.clone(), "Home")?;
        info.household_bio = "🏠".into();
        info.active_household.lot_id = 7;
        write(slot.path(), info.clone(), "Home")?;
        let result = Package::open(&file)?;
        assert_eq!(result.entries().len(), 2);
        assert_eq!(result.read(&result.entries()[0])?.as_ref(), b"extra");
        assert_eq!(
            save_metadata::parse_household_metadata(&result.read(&result.entries()[1])?)?,
            info
        );
        let menu = save_metadata::parse_menu_metadata(&result.read(&result.entries()[1])?)?;
        assert_eq!(menu.home_world, "Home");
        assert_eq!(menu.versions, installed_versions());
        Ok(())
    }
}
