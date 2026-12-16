//! In-memory manager list updates for live lots. Validation visits the same
//! reachable lists and checks the same IDs as placement loading.

use super::{traverse, Manager, ROOT_LIST};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};

/// Return just the changed stream so it can be published atomically alongside
/// the lot. New lots follow all existing roots, before the independent global
/// layer. An existing lot may instead belong to any nested layer.
pub(crate) fn edit_lot_manager(package: &Package, id: u64, adding: bool) -> Result<(Tgi, Vec<u8>)> {
    ensure!(id != 0 && id != u64::MAX, "invalid lot manager ID");
    let mut parent = None;
    let order = traverse(package, true, |key, rows| {
        if adding && key == ROOT_LIST {
            parent = Some((key, rows.len(), rows.len()));
        } else if !adding {
            if let Some(index) = rows.iter().position(|m| *m == Manager::Lot(id)) {
                parent = Some((key, rows.len(), index));
            }
        }
    })?;
    ensure!(
        !adding || !order.placements.contains(&id),
        "manager already exists"
    );
    let (key, count, row) = parent.context("missing parent of lot manager")?;
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == key)
        .context("missing manager resource")?;
    let mut bytes = package.read(entry)?.into_owned();
    // The reader has validated the complete stream. Its records form an
    // exact suffix even for a named layer or a pre-v2 root with an extra word.
    let wide = u16::from_le_bytes(*bytes.first_chunk().context("missing manager version")?) >= 2;
    let stride = if wide { 12 } else { 8 };
    let start = bytes.len() - count * stride;
    if adding && !wide && id > u64::from(u32::MAX) {
        // New managers use the full GUID. Widen the existing root IDs and
        // keep each kind unchanged. Layers retain their original encoding.
        let mut upgraded = 2u32.to_le_bytes().to_vec();
        upgraded.extend(u32::try_from(count + 1)?.to_le_bytes());
        for record in bytes[start..].chunks_exact(8) {
            upgraded.extend(&record[..4]);
            upgraded.extend(0u32.to_le_bytes());
            upgraded.extend(&record[4..]);
        }
        upgraded.extend(id.to_le_bytes());
        upgraded.extend(1u32.to_le_bytes());
        return Ok((key, upgraded));
    }
    let new_count = if adding {
        bytes.extend(&id.to_le_bytes()[..stride - 4]);
        bytes.extend(1u32.to_le_bytes());
        count + 1
    } else {
        let offset = start + row * stride;
        bytes.drain(offset..offset + stride);
        count - 1
    };
    bytes[start - 4..start].copy_from_slice(&u32::try_from(new_count)?.to_le_bytes());
    Ok((key, bytes))
}

#[cfg(test)]
mod tests {
    use super::super::{read, tests::hierarchy};
    use super::*;
    use oh_dbpf::PackageWriter;

    fn apply(package: &Package, id: u64, adding: bool) -> Result<Package> {
        let (key, data) = edit_lot_manager(package, id, adding)?;
        Ok(package.with_overlay([(key, Some(data))])?)
    }

    #[test]
    fn root_add_and_nested_removal_preserve_manager_order_and_previous_snapshots() -> Result<()> {
        let original = hierarchy(7)?;
        let id = 0xf001_0000_0000_0007;
        let added = apply(&original, id, true)?;
        assert_eq!(read(&added)?.placements, [90, 7, 80, 30, 10, id, 50]);
        assert_eq!(read(&added)?.lot_added, [10, id, 90, 7]);
        let cleared = apply(&added, 7, false)?;
        assert_eq!(read(&cleared)?.placements, [90, 80, 30, 10, id, 50]);
        assert_eq!(read(&apply(&cleared, id, false)?)?.lot_added, [10, 90]);
        assert_eq!(read(&original)?.placements, [90, 7, 80, 30, 10, 50]);
        assert!(apply(&added, id, true).is_err());
        assert!(apply(&added, 80, true).is_err());
        assert!(apply(&added, 80, false).is_err());
        assert!(apply(&cleared, 7, false).is_err());
        Ok(())
    }

    #[test]
    fn narrow_roots_are_widened_only_for_a_large_guid() -> Result<()> {
        let mut writer = PackageWriter::new();
        let list = [1_u32, 0xabcdef, 1, 77, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        writer.add(ROOT_LIST, &list, false)?;
        let base = Package::from_bytes(writer.finish()?)?;
        let small = apply(&base, 99, true)?;
        let restored = apply(&small, 99, false)?;
        assert_eq!(
            restored.read(&restored.entries()[0])?.as_ref(),
            list.as_slice()
        );
        let large = apply(&small, 1 << 40, true)?;
        assert_eq!(read(&large)?.placements, [77, 99, 1 << 40]);
        Ok(())
    }
}
