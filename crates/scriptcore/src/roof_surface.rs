//! Shared roof grid for under-roof walls, scene picking and saved lots.

pub(crate) use oh_world::lot_roof::grid::*;

#[cfg(native_stubs)]
pub(crate) fn load_profiles(ordinal: u32) -> anyhow::Result<oh_world::lot_roof::Profiles> {
    use anyhow::Context;
    use oh_world::lot_roof::Profiles;
    let ini = crate::object_factory::saved_or_catalog(Profiles::key())?
        .context("missing roof profiles")?;
    Ok(Profiles::parse(std::str::from_utf8(&ini)?, ordinal))
}
