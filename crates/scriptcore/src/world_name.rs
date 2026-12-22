//! Integer world identifiers consumed by the managed GameUtils API.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};

const WORLD_INFO: Tgi = Tgi {
    type_id: 0x296a_6258,
    group: 0,
    instance: 1,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WorldIdentity {
    pub(crate) name: i32,
    pub(crate) world_type: i32,
}

impl WorldIdentity {
    pub(crate) const UNDEFINED: Self = Self {
        name: -1,
        world_type: -1,
    };
}

pub(crate) fn stored_identity(package: &Package) -> Result<Option<WorldIdentity>> {
    let mut entries = package
        .entries()
        .iter()
        .filter(|entry| entry.tgi == WORLD_INFO);
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    ensure!(entries.next().is_none(), "duplicate world identity record");
    let bytes = package.read(entry)?;
    let record = bytes
        .first_chunk::<10>()
        .context("truncated world identity record")?;
    ensure!(
        u16::from_le_bytes([record[0], record[1]]) <= 1,
        "unsupported world identity version"
    );
    Ok(Some(WorldIdentity {
        name: i32::from_le_bytes([record[2], record[3], record[4], record[5]]),
        world_type: i32::from_le_bytes([record[6], record[7], record[8], record[9]]),
    }))
}

// The shipping executable recognizes these legacy package names when the identifier is absent.
pub(crate) fn legacy_name(stem: &str) -> i32 {
    [
        ("Sunset Valley", 0x0859_db3c),
        ("Riverview", 0x0859_db43),
        ("Starlight Shores", 0x09b6_10ff),
        ("Moonlight Falls", 0x09b6_1110),
    ]
    .iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(stem))
    .map_or(0, |(_, id)| *id)
}

pub(crate) fn resolve_world_type(name: i32, stored_type: i32) -> i32 {
    if stored_type != -1 {
        return stored_type;
    }
    match name {
        0x0859_db48 | 0x0859_db4c | 0x0859_db50 | 0x0c08_6272 => 1,
        0x09ff_e3d7..=0x09ff_e3d9 => 2,
        _ => 0,
    }
}

#[cfg(native_stubs)]
pub(crate) fn for_save(slot: &crate::save_slot::IndexedSaveSlot) -> Result<WorldIdentity> {
    let stored = match stored_identity(slot.active_world())? {
        Some(identity) => identity,
        None => stored_identity(slot.installed_base()?)?.unwrap_or(WorldIdentity::UNDEFINED),
    };
    let name = if stored.name == -1 {
        legacy_name(
            slot.active_world_name()
                .context("missing selected world name")?,
        )
    } else {
        stored.name
    };
    Ok(WorldIdentity {
        name,
        world_type: resolve_world_type(name, stored.world_type),
    })
}

/// The identity of an installed world without a save. `stem` is its file name.
#[cfg(native_stubs)]
pub(crate) fn for_world(package: &Package, stem: &str) -> Result<WorldIdentity> {
    let name = package_world_name(package, stem)?;
    let stored = stored_identity(package)?.unwrap_or(WorldIdentity::UNDEFINED);
    Ok(WorldIdentity {
        name,
        world_type: resolve_world_type(name, stored.world_type),
    })
}

/// Uses the stored `WorldName` of a `.world` package unless it is absent
/// or set to -1. In that case the legacy file name determines the identifier.
fn package_world_name(package: &Package, stem: &str) -> Result<i32> {
    Ok(match stored_identity(package)? {
        Some(identity) if identity.name != -1 => identity.name,
        _ => legacy_name(stem),
    })
}

/// `GameUtils_IsWorldInstalled` checks for an installed `.world` package
/// with the requested `WorldName`. The original caches both hits and misses
/// per name. A single cached set of all installed names answers both cases.
#[cfg(native_stubs)]
pub(crate) fn is_installed(name: u32) -> i8 {
    static INSTALLED: std::sync::OnceLock<Option<std::collections::BTreeSet<i32>>> =
        std::sync::OnceLock::new();
    let installed = INSTALLED.get_or_init(|| installed_names().ok());
    match installed {
        Some(names) => i8::from(names.contains(&(name as i32))),
        None => {
            crate::saved_native_reader::record_unimplemented("GameUtils_IsWorldInstalled");
            0
        }
    }
}

#[cfg(native_stubs)]
fn installed_names() -> Result<std::collections::BTreeSet<i32>> {
    use std::path::PathBuf;
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_GAME_DIR")?;
    let root = PathBuf::from(root).canonicalize()?;
    let user = std::env::var_os("OPENHOOD_USER_DIR")
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(path).canonicalize())
        .transpose()?;
    let user_worlds = user.as_ref().map(|path| path.join("InstalledWorlds"));
    let install = oh_vfs::GameInstall::discover_with_user_content(&root, user.as_deref())?;
    let mut names = std::collections::BTreeSet::new();
    for path in install.sources().iter().map(|source| source.path()) {
        let world = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("world"));
        let located = path.starts_with(&root)
            || user_worlds
                .as_ref()
                .is_some_and(|dir| path.starts_with(dir));
        if !world || !located {
            continue;
        }
        names.extend(installed_world_name(path));
    }
    Ok(names)
}

