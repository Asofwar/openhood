//! Native scene side of JAZZ prop creation and retirement.

use super::super::{
    component_queries::RUNS_IN_REALTIME, destroy_dynamic_in, destroy_saved_in,
    register_created_object, scene_entry, stage_catalog_object_in, Reader,
};
use super::Origin;
use crate::{
    object_factory,
    saved_sacs::{PropOutcome, Scene},
};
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

impl Reader {
    /// Only components the catalog listed are known; a saved object, or a
    /// clone of one, may have Animation without saved animation state.
    pub(in crate::saved_native_reader) fn lacks_animation(&self, guid: u64) -> bool {
        self.components
            .get(&guid)
            .is_some_and(|components| components.lacks_animation())
    }
}

/// The scene a driver sees while it advances for `origin`.
pub(in crate::saved_native_reader) struct DriverScene<'a> {
    pub reader: &'a mut Reader,
    pub origin: &'a Origin,
}

impl Scene for DriverScene<'_> {
    fn live(&self, guid: u64) -> bool {
        self.reader.world.handle_for_guid(guid).is_some()
    }

    fn lacks_animation(&self, guid: u64) -> bool {
        self.reader.lacks_animation(guid)
    }

    fn random(&mut self) -> f64 {
        self.reader.sacs_random.unit()
    }

    /// The driver names the refused `Prop` node; this line adds the cause.
    fn create_prop(&mut self, owner: u64, key: Tgi, name: Option<&str>) -> PropOutcome {
        let origin = self.origin.step("create_prop");
        let created = (|| {
            let key = object_key(key, name).context("unsupported prop resource type")?;
            // The driver names this refusal `Prop.resource_absent`.
            let Some(data) = object_factory::saved_or_catalog(key)? else {
                return Ok(PropOutcome::Absent);
            };
            create(self.reader, owner, key, &data, &origin).map(PropOutcome::Created)
        })();
        created.unwrap_or_else(|error: anyhow::Error| {
            eprintln!("Cannot create JAZZ prop {key}: {error:#}");
            PropOutcome::Refused
        })
    }

    fn retire_prop(&mut self, guid: u64) {
        retire_prop(self.reader, guid, &self.origin.step("retire_prop"));
    }
}

fn retire_prop(reader: &mut Reader, guid: u64, origin: &Origin) {
    reader.prop_origins.remove(&guid);
    if reader.dynamic.contains_key(&guid) {
        // The destroyer already printed and counted its own cause.
        if destroy_dynamic_in(reader, guid).is_none() {
            super::refuse(
                reader,
                super::REQUEST,
                origin,
                format_args!("object={guid:016X} check=destroy_created_object"),
            );
        }
    } else if let Err(error) = destroy_saved_in(reader, guid) {
        eprintln!("Cannot retire JAZZ prop {guid:016x}: {error:#}");
        super::refuse(
            reader,
            super::REQUEST,
            origin,
            format_args!("object={guid:016X} check=destroy_saved_object"),
        );
    }
}

pub(in crate::saved_native_reader) fn retire(
    reader: &mut Reader,
    objects: impl IntoIterator<Item = u64>,
    origin: &Origin,
) {
    for object in objects {
        retire_prop(reader, object, origin);
    }
}

fn create(reader: &mut Reader, owner: u64, key: Tgi, data: &[u8], origin: &Origin) -> Result<u64> {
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
        // An entry no receiver took is counted at the frame boundary.
        if reader.scene_entries.contains_key(&(guid, super::REQUEST)) {
            reader.prop_origins.insert(guid, *origin);
        }
        Ok(guid)
    })();
    if registered.is_err() {
        retire_prop(reader, guid, origin);
    }
    registered
}
