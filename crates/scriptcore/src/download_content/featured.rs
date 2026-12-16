//! The original profile is a read source. Updates go through the existing overlay.
use std::{ffi::OsStr, fs::File, io::Read, path::PathBuf};

use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};

use super::disk;
use crate::storefront::Views;

const FILE: &str = "FSIViewCountTracking";

pub(crate) fn views() -> Result<Views> {
    let Some(path) = disk::file("Downloads", OsStr::new(FILE)) else {
        return Ok(Views::default());
    };
    Views::read(&Package::open(path)?).context("unsupported featured item view history")
}

pub(crate) fn save_views(bytes: &[u8]) -> Result<()> {
    // Never replace a different revision, a corrupt database or unrelated records.
    views()?;
    Ok(disk::write("Downloads", OsStr::new(FILE), bytes)?)
}

fn name(key: Tgi) -> String {
    // Only the type and group use leading zeroes. The instance field is
    // right-justified with spaces even on profiles with 15-digit IDs.
    format!(
        "thumb_{:08x}_{:08x}_{:16x}.png",
        key.type_id, key.group, key.instance
    )
}

pub(crate) fn thumbnail_path(key: Tgi) -> Option<PathBuf> {
    if !crate::online::storefront::has_preset(key) {
        return None;
    }
    disk::file("FeaturedItems", OsStr::new(&name(key)))
}

pub(crate) fn thumbnail(key: Tgi) -> Result<Option<Vec<u8>>> {
    let Some(path) = thumbnail_path(key) else {
        return Ok(None);
    };
    // Bound reads even if the cache file grows or changes during the read.
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut data = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT || !data.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR") {
        return Ok(None);
    }
    Ok(Some(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn featured_thumbnails_pad_the_instance_with_spaces() {
        let key = Tgi {
            type_id: 0x0cc0_ec90,
            group: 8,
            instance: 0x0abc_1234_5678_abcd,
        };
        assert_eq!(name(key), "thumb_0cc0ec90_00000008_ abc12345678abcd.png");
    }
}
