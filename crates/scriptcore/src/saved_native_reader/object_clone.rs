//! Per-component copying for Objects.Clone. A manager accepts the finished
//! clone without an additional AddObjectToScene message.

use super::{
    footprints::ObjectFootprint, CreatedScript, DynamicObject, Reader, SavedPlacedLocation,
    StagedObject, READERS,
};
use anyhow::{anyhow, ensure, Context, Result};
use oh_world::native_objects::effect::Effect;

/// A thumbnail owns an unpublished native reservation. Dropping it also
/// releases any Sim model and rig attached while the script prepared it.
pub(crate) struct Preview(StagedObject);

impl Preview {
    pub(crate) fn new(source: u64) -> Option<Self> {
        let mut readers = READERS.lock().ok()?;
        let reader = readers.active.as_mut()?;
        let (object, _, _) = reserve(reader, source, 0).ok()?;
        Some(Self(object))
    }

    pub(crate) fn guid(&self) -> u64 {
        self.0.guid
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        super::rollback_object(self.0);
    }
}

pub(crate) fn clone_object(source: u64) -> u64 {
    match copy(source) {
        Ok(Some(id)) => id,
        Ok(None) => 0,
        Err(error) => {
            super::record_unimplemented("Objects_Clone");
            eprintln!("Object clone failed: {error:#}");
            0
        }
    }
}

fn copy(source: u64) -> Result<Option<u64>> {
    let staged = {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let Some(reader) = readers.active.as_mut() else {
            return Ok(None);
        };
        let Some(manager) = super::manager_of_object(reader, source).filter(|&id| id != 0) else {
            return Ok(None);
        };
        reserve(reader, source, manager)?
    };
    let (object, manager, script) = staged;
    // Creating a proxy can synchronously query the new GUID or unload its world.
    let bound = if let Some(script) = script.as_ref() {
        if !crate::object_factory::create_clone_proxy(object.guid, script) {
            super::rollback_object(object);
            return Ok(None);
        }
        true
    } else {
        false
    };
    if publish(object, manager, bound) {
        return Ok(Some(object.guid));
    }
    if bound {
        crate::object_factory::remove_managed_proxy(object.guid, "Objects_Clone");
    }
    super::rollback_object(object);
    Ok(None)
}

fn reserve(
    reader: &mut Reader,
    source: u64,
    manager: u64,
) -> Result<(StagedObject, u64, Option<CreatedScript>)> {
    let mut state = reader
        .world
        .handle_for_guid(source)
        .and_then(|h| reader.world.get(h))
        .context("missing clone source")?
        .clone();
    let components = reader.components.get(&source);
    let class = reader
        .dynamic
        .get(&source)
        .and_then(|d| d.script.as_ref())
        .map(|s| s.class_name.clone())
        .or_else(|| components.and_then(|v| v.script_class.clone()));
    let detached = manager == 0;
    ensure!(
        detached || state.managed_record.is_none() || class.is_some(),
        "unresolved Script class"
    );
    let script = class
        .filter(|s| !detached && !s.is_empty())
        .map(|class_name| CreatedScript {
            class_name,
            allow_catalog_class_update: true,
        });
    let components = components.map(|c| c.copy_for_clone()).unwrap_or_default();
    let keys = match reader.footprints.get(&source) {
        _ if detached => None,
        Some(ObjectFootprint::Saved(saved)) => Some(saved.resources),
        Some(ObjectFootprint::Created(keys, _)) => Some(*keys),
        Some(ObjectFootprint::Loaded(loaded)) => Some(loaded.resources),
        None if !state.spatial.footprint => None,
        _ => anyhow::bail!("missing Footprint resource pair"),
    };
    ensure!(
        !reader.world.unresolved_saved_effect(source),
        "unresolved Effect name"
    );
    let effect = reader
        .world
        .effect(source)
        .map(|e| Effect::new(e.name.clone()));
    let shape = super::sim_shape(reader, source);
    let copy_model = state.spatial.sim && state.spatial.model;
    let guid =
        crate::download_content::object_guid(|id| reader.world.handle_for_guid(id).is_some())
            .context("no unused clone GUID")?;
    state.guid = guid;
    state.managed_record = None;
    state.group = manager;
    // A scene clone starts at the origin, outside the source lot's frame.
    if detached {
        state.group_origin = [0.; 3];
        state.group_heading = 0.;
        state.destination_frame = None;
        state.location = None;
    }
    if let Some(pose) = state.transform.as_mut() {
        pose.parent = None;
        if detached {
            pose.position = [0.; 3];
            pose.rotation = [0., 0., 0., 1.];
        }
    }
    let has_transform = state.transform.is_some();
    let tree = state.spatial.tree;
    let handle = reader.world.insert_dynamic(state)?;
    if copy_model {
        if let Err(error) = crate::sim_models::copy_node(reader.handle, source, guid) {
            reader.world.remove_dynamic(handle);
            return Err(error);
        }
    }
    reader.world.copy_model_components(source, guid);
    if let Some(effect) = effect {
        reader.world.insert_effect(guid, effect);
    }
    if let Some((rig, _)) = reader.animation_rigs.get(&source).copied() {
        reader.animation_rigs.insert(guid, (rig, false));
    }
    if let Some(shape) = shape {
        reader.spatial_shapes.insert(guid, shape);
    }
    reader.touch(guid);
    if let Some(keys) = keys {
        reader
            .footprints
            .insert(guid, ObjectFootprint::Created(keys, true));
    }
    if let Some(old) = reader.locations.get(&source).filter(|_| !detached) {
        reader.locations.copy(
            guid,
            SavedPlacedLocation {
                lot: old.lot,
                level: old.level,
                room: old.room,
            },
        );
    }
    reader.components.insert(guid, components);
    if tree {
        super::lot_state::trees::create(reader, guid);
    }
    if reader.kept_afar.contains(&source) {
        reader.kept_afar.insert(guid);
    }
    reader.dynamic.insert(
        guid,
        DynamicObject {
            script: script.clone(),
            has_transform,
            ..Default::default()
        },
    );
    let object = StagedObject {
        reader: reader.handle,
        guid,
        handle,
    };
    Ok((object, manager, script))
}

fn publish(object: StagedObject, manager: u64, bound: bool) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|r| r.handle == object.reader)
    else {
        return false;
    };
    let guid = object.guid;
    if reader.world.handle_for_guid(guid) != Some(object.handle)
        || reader.dynamic.get(&guid).map_or(true, |d| d.published)
    {
        return false;
    }
    if super::manager_of_object(reader, guid) == Some(0)
        && super::register_created_object(reader, object.handle, guid, manager, None).is_none()
    {
        return false;
    }
    if !bound {
        reader.disabled_scripts.insert(guid);
    }
    if let Some(dynamic) = reader.dynamic.get_mut(&guid) {
        dynamic.published = true;
    }
    super::motion::place_created(reader, guid);
    super::routes::door_portals::follow(reader, guid, false);
    if bound && !super::add_to_pending_table(reader, guid) {
        super::record_unimplemented_in(reader, "Objects_Clone");
    }
    reader.touch(guid);
    true
}
