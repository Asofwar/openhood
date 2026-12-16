//! The original profile is a read source. Updates go through the existing overlay.
use std::ffi::OsStr;

use anyhow::{Context, Result};
use oh_dbpf::Package;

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
