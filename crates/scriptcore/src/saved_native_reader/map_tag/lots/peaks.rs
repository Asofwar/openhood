//! Connect the shared roof geometry to the currently mounted catalog.

use anyhow::{Context, Result};
pub(in crate::saved_native_reader) use oh_world::lot_roof::{constructed_kind, height, Profiles};

pub(in crate::saved_native_reader) fn load_profiles(ordinal: u32) -> Result<Profiles> {
    let ini = crate::object_factory::saved_or_catalog(Profiles::key())?
        .context("missing roof profiles")?;
    Ok(Profiles::parse(std::str::from_utf8(&ini)?, ordinal))
}
