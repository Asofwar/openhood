//! Reapply each object's own design after dropping its active texture keys.
use super::{record_unimplemented, READERS};
use crate::saved_native_reader::Reader;
use oh_dbpf::Tgi;

fn detach(reader: &mut Reader, guid: u64, all: bool) -> Vec<u64> {
    let model = |id| {
        let appearance = reader.world.inventory_appearance(id)?;
        appearance.material?;
        Some(appearance.model_source.unwrap_or(Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        }))
    };
    let Some(key) = model(guid) else {
        return Vec::new();
    };
    let ids = if all {
        reader
            .world
            .iter()
            .filter_map(|object| (model(object.guid) == Some(key)).then_some(object.guid))
            .collect()
    } else {
        vec![guid]
    };
    for id in &ids {
        if let Some(extra) = reader
            .components
            .get_mut(id)
            .and_then(|c| c.transfer.as_mut())
        {
            extra.auxiliary = [None; 2];
            extra.design_dirty = true;
        }
    }
    ids
}

pub(crate) fn reset(guid: u64, all: bool) {
    let Some(objects) = READERS
        .lock()
        .ok()
        .and_then(|mut readers| Some(detach(readers.active.as_mut()?, guid, all)))
    else {
        return;
    };
    // Applying a preset can itself read the world and compositor records.
    for id in objects {
        if !crate::design::reset_object_texture(id) {
            record_unimplemented("CASUtils_ResetTextureImpl");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{inventory::Extras, TEST_WORLD};
    use oh_world::native_objects::appearance::Appearance;

    #[test]
    fn reset_matches_all_key_fields_and_preserves_each_objects_recipe() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = super::super::tests::mount([1, 2, 3, 4, 5])?;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let key = Tgi {
            type_id: oh_formats::types::MODL,
            group: 2,
            instance: 9,
        };
        for (guid, source) in [
            (1, Some(key)),
            (2, Some(key)),
            (3, Some(Tgi { group: 3, ..key })),
            (4, None),
        ] {
            reader.world.restore_appearance(
                guid,
                Appearance {
                    model_source: source,
                    ..Appearance::from_catalog(true, true)
                },
            );
            let recipe = Tgi {
                type_id: oh_formats::types::TXTC,
                group: 0,
                instance: guid,
            };
            reader.components.entry(guid).or_default().transfer = Some(Box::new(Extras {
                auxiliary: [Some(recipe); 2],
                compositors: vec![recipe],
                inline: [(recipe, vec![guid as u8])].into(),
                ..Default::default()
            }));
        }
        reader
            .world
            .restore_appearance(5, Appearance::from_catalog(false, true));
        assert!(detach(reader, 5, true).is_empty());
        assert_eq!(detach(reader, 4, true), [4]);
        assert_eq!(detach(reader, 1, false), [1]);
        assert!(reader.components[&2].transfer.as_ref().unwrap().auxiliary[0].is_some());
        let mut matching = detach(reader, 1, true);
        matching.sort_unstable();
        assert_eq!(matching, [1, 2]);
        let other = reader.components[&2].transfer.as_ref().unwrap();
        assert_eq!(other.auxiliary, [None; 2]);
        assert_eq!(other.inline[&other.compositors[0]], [2]);
        assert!(reader.components[&3].transfer.as_ref().unwrap().auxiliary[0].is_some());
        Ok(())
    }
}
