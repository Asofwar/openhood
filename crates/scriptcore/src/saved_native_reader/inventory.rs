//! Save-owned component state shared with the object export service.
//! The returned copies can cross resource reads and script callbacks.

use super::{footprints::ObjectFootprint, slot_links, READERS};
use crate::footprints::SavedFootprint;
use oh_dbpf::Tgi;
use oh_formats::lot::{PlantGroup, PlantInstance};
use oh_world::native_objects::{appearance::Appearance, NativeTransform};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Extras {
    pub auxiliary: [Option<Tgi>; 2],
    pub model_flags: u32,
    pub design: Option<Tgi>,
    /// Rebuild the inline material and texture references on the next OBJN write.
    pub design_dirty: bool,
    pub model_override: bool,
    pub compositors: Vec<Tgi>,
    pub inline: BTreeMap<Tgi, Vec<u8>>,
    pub plants: Vec<([[f32; 4]; 4], f32)>,
}

pub(crate) struct State {
    pub catalog: Tgi,
    pub class: Option<Arc<str>>,
    pub outfit: Option<Option<Tgi>>,
    pub pose: Option<NativeTransform>,
    pub appearance: Appearance,
    pub preset: Option<Tgi>,
    pub footprint: Option<(bool, [Vec<u32>; 2])>,
    pub tree: bool,
    pub extra: Extras,
}

pub(crate) fn snapshot(id: u64) -> Option<State> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let object = reader.world.get(reader.world.handle_for_guid(id)?)?;
    let parts = reader.components.get(&id);
    let class = reader
        .dynamic
        .get(&id)
        .and_then(|d| d.script.as_ref())
        .map(|s| s.class_name.clone())
        .or_else(|| parts.and_then(|c| c.script_class.clone()));
    let mut state = State {
        catalog: object.catalog?,
        class,
        outfit: parts.and_then(|c| c.sim_outfit),
        pose: object.transform,
        appearance: reader
            .world
            .inventory_appearance(id)
            .unwrap_or_else(|| Appearance::from_catalog(false, false)),
        preset: object.preset,
        footprint: None,
        tree: object.spatial.tree,
        extra: parts
            .and_then(|p| p.transfer.as_deref())
            .cloned()
            .unwrap_or_default(),
    };
    if let Some(plants) = super::lot_state::trees::standing(reader, id) {
        state.extra.plants = plants;
    }
    let resources = match reader.footprints.get(&id) {
        Some(ObjectFootprint::Saved(v)) => {
            state.footprint = Some((v.registered, v.states.clone()));
            None
        }
        Some(ObjectFootprint::Loaded(v)) => {
            state.footprint = Some((v.registered, v.area_states()));
            None
        }
        Some(ObjectFootprint::Created(keys, active)) => Some((*keys, *active)),
        Some(ObjectFootprint::Unavailable) => return None,
        None => None,
    };
    drop(readers);
    if let Some((keys, active)) = resources {
        let current = crate::footprints::load_created(keys).ok()??;
        state.footprint = Some((active, current.area_states()))
    }
    Some(state)
}

pub(crate) fn allocate(used: &std::collections::HashSet<u64>) -> Option<u64> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    crate::download_content::object_guid(|guid| {
        used.contains(&guid) || reader.world.handle_for_guid(guid).is_some()
    })
}

pub(crate) fn contains(id: u64) -> bool {
    READERS.lock().is_ok_and(|readers| {
        readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.world.handle_for_guid(id).is_some())
    })
}

/// Draws the material and geometry states of an imported object, as for the
/// objects of a loaded world. The creation bound the sets of the catalog
/// model, but the object can come with another model.
fn show_look(reader: &mut super::Reader, id: u64, created_model: Option<Tgi>) {
    let model = reader.world.saved_model_source(id);
    if let Some(model) = model.filter(|_| model != created_model) {
        let read = crate::object_factory::saved_or_catalog;
        match crate::object_factory::read_model_bindings(model, read) {
            Ok(bindings) => reader.world.bind_catalog_materials(id, bindings),
            Err(error) => {
                eprintln!("Cannot read the saved look of {model}: {error:#}");
                return;
            }
        }
    }
    reader.world.queue_saved_look(id);
}

