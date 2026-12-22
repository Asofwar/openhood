//! Saved roofs and the catalog products they are built from.

pub(crate) mod outline;

#[cfg(native_stubs)]
use {
    anyhow::{ensure, Result},
    oh_dbpf::{Package, Tgi},
    oh_formats::objd,
    std::borrow::Cow,
};

#[cfg(native_stubs)]
pub(crate) fn saved_resource(package: &Package, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    let mut entries = package.entries().iter().filter(|entry| entry.tgi == key);
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    ensure!(
        entries.next().is_none(),
        "duplicate saved roof resource {key}"
    );
    Ok(Some(package.read(entry)?))
}

#[cfg(native_stubs)]
pub(super) fn read_style(package: &Package, key: Tgi) -> Result<Option<(u32, u32)>> {
    let resource = match saved_resource(package, key)? {
        Some(resource) => resource,
        None => {
            let vfs = crate::resources::player_vfs()?;
            let Some(entry) = vfs.get(&key) else {
                return Ok(None);
            };
            vfs.read(&entry)?
        }
    };
    let style = objd::parse_roof_style(&resource)?;
    Ok(Some((style.kind, style.flags)))
}

#[cfg(all(test, native_stubs))]
mod tests {
    use super::*;
    use oh_formats::{lot, types};

    #[test]
    #[ignore = "requires the installed game, P01 save, and boot scratch"]
    fn p01_aurora_roof_coverage_resolves_saved_edges_and_floor_gaps() -> Result<()> {
        use crate::save_slot::IndexedSaveSlot;
        use anyhow::Context;

        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing P01 save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&save))?;
        let package = slot.active_world();
        let lot_id = 0xae66_0050_4969_0af0;
        let lot_key = slot.active_lot_key(lot_id).context("missing P01 lot key")?;
        let bytes = saved_resource(package, lot_key)?.context("missing P01 lot description")?;
        let lot = lot::parse_description(&bytes)?;
        let roof = saved_resource(
            package,
            Tgi {
                type_id: types::LOT_ROOF,
                group: 0,
                instance: lot_id,
            },
        )?
        .context("missing P01 lot roof")?;
        assert_eq!(roof.len(), 604);
        assert_eq!(lot::parse_roof(&roof)?.pieces.len(), 17);
        let mut roofs = outline::Roofs::read(package, lot_id, lot.dimensions)?;
        let mut check = |point, level| roofs.covers(package, point, level, false);
        assert!(check([14.0, 33.0], 1)?);
        assert!(!check([29.5, 33.0], 1)?);
        assert!(check([14.0, 11.0], 2)?);
        assert!(!check([13.75, 11.0], 2)?);
        assert!(check([18.0, 32.0], 2)?);
        assert!(!check([18.0, 32.0], 3)?);
        assert!(check([29.0, 33.0], 3)?);
        assert!(!check([29.5, 33.0], 3)?);
        assert!(check([40.0, 33.0], 3)?);
        assert!(!check([40.0, 33.0], 4)?);
        Ok(())
    }
}
