//! Sim service cache for the mounted world, distinct from transient CAS handles.

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
pub(crate) use oh_formats::sim_presets::{BuilderOutfit as Outfit, BuilderPart as Part};
use oh_formats::types;

use crate::{resources, save_resource_scope};

/// Publish an immutable, standalone SIMO for subsequent loads and model assembly.
pub(crate) fn store(key: Tgi, outfit: Outfit<'_>) -> Result<()> {
    ensure!(key.type_id == types::SIMO, "invalid outfit key {key}");
    let world = save_resource_scope::active_package()?.context("no active world for CAS")?;
    ensure!(
        !resources::resource_exists_by_key(&key),
        "occupied outfit key {key}"
    );
    save_resource_scope::add_outfit(&world, key, outfit.encode()?)
}

pub(crate) fn add_ref(key: [u8; 16]) {
    save_resource_scope::retain_outfit(&resources::managed_key(key));
}

pub(crate) fn uncache(key: [u8; 16]) -> i8 {
    i8::from(save_resource_scope::uncache_outfit(
        &resources::managed_key(key),
    ))
}

#[cfg(test)]
pub(crate) mod tests;
