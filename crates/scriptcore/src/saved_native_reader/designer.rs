//! Snapshot or replace just the design-bearing fields of a native model.

use std::collections::BTreeMap;

use super::{inventory::Extras, CatalogModel, Reader, StagedObject, READERS};
use oh_dbpf::Tgi;

pub(crate) type Channels = ([Option<Tgi>; 2], BTreeMap<Tgi, Vec<u8>>);

pub(crate) fn invalidate_finish(reader: &mut Reader, lot: u64) -> bool {
    if !reader.lot_ids.contains(&lot) {
        return false;
    }
    reader.query_revision = reader.query_revision.wrapping_add(1);
    super::lot_state::worth::invalidate(reader, lot);
    true
}

pub(crate) fn has_model(guid: u64) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_ref() else {
        return false;
    };
    reader
        .world
        .inventory_appearance(guid)
        .is_some_and(|a| a.material.is_some())
}

pub(crate) fn preset_key(guid: u64) -> Option<Tgi> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    reader
        .components
        .get(&guid)
        .and_then(|entry| entry.transfer.as_deref())
        .and_then(|extras| extras.design)
        .or(object.preset)
}

pub(crate) fn inline(guid: u64, key: Tgi) -> Option<Vec<u8>> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    reader
        .components
        .get(&guid)?
        .transfer
        .as_deref()?
        .inline
        .get(&key)
        .cloned()
}

/// A preview has no managed proxy, lot membership, footprint or autonomous
/// behavior. Keep the staged entity until the service removes its GUID.
pub(crate) fn preview(guid: u64) -> Option<StagedObject> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    let source = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let appearance = reader.world.inventory_appearance(guid)?;
    if appearance.material.is_none() && !source.spatial.tree {
        return None;
    }
    let catalog = source.catalog?;
    let preset = source.preset;
    let visual = source.visual;
    let transfer = reader
        .components
        .get(&guid)
        .and_then(|c| c.transfer.clone());
    let staged = super::stage_catalog_object_in(
        reader,
        catalog,
        CatalogModel {
            appearance,
            visual,
            has_transform: true,
            slots: None,
            footprint: None,
        },
        Default::default(),
    )
    .ok()?;
    reader.world.set_design_preset(staged.guid, preset)?;
    if let Some(transfer) = transfer {
        reader.components.entry(staged.guid).or_default().transfer = Some(transfer);
    }
    Some(staged)
}

/// Commit the preset key and its dependent resources together so an inventory
/// transfer cannot observe a key from one design and bytes from another.
pub(crate) fn install(
    guid: u64,
    preset: Option<Tgi>,
    payload: Option<Vec<u8>>,
    channels: Option<Channels>,
) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    if reader.world.set_design_preset(guid, preset).is_none() {
        return false;
    }
    let extras = reader
        .components
        .entry(guid)
        .or_default()
        .transfer
        .get_or_insert_with(|| Box::new(Extras::default()));
    extras.design_dirty = true;
    if let Some(old) = extras.design.take() {
        extras.inline.remove(&old);
    }
    extras.design = preset;
    if let Some((key, bytes)) = preset.zip(payload) {
        extras.inline.insert(key, bytes);
    }
    if let Some((auxiliary, programs)) = channels {
        for key in extras.compositors.drain(..) {
            extras.inline.remove(&key);
        }
        extras.auxiliary = auxiliary;
        extras.compositors.extend(programs.keys().copied());
        extras.inline.extend(programs);
    }
    reader.query_revision = reader.query_revision.wrapping_add(1);
    true
}
