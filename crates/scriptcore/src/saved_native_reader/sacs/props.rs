//! Native scene side of JAZZ prop creation and retirement.

use super::super::{
    component_queries::RUNS_IN_REALTIME, destroy_dynamic_in, destroy_saved_in,
    register_created_object, scene_entry, stage_catalog_object_in, Reader,
};
use crate::{object_factory, saved_sacs::Scene};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{objd, types};

const PROP_RESOURCE: u32 = 0x139f_7591;

fn object_key(mut key: Tgi, name: Option<&str>) -> Option<Tgi> {
    if let Some(name) = name {
        key = Tgi {
            instance: crate::game_locale::string_key(&name.encode_utf16().collect::<Vec<_>>()),
            type_id: types::OBJK,
            group: 0,
        };
    } else if key.type_id == PROP_RESOURCE {
        key.type_id = types::OBJK;
    }
    (key.type_id == types::OBJK).then_some(key)
}

impl Scene for Reader {
    fn live(&self, guid: u64) -> bool {
        self.world.handle_for_guid(guid).is_some()
    }

    /// Only a created object's components come from its catalog entry; a
    /// saved object without saved animation state may still have the component.
    fn lacks_animation(&self, guid: u64) -> bool {
        self.dynamic.contains_key(&guid)
            && self
                .components
                .get(&guid)
                .is_some_and(|components| !components.has_animation_component())
    }

    fn random(&mut self) -> f64 {
        self.sacs_random.unit()
    }

    fn create_prop(&mut self, owner: u64, key: Tgi, name: Option<&str>) -> Option<u64> {
        let created = (|| {
            let key = object_key(key, name).context("unsupported prop resource type")?;
            let data = object_factory::saved_or_catalog(key)?.context("missing prop OBJK")?;
            create(self, owner, key, &data)
        })();
        match created {
            Ok(guid) => Some(guid),
            Err(error) => {
                eprintln!("Cannot create JAZZ prop {key}: {error:#}");
                None
            }
        }
    }

    fn retire_prop(&mut self, guid: u64) {
        if self.dynamic.contains_key(&guid) {
            if destroy_dynamic_in(self, guid).is_none() {
                super::unsupported(self, super::REQUEST);
            }
        } else if let Err(error) = destroy_saved_in(self, guid) {
            eprintln!("Cannot retire JAZZ prop {guid:016x}: {error:#}");
            super::unsupported(self, super::REQUEST);
        }
    }
}

pub(in crate::saved_native_reader) fn retire(
    reader: &mut Reader,
    objects: impl IntoIterator<Item = u64>,
) {
    for object in objects {
        reader.retire_prop(object);
    }
}

fn create(reader: &mut Reader, owner: u64, key: Tgi, data: &[u8]) -> Result<u64> {
    ensure!(
        reader.global_object_group != 0,
        "missing global object manager"
    );
    ensure!(
        !objd::objk_has_component(data, 0x2270_6EFA)?,
        "Sim prop requires an outfit"
    );
    let realtime = reader
        .components
        .get(&owner)
        .and_then(|components| components.animation_flags())
        .is_some_and(|flags| flags & RUNS_IN_REALTIME != 0);
    let (model, receivers, animation) = object_factory::catalog_parts(data, realtime, false, None)?;
    let visual = model.visual;
    let object = stage_catalog_object_in(reader, key, model, animation)?;
    // Prop creation supplies an empty script class even when the OBJK
    // names a script. It never enters the managed simulator's pending list.
    let guid = object.guid;
    reader.disabled_scripts.insert(guid);
    let registered = (|| {
        scene_entry::configure_in(reader, object, receivers)?;
        if let Some(materials) = visual.and_then(|key| object_factory::catalog_materials(key).ok())
        {
            reader.world.bind_catalog_materials(guid, materials);
        }
        register_created_object(
            reader,
            object.handle,
            guid,
            reader.global_object_group,
            None,
        )
        .context("registering the prop with the global manager")?;
        reader
            .dynamic
            .get_mut(&guid)
            .context("missing prop reservation")?
            .published = true;
        // A fresh object has no pending sounds from a prior scene exit.
        let pending = scene_entry::enter(reader, guid, super::REQUEST);
        debug_assert!(pending.is_empty());
        Ok(guid)
    })();
    if registered.is_err() {
        reader.retire_prop(guid);
    }
    registered
}