/// Read one installed `.world`. A package that cannot be opened or parsed
/// is skipped with a warning, so one damaged file does not hide the others.
#[cfg(any(native_stubs, test))]
fn installed_world_name(path: &std::path::Path) -> Option<i32> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let name = Package::open(path)
        .map_err(anyhow::Error::from)
        .and_then(|package| package_world_name(&package, stem));
    match name {
        Ok(name) => Some(name),
        Err(error) => {
            eprintln!("skipping installed world {}: {error:#}", path.display());
            None
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn current() -> i32 {
    crate::save_resource_scope::world_identity().map_or_else(
        || {
            crate::saved_native_reader::record_unimplemented("GameUtils_GetWorldName");
            -1
        },
        |world| world.name,
    )
}

#[cfg(native_stubs)]
pub(crate) fn current_type() -> i32 {
    crate::save_resource_scope::world_identity().map_or_else(
        || {
            crate::saved_native_reader::record_unimplemented("GameUtils_GetWorldType");
            -1
        },
        |world| world.world_type,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    fn read(bytes: &[u8]) -> Result<Option<WorldIdentity>> {
        let mut writer = PackageWriter::new();
        writer.add(WORLD_INFO, bytes, true)?;
        stored_identity(&Package::from_bytes(writer.finish()?)?)
    }

    #[test]
    fn reads_the_world_enum_separately_from_the_world_type() -> Result<()> {
        assert_eq!(
            read(&[1, 0, 0xfe, 0xdc, 0xba, 0x98, 2, 0, 0, 0])?,
            Some(WorldIdentity {
                name: 0x98ba_dcfeu32 as i32,
                world_type: 2,
            })
        );
        assert!(read(&[0; 9]).is_err());
        assert!(read(&[2; 10]).is_err());
        assert_eq!(legacy_name("Sunset Valley"), 0x0859_db3c);
        assert_eq!(legacy_name("Sunset Valley Copy"), 0);
        Ok(())
    }

    #[test]
    fn an_installed_world_is_named_by_its_record_then_its_file() -> Result<()> {
        let package = |bytes: &[u8]| -> Result<Package> {
            let mut writer = PackageWriter::new();
            writer.add(WORLD_INFO, bytes, true)?;
            Ok(Package::from_bytes(writer.finish()?)?)
        };
        let stored = package(&[1, 0, 0x8b, 0x7c, 0xe0, 0x0d, 0, 0, 0, 0])?;
        assert_eq!(package_world_name(&stored, "Aurora Skies")?, 0x0de0_7c8b);
        let unnamed = package(&[1, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0])?;
        assert_eq!(package_world_name(&unnamed, "Riverview")?, 0x0859_db43);
        assert_eq!(package_world_name(&unnamed, "My Town")?, 0);
        let empty = Package::from_bytes(PackageWriter::new().finish()?)?;
        assert_eq!(package_world_name(&empty, "Sunset Valley")?, 0x0859_db3c);
        Ok(())
    }

    #[test]
    fn a_damaged_installed_world_is_skipped_without_hiding_the_others() -> Result<()> {
        /// Removes the directory even when the test returns early.
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let cleanup =
            TempDir(std::env::temp_dir().join(format!("oh-world-name-{}", std::process::id())));
        let dir = cleanup.0.clone();
        std::fs::create_dir_all(&dir)?;
        let damaged = dir.join("Damaged.world");
        std::fs::write(&damaged, b"not a package")?;
        let mut writer = PackageWriter::new();
        writer.add(
            WORLD_INFO,
            &[1, 0, 0x8b, 0x7c, 0xe0, 0x0d, 0, 0, 0, 0],
            true,
        )?;
        let valid = dir.join("Aurora Skies.world");
        std::fs::write(&valid, writer.finish()?)?;
        let names = [installed_world_name(&damaged), installed_world_name(&valid)];
        assert_eq!(names, [None, Some(0x0de0_7c8b)]);
        Ok(())
    }

    #[test]
    fn world_type_uses_saved_value_then_original_world_name_fallback() {
        assert_eq!(resolve_world_type(0x0859_db48, 3), 3);
        for world_name in [0x0859_db48, 0x0859_db4c, 0x0859_db50, 0x0c08_6272] {
            assert_eq!(resolve_world_type(world_name, -1), 1);
        }
        for world_name in [0x09ff_e3d7, 0x09ff_e3d8, 0x09ff_e3d9] {
            assert_eq!(resolve_world_type(world_name, -1), 2);
        }
        for world_name in [0, 0x09ff_e3d6, 0x09ff_e3da, 0x0de0_7c8b] {
            assert_eq!(resolve_world_type(world_name, -1), 0);
        }
    }

    #[test]
    #[ignore = "requires Aurora Skies in OPENHOOD_USER_DIR"]
    fn installed_aurora_world_reports_its_stored_world_enum() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var("OPENHOOD_USER_DIR")?)
            .join("InstalledWorlds/Aurora Skies.world");
        let identity = stored_identity(&Package::open(path)?)?.context("missing world identity")?;
        assert_eq!(identity.name, 0x0de0_7c8b);
        assert_eq!(resolve_world_type(identity.name, identity.world_type), 0);
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_BOOT_SAVE with the Aurora Skies P01 slot and its installed world"]
    fn saved_aurora_inherits_the_identifier_from_its_matching_world() -> Result<()> {
        let path = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing OPENHOOD_BOOT_SAVE")?,
        );
        let slot = crate::save_slot::IndexedSaveSlot::open(&path)?;
        assert_eq!(stored_identity(slot.active_world())?, None);
        assert_eq!(
            for_save(&slot)?,
            WorldIdentity {
                name: 0x0de0_7c8b,
                world_type: 0,
            }
        );
        Ok(())
    }
}
