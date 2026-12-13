//! One Library entry shared by both ExportBin queries.
//! See docs/scriptcore/ExportBinPackage.md.

use anyhow::{ensure, Result};
use oh_dbpf::Package;

mod household;
mod lot;

#[cfg(test)]
mod tests;

const DOWNLOAD_MARKER: u32 = 0x0679_B9B8;

#[derive(Clone, Debug)]
pub(super) struct PackageInfo {
    pub(super) name: Vec<u16>,
    pub(super) modified_date: u64,
    pub(super) download_type: i32,
    pub(super) lot: Vec<u16>,
    pub(super) household: Vec<u16>,
}

impl PackageInfo {
    /// Append one record. Only the catalog owns delimiters between records.
    pub(super) fn append_to(&self, output: &mut Vec<u16>) {
        output.extend_from_slice(&self.name);
        output.extend(
            format!(
                "\u{1d}{}\u{1d}0x{:016x}\u{19}",
                self.download_type, self.modified_date
            )
            .encode_utf16(),
        );
        output.extend_from_slice(&self.lot);
        output.push(0x19);
        output.extend_from_slice(&self.household);
    }
}

fn download_type(package: &Package, installed_product: Option<u32>) -> i32 {
    // The first marker's group takes precedence over the Library's origin.
    let marker = package
        .entries()
        .iter()
        .find(|e| e.tgi.type_id == DOWNLOAD_MARKER);
    if let Some(entry) = marker {
        if entry.tgi.group & 0x0100_0000 != 0 {
            return 2;
        }
        if entry.tgi.group & 0x0200_0000 != 0 {
            return 3;
        }
    }
    match installed_product {
        None if marker.is_some() => 1,
        None => 4,
        Some(product @ 4..=23) => (product as i32 - 3) * 8,
        Some(_) => 0,
    }
}

pub(super) fn read(
    package: &Package,
    name: Vec<u16>,
    modified_date: u64,
    installed_product: Option<u32>,
) -> Result<PackageInfo> {
    // A successful read admits the package even if its instance is zero,
    // in which case the corresponding output section stays empty.
    let lot = lot::read(package)?;
    let household = household::read(package)?;
    ensure!(
        lot.is_some() || household.is_some(),
        "Library package has neither a lot nor a household"
    );
    Ok(PackageInfo {
        name,
        modified_date,
        download_type: download_type(package, installed_product),
        lot: lot.unwrap_or_default(),
        household: household.unwrap_or_default(),
    })
}