/// Restore only components that exist in the selected catalog product.
/// The second pass attaches children once all new IDs exist.
pub(crate) fn install(id: u64, mut saved: State, replaced: bool) -> Option<()> {
    let catalog = crate::object_factory::catalog_resource(saved.catalog)
        .ok()
        .flatten();
    let plant = catalog
        .as_deref()
        .and_then(|data| oh_formats::objd::parse(data).ok()?.speedtree);
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    let mut appearance = reader.world.inventory_appearance(id)?;
    let created_model = appearance.model_source;
    if appearance.visual.is_some() && saved.appearance.visual.is_some() {
        appearance.visual = saved.appearance.visual;
    }
    if !replaced && appearance.material.is_some() && saved.appearance.material.is_some() {
        appearance.model_source = saved.appearance.model_source;
        appearance.material = saved.appearance.material;
    }
    let preset = (!replaced).then_some(saved.preset).flatten();
    reader
        .world
        .import_detached(id, saved.pose, preset, appearance)?;
    show_look(reader, id, created_model);
    if !replaced {
        if let Some((registered, states)) = saved.footprint {
            if let Some(footprint) = reader.footprints.get_mut(&id) {
                let resources = match footprint {
                    ObjectFootprint::Created(resources, _) => *resources,
                    ObjectFootprint::Loaded(current) => current.resources,
                    ObjectFootprint::Saved(current) => current.resources,
                    ObjectFootprint::Unavailable => return None,
                };
                *footprint = ObjectFootprint::Saved(SavedFootprint {
                    registered,
                    states,
                    resources,
                    angle: None,
                });
            }
        }
    } else {
        saved.extra.design = None;
        saved.extra.auxiliary = [None; 2];
        saved.extra.compositors.clear();
        saved.extra.inline.clear();
    }
    // A stream without plants leaves the one of the new object.
    if saved.extra.plants.is_empty() {
        let own = reader.components.get(&id).and_then(|c| c.transfer.as_ref());
        saved.extra.plants = own.map_or_else(Vec::new, |own| own.plants.clone());
    } else if let Some(model) = plant.filter(|_| saved.tree) {
        let plants = PlantGroup {
            model,
            object_id_low: id as u32,
            instances: saved
                .extra
                .plants
                .iter()
                .map(|&(columns, instance_factor)| PlantInstance {
                    columns,
                    instance_factor,
                })
                .collect(),
        };
        let tree = super::route_candidates::Tree::from_group(&plants);
        if let Some(bounds) = super::plant_bounds::imported(&plants, &tree, saved.pose) {
            reader.tree_bounds.insert(id, bounds);
        }
        reader.components.entry(id).or_default().tree = Some(Box::new(tree));
    }
    if saved.extra != Extras::default() {
        reader.components.entry(id).or_default().transfer = Some(Box::new(saved.extra));
    }
    reader.touch(id);
    Some(())
}

pub(crate) fn attach(id: u64, pose: NativeTransform) {
    if let Some(link) = pose.parent {
        if link.flags[1] != 0 {
            slot_links::attach_bone(id, pose, false);
        } else if let Ok(mut readers) = READERS.lock() {
            if let Some(reader) = readers.active.as_mut() {
                let status = slot_links::restore_attachment(reader, id, pose);
                if !matches!(status, Ok(0)) {
                    let catalog = |guid| {
                        let handle = reader.world.handle_for_guid(guid)?;
                        reader.world.get(handle)?.catalog
                    };
                    eprintln!(
                        "IMPORT_LINK object={id:016X} catalog={:?} parent={:016X} catalog={:?} slot={:08X} flags={:?} status={status:?}",
                        catalog(id),
                        link.guid,
                        catalog(link.guid),
                        link.slot_hash,
                        link.flags
                    );
                }
            }
        }
    }
}

/// Preserve the imported quaternion and parent link. Adding a new world
/// pose here would detach slot children and discard their stored offsets.
pub(crate) fn register_lot(lot: u64, ids: &[u64]) -> Option<()> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers
        .active
        .as_mut()
        .filter(|r| r.lot_ids.contains(&lot))?;
    for &guid in ids {
        let handle = reader.world.handle_for_guid(guid)?;
        if reader.dynamic.get(&guid)?.manager.is_none() {
            super::register_created_object(reader, handle, guid, lot, None)?;
        }
    }
    Some(())
}

pub(crate) fn finish_lot(lot: u64, ids: &[u64]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&lot)) else {
        return;
    };
    reader.lot_state.remove(&lot);
    reader.terrain_edits.remove(&lot);
    reader.floor_features.get_mut().remove(&lot);
    reader.map_tag_lots.remove(&lot);
    reader.terrain_surfaces = Default::default();
    reader.query_revision = reader.query_revision.wrapping_add(1);
    reader.build_changes.built(lot);
    super::scene_media::show_anew(reader, lot);
    // The old lot left its stairs, its ground and the shapes that routes go around.
    if let (Some(routing), Ok(Some(package))) = (
        reader.routing.as_mut(),
        crate::save_resource_scope::active_package(),
    ) {
        routing.renew_building(&package, lot);
    }
    super::routes::built_lots::mark(reader, lot);
    let world = reader.handle;
    let pending = ids
        .iter()
        .map(|&guid| {
            reader.unmanaged.remove(&guid);
            // The manager of the lot gives a root its floor and room, as it
            // does for any other object it takes.
            let root = reader.world.handle_for_guid(guid).and_then(|handle| {
                reader
                    .world
                    .get(handle)?
                    .transform
                    .filter(|t| t.parent.is_none())
            });
            if let Some(pose) = root {
                super::motion::locate_added(reader, guid, lot, pose.position);
            }
            (
                guid,
                super::scene_entry::enter(reader, guid, "DownloadContent_ImportLotContentsImpl"),
            )
        })
        .collect::<Vec<_>>();
    drop(readers);
    super::display_level::renew(lot);
    for (guid, sounds) in pending {
        super::resume_object_sounds(world, guid, sounds);
    }
    // Nothing on a lot that was just placed is in use.
    super::routes::deck_owners::settle(lot, |_| true);
}

