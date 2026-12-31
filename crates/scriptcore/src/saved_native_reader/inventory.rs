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
