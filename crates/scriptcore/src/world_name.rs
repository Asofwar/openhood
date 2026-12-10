//! Integer world identifiers consumed by the managed GameUtils API.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};

const WORLD_INFO: Tgi = Tgi {
    type_id: 0x296a_6258,
    group: 0,
    instance: 1,
};

fn stored_name(package: &Package) -> Result<Option<i32>> {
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
    let name = i32::from_le_bytes([record[2], record[3], record[4], record[5]]);
    Ok(Some(name))
}

// The shipping executable recognizes these legacy package names when the identifier is absent.
fn legacy_name(stem: &str) -> i32 {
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

#[cfg(native_stubs)]
pub(crate) fn for_save(slot: &crate::save_slot::IndexedSaveSlot) -> Result<i32> {
    let id = match stored_name(slot.active_world())? {
        Some(value) => Some(value),
        None => stored_name(slot.installed_base()?)?,
    };
    match id {
        Some(id) if id != -1 => Ok(id),
        _ => Ok(legacy_name(
            slot.active_world_name()
                .context("missing selected world name")?,
        )),
    }
}

#[cfg(native_stubs)]
pub(crate) fn current() -> i32 {
    crate::save_resource_scope::world_name().unwrap_or_else(|| {
        crate::saved_native_reader::record_unimplemented("GameUtils_GetWorldName");
        -1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    fn read(bytes: &[u8]) -> Result<Option<i32>> {
        let mut writer = PackageWriter::new();
        writer.add(WORLD_INFO, bytes, true)?;
        stored_name(&Package::from_bytes(writer.finish()?)?)
    }

    #[test]
    fn reads_the_world_enum_separately_from_the_world_type() -> Result<()> {
        assert_eq!(
            read(&[1, 0, 0xfe, 0xdc, 0xba, 0x98, 2, 0, 0, 0])?,
            Some(0x98ba_dcfeu32 as i32)
        );
        assert!(read(&[0; 9]).is_err());
        assert!(read(&[2; 10]).is_err());
        assert_eq!(legacy_name("Sunset Valley"), 0x0859_db3c);
        assert_eq!(legacy_name("Sunset Valley Copy"), 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires Aurora Skies in OPENHOOD_USER_DIR"]
    fn installed_aurora_world_reports_its_stored_world_enum() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var("OPENHOOD_USER_DIR")?)
            .join("InstalledWorlds/Aurora Skies.world");
        assert_eq!(stored_name(&Package::open(path)?)?, Some(0x0de0_7c8b));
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
        assert_eq!(stored_name(slot.active_world())?, None);
        assert_eq!(for_save(&slot)?, 0x0de0_7c8b);
        Ok(())
    }
}
