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

fn install_channels(extras: &mut Extras, (auxiliary, programs): Channels) {
    for key in extras.compositors.drain(..) {
        extras.inline.remove(&key);
    }
    extras.auxiliary = auxiliary;
    extras.compositors.extend(programs.keys().copied());
    extras.inline.extend(programs);
    extras.design_dirty = true;
}

/// Rebuilding the model after placing a blueprint or resetting a texture
/// must also replace the programs written by the next inventory/OBJN save.
/// Leave the original XML, its key, and any unrelated resources untouched.
pub(crate) fn replace_channels(guid: u64, expected: Tgi, channels: Channels) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        return false;
    };
    let active = reader
        .components
        .get(&guid)
        .and_then(|entry| entry.transfer.as_deref())
        .and_then(|extras| extras.design)
        .or(object.preset);
    if active != Some(expected) {
        return false;
    }
    let extras = reader
        .components
        .entry(guid)
        .or_default()
        .transfer
        .get_or_insert_with(|| Box::new(Extras::default()));
    install_channels(extras, channels);
    reader.query_revision = reader.query_revision.wrapping_add(1);
    true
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
            steering: None,
            lighting: None,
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
    if let Some(channels) = channels {
        install_channels(extras, channels);
    }
    reader.query_revision = reader.query_revision.wrapping_add(1);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuilding_preserves_inline_preset_and_replaces_only_old_programs() {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let preset = key(0x044a_e110, 1);
        let old = key(oh_formats::types::TXTC, 2);
        let new = key(oh_formats::types::TXTC, 3);
        let other = key(oh_formats::types::DDS, 4);
        let mut extras = Extras {
            design: Some(preset),
            auxiliary: [Some(old), None],
            compositors: vec![old],
            inline: [(preset, vec![1]), (old, vec![2]), (other, vec![4])].into(),
            ..Default::default()
        };
        install_channels(&mut extras, ([Some(new), None], [(new, vec![3])].into()));
        assert_eq!(extras.design, Some(preset));
        assert_eq!(extras.auxiliary, [Some(new), None]);
        assert_eq!(extras.compositors, [new]);
        assert!(extras.design_dirty);
        assert_eq!(extras.inline[&preset], [1]);
        assert_eq!(extras.inline[&new], [3]);
        assert_eq!(extras.inline[&other], [4]);
        assert!(!extras.inline.contains_key(&old));
    }
}