pub(crate) use super::routes::deck_owners::lists_without_owners;

pub(crate) fn sea_level() -> Option<f32> {
    READERS
        .lock()
        .ok()?
        .active
        .as_ref()?
        .routing
        .as_ref()?
        .sea_level
}

#[cfg(native_stubs)]
pub(crate) fn from_placement(
    placement: &oh_formats::lot::Placement<'_>,
    keys: &oh_formats::lot::KeyTable<'_>,
) -> Option<Box<Extras>> {
    let resolve = |index: u16| {
        keys.keys
            .get(&index)
            .copied()
            .filter(|key| key.type_id != 0)
    };
    let mut extra = Extras::default();
    if let Some([_, a, b]) = placement.model_keys {
        extra.auxiliary = [resolve(a), resolve(b)];
        extra.model_flags = placement.model_flags;
        for &(key, bytes) in &placement.texture_recipes {
            extra.compositors.push(key);
            extra.inline.insert(key, bytes.to_vec());
        }
        if let Some(preset) = placement.model_preset.as_ref() {
            extra.design = resolve(preset.external_ordinal);
            if let Some(key) = extra.design {
                let mut bytes = preset.version.to_le_bytes().to_vec();
                bytes.extend(preset.flags.to_le_bytes());
                bytes.extend(u32::try_from(preset.material.len()).ok()?.to_le_bytes());
                bytes.extend(preset.material);
                bytes.push(u8::try_from(preset.references.len()).ok()?);
                for &index in &preset.references {
                    let reference = keys.keys.get(&index)?;
                    bytes.extend(reference.instance.to_le_bytes());
                    bytes.extend(reference.group.to_le_bytes());
                    bytes.extend(reference.type_id.to_le_bytes());
                }
                extra.inline.insert(key, bytes);
            }
        }
    }
    if let Some(plants) = &placement.plants {
        extra.plants = plants
            .instances
            .iter()
            .map(|row| (row.columns, row.instance_factor))
            .collect();
    }
    (extra != Extras::default()).then(|| Box::new(extra))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{self as reader, SavedNativeReader};
    use oh_formats::rcol::{mlod::GeometryVariant, MaterialVariant};
    use oh_world::native_objects::{
        appearance::{CatalogMaterials, Command},
        NativeObjects,
    };

    /// An import replaces the scene node of the created object, and the
    /// script then selects the state that the object already names.
    #[test]
    fn an_imported_object_draws_the_states_it_was_stored_with() -> anyhow::Result<()> {
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let catalog = key(oh_formats::types::OBJD, 0x59);
        let model = key(oh_formats::types::VPXY, 0x60);
        let lod = key(oh_formats::types::MLOD, 0x61);
        let shown = GeometryVariant {
            lod,
            group: 0,
            name: 0,
            indices: vec![0, 1, 2],
        };
        let hidden = GeometryVariant {
            name: 5,
            indices: Vec::new(),
            ..shown.clone()
        };
        let burnt = MaterialVariant {
            lod,
            group: 0,
            name: 7,
            material: lod,
            textures: Vec::new(),
        };
        // The proxy of the other model is in no package, so it has no sets.
        for (stored, expected) in [(model, 1), (key(oh_formats::types::VPXY, 0x62), 0)] {
            let mut look = Appearance::from_catalog(true, true);
            look.model_source = Some(model);
            let object = reader::stage_object(catalog, None, None, None, true, look)?;
            reader::bind_catalog_materials(
                object,
                CatalogMaterials {
                    materials: vec![burnt.clone()].into(),
                    geometry: vec![hidden.clone()].into(),
                    base_geometry: vec![shown.clone()].into(),
                },
            );
            let mut saved = snapshot(object.guid).unwrap();
            saved.appearance.model_source = Some(stored);
            saved.appearance.material = Some(7);
            saved.appearance.visual.as_mut().unwrap().geometry = 5;
            install(object.guid, saved, false).unwrap();

            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            let again = Command::Material {
                name: 7,
                duration: 0.,
                transition: false,
            };
            assert!(!world.update_appearance(object.guid, again).material);
            world.advance_material_blends(0.);
            let drawn = world.model_draw_state(object.guid).unwrap();
            assert_eq!(drawn.bound_materials.len(), expected);
            assert_eq!(drawn.bound_geometry.len(), expected);
            assert!(drawn.bound_geometry.iter().all(|row| *row == hidden));
        }
        Ok(())
    }
}
