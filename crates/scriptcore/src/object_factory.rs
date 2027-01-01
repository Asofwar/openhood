//! Scoped creation of detached catalog objects during original script startup.

use std::{
    io::{self, Write},
    panic::catch_unwind,
    sync::OnceLock,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    lot::ModelBounds,
    objd,
    object_overrides::{self, Value},
    types,
};
use oh_world::native_objects::appearance::{Appearance, CatalogMaterials};

use crate::{resources::player_vfs, saved_native_reader as reader};

mod clip_files;
pub(crate) use clip_files::{catalog_clip, clip_file};

type CreateProxy = extern "system" fn(u64, *const u8, usize) -> i32;
type RemoveProxy = extern "system" fn(u64) -> i32;

struct Callbacks {
    create: CreateProxy,
    remove: RemoveProxy,
}

static CALLBACKS: OnceLock<Callbacks> = OnceLock::new();
const ENTRY_POINT: &str = "Simulator_CreateObjectImpl";
const TRANSFORM_COMPONENT: u32 = 0x54CB_7EBB;
const SLOT_COMPONENT: u32 = 0x2EF1_E401;
const STEERING_COMPONENT: u32 = 0x61BD_317C;
const SCRIPT_COMPONENT: u32 = 0x2317_7498;
const SIM_COMPONENT: u32 = 0x2270_6EFA;
const ANIMATION_COMPONENT: u32 = 0xEE17_C6AD;
/// FNV-1 of `footprint`.
const FOOTPRINT_COMPONENT: u32 = 0xC807_312A;
/// FNV-1 of `lighting`. No other component requires it at creation.
const LIGHTING_COMPONENT: u32 = 0xDA6C_50FD;
/// The LITE resource whose reference in the model gives the object Lighting.
const LITE: u32 = 0x03B4_C61D;

/// Roots the caller's synchronous proxy-construction and rollback callbacks.
#[no_mangle]
pub extern "system" fn oh_object_create_enable(
    create: Option<CreateProxy>,
    remove: Option<RemoveProxy>,
) -> i32 {
    i32::from(
        create
            .zip(remove)
            .is_some_and(|(create, remove)| CALLBACKS.set(Callbacks { create, remove }).is_ok()),
    )
}

/// Callbacks bind once per process, so the tests share a pair that asks the
/// test of the moment. Without one it fails like a missing callback.
#[cfg(test)]
pub(crate) mod test_proxies {
    use super::{oh_object_create_enable, CreateProxy, RemoveProxy};
    use std::sync::{Mutex, PoisonError};

    static CURRENT: Mutex<Option<(CreateProxy, RemoveProxy)>> = Mutex::new(None);

    pub(crate) struct Bound(());

    impl Drop for Bound {
        fn drop(&mut self) {
            *CURRENT.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// The caller holds the lock of the test world.
    pub(crate) fn bind(create: CreateProxy, remove: RemoveProxy) -> Bound {
        oh_object_create_enable(Some(forward_create), Some(forward_remove));
        *CURRENT.lock().unwrap_or_else(PoisonError::into_inner) = Some((create, remove));
        Bound(())
    }

    fn current() -> Option<(CreateProxy, RemoveProxy)> {
        *CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
    }

    extern "system" fn forward_create(guid: u64, overrides: *const u8, length: usize) -> i32 {
        current().map_or(0, |(create, _)| create(guid, overrides, length))
    }

    extern "system" fn forward_remove(guid: u64) -> i32 {
        current().map_or(0, |(_, remove)| remove(guid))
    }
}

/// Opens the indexed catalog prototype and creates its original script proxy.
///
/// # Safety
/// The non-null override pointer must refer to a pinned array of `length` bytes.
#[no_mangle]
pub unsafe extern "system" fn oh_object_create(
    instance: u64,
    group: u32,
    type_id: u32,
    overrides: *const u8,
    length: usize,
) -> u64 {
    let key = Tgi {
        instance,
        group,
        type_id,
    };
    let guid = if length == 0 {
        create_pinned(key, &[])
    } else if overrides.is_null() || length > i32::MAX as usize {
        reader::record_unimplemented(ENTRY_POINT);
        if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            eprintln!("CREATE_FAIL key={key} stage=overrides_pointer overrides={length}");
        }
        0
    } else {
        // SAFETY: The bridge pins the managed array for this call.
        create_pinned(key, unsafe {
            std::slice::from_raw_parts(overrides, length)
        })
    };
    crate::record_native_call("ScriptCore.Simulator", ENTRY_POINT, || {
        vec![
            instance.into(),
            group.into(),
            type_id.into(),
            length.into(),
            guid.into(),
        ]
    });
    guid
}

/// # Safety
/// The original import borrows a nullable, one-dimensional SAFEARRAY of bytes.
pub(crate) unsafe fn create_from_array(
    instance: u64,
    group: u32,
    type_id: u32,
    array: *mut std::ffi::c_void,
) -> u64 {
    // SAFETY: read copies the bytes and releases the lock before invoking script code.
    let Some(bytes) = (unsafe { crate::native::safearray::read::<u8>(array) }) else {
        return 0;
    };
    create_pinned(
        Tgi {
            instance,
            group,
            type_id,
        },
        bytes.as_deref().unwrap_or_default(),
    )
}

/// # Safety
/// The alias supplies a nullable StreamBufferMarshaler byte descriptor.
pub(crate) unsafe fn create_from_buffer(
    instance: u64,
    group: u32,
    type_id: u32,
    raw: *const std::ffi::c_void,
) -> u64 {
    let key = Tgi {
        instance,
        group,
        type_id,
    };
    if raw.is_null() {
        return create_pinned(key, &[]);
    }
    // SAFETY: the marshaler holds the pin through proxy construction.
    unsafe {
        crate::save_stream_bridge::buffers::with_bytes(raw, |bytes| create_pinned(key, bytes))
    }
}

pub(crate) fn create_pinned(key: Tgi, bytes: &[u8]) -> u64 {
    match catch_unwind(|| create_object(key, bytes)) {
        Ok(Ok(guid)) => guid.unwrap_or(0),
        Ok(Err(failure)) => {
            reader::record_unimplemented(ENTRY_POINT);
            let mut stderr = io::stderr().lock();
            let _ = writeln!(stderr, "Cannot create catalog object: {:#}", failure.error);
            if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                let _ = writeln!(stderr, "{}", failure.line(key, bytes.len()));
            }
            0
        }
        Err(_) => {
            reader::record_unimplemented(ENTRY_POINT);
            if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                let _ = writeln!(
                    io::stderr().lock(),
                    "CREATE_FAIL key={key} stage=panic overrides={}",
                    bytes.len()
                );
            }
            0
        }
    }
}

pub(crate) fn disable_script(guid: u64) {
    const ENTRY: &str = "Simulator_DisableScriptImpl";
    if guid == 0 {
        return;
    }
    match reader::disable_script(guid) {
        Ok(Some(true)) => remove_managed_proxy(guid, ENTRY),
        Ok(Some(false)) => {}
        Ok(None) => {
            // A standalone task has no Script component. Both disable and
            // destroy retire its simulator entry, including pending work.
            if crate::tasks::remove_legacy_proxy(guid).is_err() {
                reader::record_unimplemented(ENTRY);
            }
        }
        Err(_) => reader::record_unimplemented(ENTRY),
    }
}

pub(crate) fn destroy(guid: u64) {
    // A standalone ITask has no native object in the saved world.
    match crate::tasks::remove_legacy_proxy(guid) {
        Ok(true) => return,
        Ok(false) => {}
        Err(()) => {
            reader::record_unimplemented("Simulator_DestroyObjectImpl");
            return;
        }
    }
    let announced = !reader::destruction_refused(guid);
    if announced {
        reader::location_events::pending_destruction(guid);
    }
    // Standalone Swarm objects have native Effect and Transform but no ScriptProxy.
    let removed = match reader::destroy_dynamic(guid) {
        Some(remove_proxy) => Ok(Some(remove_proxy)),
        None => reader::destroy_saved(guid),
    };
    let remove_proxy = match removed {
        Ok(Some(removed)) => removed,
        refused => {
            if let Err(error) = &refused {
                if reader::sacs::query_trace() {
                    eprintln!("DESTROY_FAIL object={guid:016X} error=\"{error:#}\"");
                }
                reader::record_unimplemented("Simulator_DestroyObjectImpl");
            }
            if announced {
                reader::location_events::restore_survivors(&[guid]);
            }
            return;
        }
    };
    reader::finish_destroyed_sounds(&[guid]);
    if remove_proxy {
        remove_managed_proxy(guid, "Simulator_DestroyObjectImpl");
    }
}

pub(crate) fn create_clone_proxy(guid: u64, script: &reader::CreatedScript) -> bool {
    CALLBACKS.get().is_some_and(|callbacks| {
        (callbacks.create)(guid, script.class_name.as_ptr(), script.class_name.len()) == 1
    })
}

pub(crate) fn remove_managed_proxy(guid: u64, entry: &'static str) {
    if !CALLBACKS
        .get()
        .is_some_and(|callbacks| (callbacks.remove)(guid) == 1)
    {
        reader::record_unimplemented(entry);
    }
}

#[derive(Default)]
struct CatalogOverrides<'a> {
    script_class: Option<&'a str>,
    script_unrefreshable: bool,
    realtime: bool,
    sim_pose: bool,
    rig: Option<Tgi>,
    outfit: Option<Tgi>,
    /// The key of the Model component. A null key leaves it without a model.
    model: Option<Tgi>,
    /// The handle of a finished model, which replaces the key.
    ready_model: Option<u32>,
    /// The table of the Slot component. A null key leaves it without one.
    slots: Option<Option<Tgi>>,
}

// Component lookups use the same folded FNV-1 ID as catalog properties.
// Only the name is folded. Class names are case sensitive.
pub(crate) fn override_id(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

impl<'a> CatalogOverrides<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        // An omitted array and an empty array both skip the property reader.
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        const SCRIPT_CLASS: u32 = 0xbe0e_9060;
        const SCRIPT_UNREFRESHABLE: u32 = 0x4a7d_8096;
        const RUNS_IN_REALTIME: u32 = 0xf084_b899;
        const SIM_POSE_PROCESSING: u32 = 0x23a1_5647;
        const RIG_KEY: u32 = 0x8415_534a;
        const SIM_OUTFIT_KEY: u32 = 0xd290_37b8;
        const MODEL_KEY: u32 = 0xa6e5_f629;
        const MODEL_POINTER: u32 = 0x95ca_0562;
        const CAN_HAVE_FUR: u32 = 0xc9b2_ec36;
        const SLOT_KEY: u32 = 0x9e2a_3b0e;
        let mut args = Self::default();
        let mut fur = false;
        for parameter in object_overrides::parse(bytes)? {
            match (override_id(parameter.key), parameter.value) {
                (SCRIPT_CLASS, Value::String(class)) if args.script_class.is_none() => {
                    args.script_class = Some(class);
                }
                // Script tests for the typed property, even when its payload is zero.
                (SCRIPT_UNREFRESHABLE, Value::Integer(_)) if !args.script_unrefreshable => {
                    args.script_unrefreshable = true;
                }
                (RUNS_IN_REALTIME, Value::Integer(_)) if !args.realtime => args.realtime = true,
                (SIM_POSE_PROCESSING, Value::Integer(_)) if !args.sim_pose => args.sim_pose = true,
                (RIG_KEY, Value::Resource(key)) if args.rig.is_none() => args.rig = Some(key),
                (SIM_OUTFIT_KEY, Value::Resource(key)) if args.outfit.is_none() => {
                    args.outfit = Some(key);
                }
                (MODEL_KEY, Value::Resource(key)) if args.model.is_none() => {
                    args.model = Some(key);
                }
                (MODEL_POINTER, Value::Integer(handle)) if args.ready_model.is_none() => {
                    args.ready_model = Some(handle);
                }
                (CAN_HAVE_FUR, Value::Integer(_)) if !fur => fur = true,
                (SLOT_KEY, Value::Resource(key)) if args.slots.is_none() => {
                    let table = Some(key).filter(|key| key.instance != 0);
                    ensure!(
                        table.map_or(true, |key| key.type_id == oh_formats::lot::RSLT_TYPE),
                        "invalid slot table {key}"
                    );
                    args.slots = Some(table);
                }
                _ => anyhow::bail!(
                    "unsupported or duplicate catalog override {}",
                    parameter.key
                ),
            }
        }
        // The property chooses the scene node that loads a model by its key.
        // A finished model brings its fur, so nothing is left to choose.
        ensure!(
            !fur || args.ready_model.is_some_and(|handle| handle != 0),
            "unsupported catalog override canHaveFur without a finished model"
        );
        Ok(args)
    }

    /// The script of a Script component, unless its class name is empty.
    fn script(&self, catalog_class: Option<&str>) -> Option<reader::CreatedScript> {
        let class = self
            .script_class
            .or(catalog_class)
            .filter(|class| !class.is_empty())?;
        Some(reader::CreatedScript {
            class_name: class.into(),
            allow_catalog_class_update: !self.script_unrefreshable,
        })
    }
}

fn create_object(key: Tgi, bytes: &[u8]) -> std::result::Result<Option<u64>, CreateFailure> {
    let overrides = CatalogOverrides::parse(bytes).map_err(|error| CreateFailure {
        stage: "overrides",
        error,
        class: None,
        outfit: None,
        rig: None,
    })?;
    create_catalog(key, overrides, None)
}

/// Makes the native part of an object of a content package.
/// [`start_imported`] or [`discard`] ends the import.
pub(crate) fn import_object(
    id: u64,
    key: Tgi,
    script_class: Option<&str>,
    outfit: Option<Tgi>,
) -> Option<Prepared> {
    let overrides = CatalogOverrides {
        script_class,
        outfit,
        ..Default::default()
    };
    prepare_staged(key, overrides, Some(id)).ok().flatten()
}

/// Creates the native part of a catalog object alone, for tests without Mono.
#[cfg(test)]
pub(crate) fn create_without_script(key: Tgi) -> Option<u64> {
    const ID: u64 = 0xF000_0000_0001_4000;
    let made = import_object(ID, key, None, None)?;
    reader::stage_without_script(made.object).ok()?;
    Some(ID)
}

/// Starts the script of an imported object. An object whose script does not
/// start leaves the world.
pub(crate) fn start_imported(prepared: Prepared) -> bool {
    let object = prepared.object;
    if prepared
        .script
        .as_ref()
        .is_some_and(|script| !create_clone_proxy(object.guid, script))
    {
        discard(prepared);
        return false;
    }
    let published = reader::publish_object(object);
    if !published && prepared.script.is_some() {
        remove_managed_proxy(object.guid, "Simulator_CreateObjectImpl");
    }
    published
}

/// Takes an object whose script did not start out of the world. It has no
/// proxy to retire, but it can already hold other objects.
pub(crate) fn discard(prepared: Prepared) {
    if reader::stage_without_script(prepared.object).is_ok() {
        destroy(prepared.object.guid);
    }
}

/// An object whose native part is complete. Its script has not started.
pub(crate) struct Prepared {
    object: reader::StagedObject,
    script: Option<reader::CreatedScript>,
}

impl Prepared {
    pub(crate) fn id(&self) -> u64 {
        self.object.guid
    }
}

/// A refused creation: the check that refused it and the cause.
struct CreateFailure {
    stage: &'static str,
    error: anyhow::Error,
    class: Option<String>,
    outfit: Option<Tgi>,
    rig: Option<Tgi>,
}

impl CreateFailure {
    /// One diagnostic line with the catalog key and the creation inputs.
    fn line(&self, key: Tgi, overrides: usize) -> String {
        let key_or_dash = |key: Option<Tgi>| key.map_or_else(|| "-".into(), |key| key.to_string());
        format!(
            "CREATE_FAIL key={key} stage={} overrides={overrides} class={} outfit={} rig={} error={:#}",
            self.stage,
            self.class.as_deref().unwrap_or("-"),
            key_or_dash(self.outfit),
            key_or_dash(self.rig),
            self.error
        )
    }
}

/// Names the check whose error refuses the creation.
fn at(stage: &'static str) -> impl FnOnce(anyhow::Error) -> (&'static str, anyhow::Error) {
    move |error| (stage, error)
}

fn create_catalog(
    key: Tgi,
    overrides: CatalogOverrides<'_>,
    reserved: Option<u64>,
) -> std::result::Result<Option<u64>, CreateFailure> {
    let (class, outfit, rig) = (
        overrides.script_class.map(str::to_owned),
        overrides.outfit,
        overrides.rig,
    );
    create_staged(key, overrides, reserved).map_err(|(stage, error)| CreateFailure {
        stage,
        error,
        class,
        outfit,
        rig,
    })
}

fn create_staged(
    key: Tgi,
    overrides: CatalogOverrides<'_>,
    reserved: Option<u64>,
) -> std::result::Result<Option<u64>, (&'static str, anyhow::Error)> {
    match prepare_staged(key, overrides, reserved)? {
        Some(prepared) => start(key, prepared),
        None => Ok(None),
    }
}

fn prepare_staged(
    key: Tgi,
    overrides: CatalogOverrides<'_>,
    reserved: Option<u64>,
) -> std::result::Result<Option<Prepared>, (&'static str, anyhow::Error)> {
    if key.type_id != types::OBJD {
        return Err(at("catalog_key")(anyhow::anyhow!(
            "unsupported object catalog key {key}"
        )));
    }
    let Some(catalog) = catalog_resource(key).map_err(at("objd"))? else {
        return Ok(None);
    };
    let objk = objd::parse(&catalog)
        .map_err(anyhow::Error::from)
        .and_then(|objd| {
            objd.model_link
                .filter(|key| key.type_id == types::OBJK)
                .context("catalog object has no OBJK link")
        })
        .map_err(at("objd"))?;
    // The original makes no object from an entry whose OBJK is absent.
    let Some(object_key) = catalog_resource(objk).map_err(at("objk"))? else {
        return Ok(None);
    };
    prepare_from_objk(key, &object_key, overrides, reserved)
}

/// Builds the object `key` from its OBJK, which lists the components.
fn prepare_from_objk(
    key: Tgi,
    object_key: &[u8],
    overrides: CatalogOverrides<'_>,
    reserved: Option<u64>,
) -> std::result::Result<Option<Prepared>, (&'static str, anyhow::Error)> {
    let class = objd::parse_objk_script_class(object_key)
        .map_err(anyhow::Error::from)
        .map_err(at("objk"))?;
    // Only the OBJK list gives an object a Script component. A script class
    // in the creation data is a property, which other components ignore.
    // OpenHood also gives an imported object the script named in its stream
    // or, without one, in the catalog. What the original does there is not
    // established.
    let has_script = objd::objk_has_component(object_key, SCRIPT_COMPONENT)
        .map_err(|e| at("components")(e.into()))?;
    let script = overrides
        .script(class)
        .filter(|_| has_script || reserved.is_some());
    match (&script, reserved) {
        (Some(_), None) if CALLBACKS.get().is_none() => {
            return Err(at("factory")(anyhow::anyhow!(
                "managed object factory is unavailable"
            )));
        }
        // The original destroys an object whose Script component has no script.
        (None, None) if has_script => return Ok(None),
        _ => {}
    }
    // An import restores component properties from its own stream. Lighting has
    // none there: it starts as the catalog makes it.
    let (mut model, mut receivers, mut components) = catalog_parts(
        object_key,
        overrides.realtime,
        overrides.sim_pose,
        overrides.rig,
    )
    .map_err(at("components"))?;
    receivers.stays_afar = crate::catalog_products::object_entry(key)
        .is_some_and(|object| crate::catalog_products::stays_with_distance_model(&object));
    // Transform implies Slot, and so does the property itself.
    if let Some(table) = overrides.slots {
        model.slots = Some(table);
    }
    let mut drawn = model.visual;
    // A finished model comes without a key: the component keeps its initial
    // box, and the scene draws the model at once.
    let ready = overrides
        .ready_model
        .filter(|&handle| handle != 0 && model.appearance.material.is_some())
        .map(|handle| {
            crate::sim_builder::model::lookup(handle)
                .with_context(|| format!("no finished model {handle:08X}"))
        })
        .transpose()
        .map_err(at("model"))?;
    let model_key = if ready.is_some() {
        Some(Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        })
    } else {
        overrides
            .model
            .filter(|_| model.appearance.material.is_some())
    };
    if let Some(key) = model_key {
        drawn = Some(key).filter(|key| key.instance != 0);
        override_model(&mut model.appearance, drawn).map_err(at("components"))?;
    }
    // Creation data overrides properties only on components that receive it.
    // A failure proxy, for example, can receive the original Sim arguments.
    let sim = if objd::objk_has_component(object_key, SIM_COMPONENT)
        .map_err(|e| at("components")(e.into()))?
    {
        Some(reader::CreatedSim {
            rig: overrides.rig,
            // Both come from one property list, the creation data first.
            // An import has the outfit of its own stream.
            outfit: match overrides.outfit {
                None if reserved.is_none() => objd::parse_objk_sim_outfit_key(object_key)
                    .map_err(|e| at("components")(e.into()))?,
                outfit => outfit,
            },
            animation: overrides.rig.is_some()
                || objd::objk_has_component(object_key, ANIMATION_COMPONENT)
                    .map_err(|e| at("components")(e.into()))?,
            steering: model.steering,
            model: model.appearance.material.is_some(),
            sacs: components.sacs,
            physics: receivers.physics,
        })
    } else {
        None
    };
    if sim.is_some() {
        components = reader::CatalogAnimation::default();
    }
    let object = reader::stage_import(key, model, components, reserved).map_err(at("stage"))?;
    if let Some(ready) = ready {
        reader::give_model(object, ready);
    }
    let staged = match &script {
        Some(script) => reader::stage_script(object, script.clone()),
        None => reader::stage_without_script(object),
    };
    if let Err(error) = staged {
        reader::rollback_object(object);
        return Err(at("script")(error));
    }
    if let Some(sim) = sim {
        if let Err(error) = reader::stage_sim(object, sim) {
            reader::rollback_object(object);
            return Err(at("sim")(error.context("creating Sim components")));
        }
    }
    if let Err(error) = reader::scene_entry::configure(object, receivers) {
        reader::rollback_object(object);
        return Err(at("scene")(error.context("binding the scene receivers")));
    }
    let materials = match drawn {
        Some(key) => catalog_materials(key).ok(),
        // No model has no variants, which is not the same as unread ones.
        None => model_key.map(|_| no_variants()),
    };
    if let Some(materials) = materials {
        reader::bind_catalog_materials(object, materials);
    }
    Ok(Some(Prepared { object, script }))
}

/// Runs the script of a new object and shows the object to the world.
fn start(
    key: Tgi,
    Prepared { object, script }: Prepared,
) -> std::result::Result<Option<u64>, (&'static str, anyhow::Error)> {
    if script
        .as_ref()
        .is_some_and(|s| !create_clone_proxy(object.guid, s))
    {
        reader::rollback_object(object);
        return Ok(None);
    }
    if reader::publish_object(object) {
        return Ok(Some(object.guid));
    }
    if script.is_some() {
        remove_managed_proxy(object.guid, "Simulator_CreateObjectImpl");
    }
    reader::rollback_object(object);
    Err(at("publish")(anyhow::anyhow!(
        "object scope changed while creating {key}"
    )))
}

/// Gives the Model component the key from the creation data. The component
/// takes its bounds from the VPXY with the group and instance of the key and
/// keeps its initial box without one. The slots, rig, footprint and lighting
/// come from the model the catalog names, so the caller leaves them alone.
fn override_model(appearance: &mut Appearance, key: Option<Tgi>) -> Result<()> {
    appearance.model_source = key;
    let proxy = key.map(|key| Tgi {
        type_id: types::VPXY,
        ..key
    });
    if let Some(proxy) = proxy {
        if let Some((found, bytes)) = find_saved_or_catalog(proxy)? {
            objd::parse_vpxy_bounds(&bytes).with_context(|| format!("model bounds {found}"))?;
            appearance.bounds_source = Some(found);
            return Ok(());
        }
    }
    // A null source keeps the queries off the bounds of the catalog model.
    appearance.bounds_source = Some(Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    });
    appearance.saved_model_bounds = Some(ModelBounds {
        proxy_state: 0,
        corners: reader::INITIAL_MODEL_BOUNDS,
    });
    Ok(())
}

/// Catalog construction and scriptless JAZZ props use the same OBJK components.
pub(super) fn catalog_parts(
    object_key: &[u8],
    realtime: bool,
    sim_pose: bool,
    rig: Option<Tgi>,
) -> Result<(
    reader::CatalogModel,
    reader::scene_entry::Receivers,
    reader::CatalogAnimation,
)> {
    let visual = objd::parse_objk(object_key)?;
    let has_transform = objd::objk_has_component(object_key, TRANSFORM_COMPONENT)?;
    // Every Transform implies Slot. A typed slotKey also requests the
    // component, even when the property explicitly suppresses the table.
    let slots = match objd::parse_objk_slot_key(object_key)? {
        Some(key) => {
            ensure!(
                key.map_or(true, |key| key.type_id == oh_formats::lot::RSLT_TYPE),
                "invalid catalog slot key {key:?}"
            );
            Some(key)
        }
        None if has_transform || objd::objk_has_component(object_key, SLOT_COMPONENT)? => {
            Some(catalog_visual_resource(visual, oh_formats::lot::RSLT_TYPE)?)
        }
        None => None,
    };
    let has_model = objd::objk_has_component(object_key, 0x2954_E734)?;
    let steering = objd::objk_has_component(object_key, STEERING_COMPONENT)?
        .then(|| steering_kind(objd::parse_objk_steering_instance(object_key)?))
        .transpose()?;
    let sacs = objd::objk_has_component(object_key, 0x3AE9_A8E7)?;
    let mut receivers = reader::scene_entry::Receivers {
        realtime,
        sim_pose,
        physics: objd::objk_has_component(object_key, 0x1A8F_EB14)?,
        audio: objd::objk_has_component(object_key, 0x3FC4_0859)?,
        effect: objd::objk_has_component(object_key, 0x80D9_1E9E)?,
        tree: objd::objk_has_component(object_key, 0xC602_CD31)?,
        allow_hiding: objd::parse_objk_allows_hiding(object_key)?.unwrap_or(true),
        // An entry that ends before this byte leaves the ordinary kind.
        model_flags: match objd::parse_objk_visibility(object_key).unwrap_or(0) {
            1 if has_model => 1 << 31,
            2 if has_model => 1 << 30,
            _ => 0,
        },
        lite: None,
        stays_afar: false,
    };
    // The visual state descriptor tests Effect, Model and Script.
    let has_visual = has_model
        || receivers.effect
        || objd::objk_has_component(object_key, SCRIPT_COMPONENT)?
        || objd::objk_has_component(object_key, 0x50B3_D17C)?;
    // The Model component takes its key from the OBJK `modelKey`. The one of
    // a Sim has none. That is known for the Sims the game saved, which all
    // have a null key, and assumed for a Sim created in play.
    let sim = objd::objk_has_component(object_key, SIM_COMPONENT)?;
    let appearance = oh_world::native_objects::appearance::Appearance {
        model_source: visual.filter(|_| has_model && !sim),
        ..oh_world::native_objects::appearance::Appearance::from_catalog(has_model, has_visual)
    };
    let vpxy = match visual.filter(|key| key.type_id == types::VPXY) {
        Some(key) => saved_or_catalog(key)?,
        None => None,
    };
    let footprint = catalog_footprint(object_key, vpxy.as_deref())?;
    receivers.lite = vpxy.as_deref().and_then(model_lite);
    // The OBJK list requests Animation, and so does a rig, from the creation
    // data or from the model: most catalog entries, books and newspapers among
    // them, leave the component out of the list. An explicit rig wins. A null
    // key leaves Animation present without a rig. A Sim resolves its rig
    // separately against the active outfit.
    let animation_rig = if sim {
        None
    } else {
        match (rig, vpxy.as_deref()) {
            (Some(key), _) => Some((key.type_id == types::RIG).then_some(key)),
            (None, Some(vpxy)) => objd::parse_vpxy_references(vpxy)?
                .into_iter()
                .map(|reference| reference.key)
                .find(|key| key.type_id == types::RIG)
                .map(Some),
            (None, None) => None,
        }
        .or(objd::objk_has_component(object_key, ANIMATION_COMPONENT)?.then_some(None))
    };
    Ok((
        reader::CatalogModel {
            visual,
            slots,
            footprint,
            has_transform,
            appearance,
            steering,
            lighting: if objd::objk_has_component(object_key, LIGHTING_COMPONENT)? {
                Some(true)
            } else {
                catalog_model_lighting(visual)
            },
        },
        receivers,
        reader::CatalogAnimation {
            sacs,
            animation_rig,
        },
    ))
}

/// Steering type that a catalog Steering component takes from the OBJK
/// `steeringInstance` name. A component without the name has type 0.
fn steering_kind(instance: Option<&str>) -> Result<u32> {
    Ok(match instance {
        None => 0,
        Some("Sim" | "GameSim" | "AnimatedBoat") => 1,
        Some("Car") => 2,
        Some("Bicycle") => 3,
        Some("Paddleboat") => 4,
        Some("Rail") => 5,
        Some(other) => anyhow::bail!("unsupported steering instance {other}"),
    })
}

pub(super) fn catalog_materials(
    visual: Tgi,
) -> Result<oh_world::native_objects::appearance::CatalogMaterials> {
    // The player's package mount is immutable for the life of this host.
    static MODELS: OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<Tgi, oh_world::native_objects::appearance::CatalogMaterials>,
        >,
    > = OnceLock::new();
    let mut cache = MODELS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| anyhow::anyhow!("catalog model cache poisoned"))?;
    if let Some(bindings) = cache.get(&visual) {
        return Ok(bindings.clone());
    }
    let bindings = read_model_bindings(visual, catalog_resource)?;
    cache.insert(visual, bindings.clone());
    Ok(bindings)
}

/// The resource a lookup of `key` opens in the save or the player's
/// packages, by the resource manager's rule: the exact key in either, else
/// its paired key.
pub(super) fn saved_or_catalog(key: Tgi) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
    Ok(find_saved_or_catalog(key)?.map(|(_, data)| data))
}

/// Whether [`saved_or_catalog`] finds a resource, without reading it.
pub(super) fn saved_or_catalog_exists(key: Tgi) -> Result<bool> {
    let vfs = player_vfs()?;
    Ok(crate::manager_key::candidates(key)
        .into_iter()
        .any(|key| crate::save_resource_scope::contains(&key) || vfs.get(&key).is_some()))
}

/// Whether [`saved_or_catalog`] has data for `key`, without decoding it.
#[cfg(native_stubs)]
pub(super) fn saved_or_catalog_has_data(key: Tgi) -> Result<bool> {
    has_data(key, crate::save_resource_scope::contains, player_vfs)
}

/// Whether [`catalog_resource`] has data for `key`, without decoding it.
#[cfg(native_stubs)]
pub(super) fn catalog_has_data(key: Tgi) -> Result<bool> {
    has_data(key, |_| false, player_vfs)
}

/// A key that the winning package only marks as removed has no data.
#[cfg(native_stubs)]
fn has_data<'a>(
    key: Tgi,
    saved: impl Fn(&Tgi) -> bool,
    player: impl Fn() -> Result<&'a oh_vfs::Vfs>,
) -> Result<bool> {
    for key in crate::manager_key::candidates(key) {
        if saved(&key) {
            return Ok(true);
        }
        let vfs = player()?;
        if let Some(entry) = vfs.get(&key) {
            return Ok(!vfs.is_removed(&entry)?);
        }
    }
    Ok(false)
}

/// [`saved_or_catalog`] with the key the resource was found under.
pub(super) fn find_saved_or_catalog(
    key: Tgi,
) -> Result<Option<(Tgi, std::borrow::Cow<'static, [u8]>)>> {
    for key in crate::manager_key::candidates(key) {
        if let Some(data) =
            crate::save_resource_scope::with_resource(&key, |bytes| Ok(bytes.to_vec()))?
        {
            return Ok(Some((key, std::borrow::Cow::Owned(data))));
        }
        // A package that has the key ends the search, even without a stream.
        let vfs = player_vfs()?;
        if let Some(entry) = vfs.get(&key) {
            return Ok(read_stream(vfs, &entry)?.map(|data| (key, data)));
        }
    }
    Ok(None)
}

/// Whether [`find_saved_or_catalog`] would find `key`.
fn stored(key: Tgi, saved: impl Fn(&Tgi) -> bool, player: Option<&oh_vfs::Vfs>) -> bool {
    crate::manager_key::present(key, |key| {
        saved(key) || player.is_some_and(|vfs| vfs.get(key).is_some())
    })
}

/// Whether playback would find the clip in the save or the player's
/// packages, user content included. `None` before the game lookup is ready.
pub(super) fn clip_exists(key: Tgi) -> Option<bool> {
    // The player's packages contain the installed ones, which are mounted.
    let installed = crate::resources::installed_resource_exists(&key)?;
    Some(installed || stored(key, crate::save_resource_scope::contains, player_vfs().ok()))
}

/// The sets of an object that draws no meshes.
fn no_variants() -> CatalogMaterials {
    CatalogMaterials {
        materials: Default::default(),
        geometry: Default::default(),
        base_geometry: Default::default(),
    }
}

/// The material and geometry sets of a model. A plant, a proxy that is not
/// in the packages and one that names no model draw no meshes, so they have
/// none: the scene of TS3W then has nothing to change and reports nothing.
pub(super) fn read_model_bindings<'a>(
    visual: Tgi,
    read: impl Fn(Tgi) -> Result<Option<std::borrow::Cow<'a, [u8]>>>,
) -> Result<oh_world::native_objects::appearance::CatalogMaterials> {
    let model = if visual.type_id == types::MODL {
        visual
    } else {
        if visual.type_id == oh_formats::speedtree::SPT {
            return Ok(no_variants());
        }
        ensure!(
            visual.type_id == types::VPXY,
            "unsupported model resource {visual}"
        );
        let Some(data) = read(visual)? else {
            return Ok(no_variants());
        };
        let links = objd::parse_vpxy(&data)?;
        let mut models = links.iter().filter(|link| link.type_id == types::MODL);
        let Some(&model) = models.next() else {
            return Ok(no_variants());
        };
        ensure!(models.next().is_none(), "ambiguous model");
        model
    };
    let bytes = read(model)?.context("missing MODL")?;
    let graph = oh_formats::rcol::parse(&bytes)?;
    let mut materials = Vec::new();
    let mut geometry = Vec::new();
    let mut base_geometry = Vec::new();
    for lod in graph.lods()? {
        let external;
        let child;
        let source = if lod.is_external() {
            external = read(lod.target)?.context("missing external MLOD")?;
            child = oh_formats::rcol::parse(&external)?;
            &child
        } else {
            &graph
        };
        geometry.extend(source.geometry_variants_for(lod.target)?);
        base_geometry.extend(source.base_geometry_for(lod.target)?);
        materials.extend(source.material_variants_for(lod.target)?);
    }
    Ok(oh_world::native_objects::appearance::CatalogMaterials {
        materials: materials.into(),
        geometry: geometry.into(),
        base_geometry: base_geometry.into(),
    })
}

/// The resource a lookup of `key` opens in the player's packages: under the
/// key or, when no package has it, under its paired key.
pub(super) fn catalog_resource(key: Tgi) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
    let vfs = player_vfs()?;
    let Some(entry) = vfs.find(&key) else {
        return Ok(None);
    };
    read_stream(vfs, &entry)
}

/// An index entry without a resource stream reads as no resource.
fn read_stream(
    vfs: &'static oh_vfs::Vfs,
    entry: &oh_vfs::ResourceRef,
) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
    match vfs.read(entry) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if matches!(
                error.downcast_ref::<oh_dbpf::DbpfError>(),
                Some(oh_dbpf::DbpfError::NoResourceStream(_))
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Catalog creation also adds Lighting when the OBJK `modelKey` VPXY
/// references a LITE resource. `None` when that cannot be read: a model
/// that is not a VPXY, or a missing or unreadable VPXY.
fn catalog_model_lighting(visual: Option<Tgi>) -> Option<bool> {
    let Some(visual) = visual else {
        return Some(false);
    };
    if visual.type_id != types::VPXY {
        return None;
    }
    model_lighting(&catalog_resource(visual).ok()??)
}

fn model_lighting(vpxy: &[u8]) -> Option<bool> {
    let references = objd::parse_vpxy_references(vpxy).ok()?;
    Some(references.iter().any(|r| r.key.type_id == LITE))
}

fn model_lite(vpxy: &[u8]) -> Option<Tgi> {
    let references = objd::parse_vpxy_references(vpxy).ok()?;
    let mut keys = references.into_iter().map(|reference| reference.key);
    keys.find(|key| key.type_id == LITE)
}

/// The placement and slot area resources of the Footprint component, or
/// `None` without the component. The OBJK component list requests it, and so
/// does either resource, from an OBJK property or from the model. A property
/// wins over the model, and the first area resource of the model wins over
/// the others.
fn catalog_footprint(object_key: &[u8], vpxy: Option<&[u8]>) -> Result<Option<[Option<Tgi>; 2]>> {
    let mut keys = objd::parse_objk_footprint_keys(object_key)?;
    if let Some(vpxy) = vpxy {
        let areas = objd::parse_vpxy_references(vpxy)?
            .into_iter()
            .map(|reference| reference.key)
            .find(|key| key.type_id == oh_formats::footprint::TYPE_ID);
        keys = [
            keys[0].or(areas),
            keys[1].or(objd::parse_vpxy_slot_footprint(vpxy)?),
        ];
    }
    let listed = objd::objk_has_component(object_key, FOOTPRINT_COMPONENT)?;
    Ok((listed || keys != [None; 2]).then_some(keys))
}

fn catalog_visual_resource(visual: Option<Tgi>, type_id: u32) -> Result<Option<Tgi>> {
    let Some(visual) = visual.filter(|key| key.type_id == types::VPXY) else {
        return Ok(None);
    };
    model_resource(player_vfs()?, visual, type_id)
}

/// The first resource of the type the VPXY `visual` references.
fn model_resource(vfs: &oh_vfs::Vfs, visual: Tgi, type_id: u32) -> Result<Option<Tgi>> {
    let Some(resource) = vfs.find(&visual) else {
        return Ok(None);
    };
    let references = objd::parse_vpxy_references(&vfs.read(&resource)?)?;
    Ok(references
        .into_iter()
        .find(|reference| reference.key.type_id == type_id)
        .map(|reference| reference.key))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A plant and an object whose proxy is in no package draw no meshes. A
    /// script may still set a material on them; an unread model stays an error.
    #[test]
    fn an_object_that_draws_no_meshes_has_no_material_sets() -> Result<()> {
        let key = |type_id| Tgi {
            type_id,
            group: 1,
            instance: 7,
        };
        for kind in [types::VPXY, oh_formats::speedtree::SPT] {
            let sets = read_model_bindings(key(kind), |_| Ok(None))?;
            assert!(sets.materials.is_empty() && sets.geometry.is_empty());
        }
        let broken = |_| Ok(Some(std::borrow::Cow::Borrowed(&b"?"[..])));
        assert!(read_model_bindings(key(types::VPXY), broken).is_err());
        assert!(read_model_bindings(key(types::OBJD), |_| Ok(None)).is_err());
        Ok(())
    }

    #[test]
    fn a_clip_only_in_the_players_packages_is_present() -> Result<()> {
        let clip = |group, instance| Tgi {
            type_id: types::CLIP,
            group,
            instance,
        };
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("mod.package");
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(clip(0x0800_0000, 1), b"clip", false)?;
        std::fs::write(&path, writer.finish()?)?;
        let player = oh_vfs::Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        let saved = |key: &Tgi| *key == clip(0, 2);
        assert!(stored(clip(0x0800_0000, 1), saved, Some(&player)));
        // The paired group finds it too, as reading the clip does.
        assert!(stored(clip(0, 1), saved, Some(&player)));
        assert!(stored(clip(0, 2), saved, Some(&player)));
        assert!(!stored(clip(0, 3), saved, Some(&player)));
        assert!(!stored(clip(0, 1), saved, None));
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_resource_that_a_patch_removed_has_no_data() -> Result<()> {
        let image = |group, instance| Tgi {
            type_id: types::DDS,
            group,
            instance,
        };
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game.package");
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(image(0, 1), b"image", true)?;
        writer.add(image(0, 2), b"image", true)?;
        std::fs::write(&game, writer.finish()?)?;
        let patch = temp.path().join("patch.package");
        let marker = crate::object_audio::tests::marker_package(image(0, 2))?;
        std::fs::write(&patch, marker)?;
        let sources = vec![oh_vfs::Source::new(game, 0), oh_vfs::Source::new(patch, 1)];
        let vfs = oh_vfs::Vfs::new(sources)?;
        let found = |key| has_data(key, |key| *key == image(0, 3), || Ok(&vfs));
        assert!(found(image(0, 1))?);
        assert!(!found(image(0, 2))?);
        assert!(found(image(0, 3))?);
        assert!(!found(image(0, 4))?);
        Ok(())
    }

    /// An OBJK with the given components and text properties and no keys.
    pub(crate) fn objk(components: &[u32], properties: &[(&str, &str)]) -> Vec<u8> {
        let mut data = 7_u32.to_le_bytes().to_vec();
        data.resize(12, 0);
        data.push(components.len() as u8);
        data.extend(components.iter().flat_map(|c| c.to_le_bytes()));
        data.push(properties.len() as u8);
        for (name, value) in properties {
            data.extend((name.len() as u32).to_le_bytes());
            data.extend(name.as_bytes());
            data.push(0);
            data.extend((value.len() as u32).to_le_bytes());
            data.extend(value.as_bytes());
        }
        let offset = data.len() as u32 - 8;
        data[4..8].copy_from_slice(&offset.to_le_bytes());
        data
    }

    /// An OBJK with the given components and one property that names `key`.
    pub(crate) fn objk_naming(components: &[u32], name: &str, key: Tgi) -> Vec<u8> {
        let mut body = vec![components.len() as u8];
        body.extend(components.iter().flat_map(|c| c.to_le_bytes()));
        body.push(1);
        body.extend((name.len() as u32).to_le_bytes());
        body.extend(name.as_bytes());
        body.push(1);
        body.extend(0_u32.to_le_bytes());
        let mut data = 7_u32.to_le_bytes().to_vec();
        data.extend((4 + body.len() as u32).to_le_bytes());
        data.extend(20_u32.to_le_bytes());
        data.extend(body);
        data.extend(1_u32.to_le_bytes());
        data.extend(key.type_id.to_le_bytes());
        data.extend(key.group.to_le_bytes());
        data.extend(key.instance.to_le_bytes());
        data
    }

    /// Creation data with resource properties.
    pub(crate) fn creation_data(properties: &[(&str, Tgi)]) -> Vec<u8> {
        let mut bytes = (properties.len() as u32).to_le_bytes().to_vec();
        for &(name, key) in properties {
            entry(&mut bytes, name.as_bytes(), key);
        }
        bytes
    }

    fn create_from_objk(
        key: Tgi,
        objk: &[u8],
        overrides: CatalogOverrides<'_>,
        reserved: Option<u64>,
    ) -> std::result::Result<Option<u64>, (&'static str, anyhow::Error)> {
        match prepare_from_objk(key, objk, overrides, reserved)? {
            Some(prepared) => start(key, prepared),
            None => Ok(None),
        }
    }

    /// Creates the object of a catalog entry with this OBJK.
    pub(crate) fn create_entry(objk: &[u8], data: &[u8]) -> Result<Option<u64>> {
        create_from_objk(PROP, objk, CatalogOverrides::parse(data)?, None)
            .map_err(|(stage, error)| error.context(stage))
    }

    const PROP: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 9,
    };

    fn mount() -> Result<reader::SavedNativeReader> {
        reader::SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )
    }

    /// The object of a catalog entry without a Script component lives like
    /// any other native object. Only the script side does not know it.
    #[test]
    fn an_entry_without_a_script_component_makes_an_object_without_a_proxy() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let data = objk(&[TRANSFORM_COMPONENT, 0x1A8F_EB14, 0x2954_E734], &[]);
        let create = |overrides: CatalogOverrides<'_>, reserved| {
            create_from_objk(PROP, &data, overrides, reserved).map_err(|(_, error)| error)
        };
        let plain = create(Default::default(), None)?.context("no object")?;
        assert_eq!(reader::object_is_valid(plain), 1);
        // A script class in the call adds no Script component.
        let named = CatalogOverrides {
            script_class: Some("Sample"),
            ..Default::default()
        };
        let named = create(named, None)?.context("no object")?;
        let imported = create(Default::default(), Some(0x77_0010))?.context("no object")?;
        assert_eq!(imported, 0x77_0010);
        for guid in [plain, named, imported] {
            assert!(!reader::can_get_proxy(guid, true));
            assert!(!reader::can_get_proxy(guid, false));
            assert_eq!(reader::initialization_complete(guid), 1);
            assert_eq!(reader::object_manager_id(guid), 0);
            let position = [2., 0., 4.];
            assert_eq!(
                reader::add_object_to_managers(guid, 71, position, [0., 0., 1.]),
                1
            );
            assert_eq!(reader::object_manager_id(guid), 71);
            assert_eq!(reader::object_position(guid), position);
            disable_script(guid);
            assert_eq!(reader::object_is_valid(guid), 1);
            // There is no proxy to remove, so the missing callback is not used.
            destroy(guid);
            assert_eq!(reader::object_is_valid(guid), 0);
        }
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The Physics component of the catalog entry starts visible for sight.
    #[test]
    fn a_created_object_keeps_whether_sight_lines_see_it() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let solid = objk(&[TRANSFORM_COMPONENT, 0x1A8F_EB14], &[]);
        let solid = create_entry(&solid, &[])?.context("no object")?;
        assert_eq!(reader::visible_for_los(solid, None), 1);
        assert_eq!(reader::visible_for_los(solid, Some(false)), 1);
        assert_eq!(reader::visible_for_los(solid, None), 0);

        let bodiless = objk(&[TRANSFORM_COMPONENT], &[]);
        let bodiless = create_entry(&bodiless, &[])?.context("no object")?;
        assert_eq!(reader::visible_for_los(bodiless, None), 0);
        assert_eq!(reader::visible_for_los(bodiless, Some(false)), 1);
        assert_eq!(reader::visible_for_los(bodiless, Some(true)), 0);
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The simulator tables hold script objects only, so an object without a
    /// Script component is absent from them and from the queries over them.
    #[test]
    fn an_object_without_a_script_stays_out_of_the_simulator_tables() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let handle = world.handle();
        assert!(reader::begin_initialization(handle));
        assert!(reader::begin_pending_adds(handle));
        assert!(reader::set_publication_order(handle, &[]));
        let data = objk(&[TRANSFORM_COMPONENT, 0x2954_E734], &[]);
        let prop = create_entry(&data, &[])?.context("no object")?;
        assert_eq!(
            crate::simulator_table::with(handle, |tables| tables.contains(prop)),
            Some(false)
        );
        // The query would refuse an object it expects but cannot place.
        let any = std::ptr::NonNull::dangling().as_ptr();
        assert!(reader::query_all(any).is_null());
        assert_eq!(reader::count_all(any), 0);
        destroy(prop);
        assert_eq!(reader::object_is_valid(prop), 0);
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The original destroys an object whose Script component got no script.
    #[test]
    fn a_script_component_without_a_class_makes_no_object() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        for properties in [&[][..], &[("scriptClass", "")]] {
            let data = objk(&[TRANSFORM_COMPONENT, SCRIPT_COMPONENT], properties);
            let made = create_from_objk(PROP, &data, Default::default(), None)
                .map_err(|(_, error)| error)?;
            assert_eq!(made, None);
        }
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A model reference can name the group without the first expansion's
    /// bit while the packages hold the model only with it.
    #[test]
    fn a_model_under_its_paired_key_still_names_the_slots_and_the_rig() -> Result<()> {
        let key = |type_id, group, instance| Tgi {
            type_id,
            group,
            instance,
        };
        let rig = key(types::RIG, 0, 3);
        let slots = key(oh_formats::lot::RSLT_TYPE, 1, 4);
        // A VPXY that references both.
        let body = [2_u8, 1, 0, 0, 0, 0, 1, 1, 0, 0, 0];
        let mut data = b"VPXY".to_vec();
        for word in [4_u32, 4 + body.len() as u32, 36] {
            data.extend(word.to_le_bytes());
        }
        data.extend(body);
        data.extend(2_u32.to_le_bytes());
        for key in [rig, slots] {
            data.extend(key.type_id.to_le_bytes());
            data.extend(key.group.to_le_bytes());
            data.extend(key.instance.to_le_bytes());
        }
        let stored = 0x1234_5678_9abc;
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("model.package");
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(key(types::VPXY, 0x0800_0001, stored), &data, false)?;
        std::fs::write(&path, writer.finish()?)?;
        let vfs = oh_vfs::Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;
        for group in [0x0800_0001, 1] {
            let visual = key(types::VPXY, group, stored);
            assert_eq!(model_resource(&vfs, visual, types::RIG)?, Some(rig));
            assert_eq!(
                model_resource(&vfs, visual, oh_formats::lot::RSLT_TYPE)?,
                Some(slots)
            );
        }
        let absent = key(types::VPXY, 1, stored + 1);
        assert_eq!(model_resource(&vfs, absent, types::RIG)?, None);
        Ok(())
    }

    /// Whether a level of detail of the model has triangles.
    fn has_triangles(visual: Tgi) -> Result<bool> {
        let model = if visual.type_id == types::MODL {
            visual
        } else {
            let proxy = catalog_resource(visual)?.context("missing VPXY")?;
            let links = objd::parse_vpxy(&proxy)?;
            *links
                .iter()
                .find(|link| link.type_id == types::MODL)
                .context("VPXY without MODL")?
        };
        let bytes = catalog_resource(model)?.context("missing MODL")?;
        let graph = oh_formats::rcol::parse(&bytes)?;
        for lod in graph.lods()? {
            let mesh = graph.decode_lod(&lod, |key| catalog_resource(key).ok().flatten())?;
            if !mesh.indices.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The catalog decides whether views of other lots show a new object.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_plants_stay_in_the_views_of_other_lots_and_furniture_does_not() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        extern "system" fn no_parser(
            _: *const u8,
            _: usize,
            _: *const u16,
        ) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        // The catalog is mounted with the resources of the scripts.
        crate::resources::oh_xml_enable(Some(no_parser));
        let world = mount()?;
        // Furniture and the like, plants, and what a flag of the catalog keeps.
        let mut made = [0; 3];
        for entry in player_vfs()?.iter_type(types::OBJD) {
            let key = entry.tgi();
            let Some(record) = crate::catalog_products::object_entry(key) else {
                continue;
            };
            let stays = crate::catalog_products::stays_with_distance_model(&record);
            let kind = match (stays, record.build_categories & 0xE00 != 0) {
                (false, _) => 0,
                (true, true) => 1,
                (true, false) => 2,
            };
            if made[kind] == 10 {
                continue;
            }
            let Some(data) = catalog_resource(key)? else {
                continue;
            };
            let Some(objk) = objd::model_link(&data)?.map_or(Ok(None), catalog_resource)? else {
                continue;
            };
            // An import of an empty class needs no managed factory.
            let overrides = CatalogOverrides {
                script_class: Some(""),
                ..Default::default()
            };
            let Ok(Some(guid)) = create_from_objk(key, &objk, overrides, Some(0x5000)) else {
                continue;
            };
            assert_eq!(reader::scene_entry::stays_afar(guid), stays, "{key}");
            assert!(reader::destroy_dynamic(guid).is_some(), "{key}");
            assert!(!reader::scene_entry::stays_afar(guid), "{key}");
            made[kind] += 1;
            if made == [10; 3] {
                break;
            }
        }
        assert_eq!(made, [10; 3]);
        drop(world);
        Ok(())
    }

    /// A bunk bed makes its two footprint helpers from its own catalog entry
    /// with a null `modelKey`.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_bunk_beds_make_helpers_without_a_model() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let mut made = 0;
        for entry in player_vfs()?.iter_type(types::OBJD) {
            let key = entry.tgi();
            let Some(data) = catalog_resource(key)? else {
                continue;
            };
            let Some(objk) = objd::model_link(&data)?.map_or(Ok(None), catalog_resource)? else {
                continue;
            };
            if !objd::parse_objk_script_class(&objk)?.is_some_and(|class| class.contains("BunkBed"))
            {
                continue;
            }
            // An import of an empty class needs no managed factory.
            let create = |model, id| {
                let overrides = CatalogOverrides {
                    script_class: Some(""),
                    model,
                    ..Default::default()
                };
                create_from_objk(key, &objk, overrides, Some(id))
                    .map_err(|(stage, error)| error.context(stage))
            };
            let null = Tgi {
                type_id: 0,
                group: 0,
                instance: 0,
            };
            let bed = create(None, 0x77_0010)?.context("no bed")?;
            let helper = create(Some(null), 0x77_0011)?.context("no helper")?;
            let boxes = [bed, helper].map(reader::map_tag::object_box);
            assert_ne!(boxes[0], boxes[1], "{key}");
            let initial = [-0.5_f32, 0., -0.5, 0.5, 1., 0.5];
            assert_eq!(boxes[1].to_vec(), initial.map(f32::to_le_bytes).concat());
            // SetEnabledFootprints: the helper keeps the areas of the model
            // that the catalog names, and the script switches them all.
            let areas = catalog_parts(&objk, false, false, None)?.0.footprint;
            let state = crate::footprints::load_created(areas.context("no footprint")?)?;
            let names = state.and_then(|state| Some(state.primary_names()?.to_vec()));
            let names = names.context("no areas")?;
            assert!(!names.is_empty(), "{key}");
            for enabled in [false, true, false] {
                for &name in &names {
                    reader::footprints::enable(helper, name, enabled);
                    assert_eq!(
                        reader::footprints::is_enabled(helper, name),
                        i8::from(enabled)
                    );
                }
            }
            for guid in [bed, helper] {
                destroy(guid);
                assert_eq!(reader::object_is_valid(guid), 0);
            }
            made += 1;
        }
        eprintln!("bunk bed entries: {made}");
        assert!(made > 0);
        assert_eq!(world.unsupported_calls()?, Default::default());
        Ok(())
    }

    /// Another model in the creation data leaves the slots, the rig and the
    /// lights of the catalog model.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_lamps_keep_slots_rig_and_lights_under_another_model() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let mut made = 0;
        for entry in player_vfs()?.iter_type(types::OBJD) {
            let key = entry.tgi();
            let Some(data) = catalog_resource(key)? else {
                continue;
            };
            let Some(objk) = objd::model_link(&data)?.map_or(Ok(None), catalog_resource)? else {
                continue;
            };
            let Some(visual) = objd::parse_objk(&objk)?.filter(|key| key.type_id == types::VPXY)
            else {
                continue;
            };
            let has = |component| objd::objk_has_component(&objk, component);
            if !(has(0x2954_E734)? && has(0xEE17_C6AD)?)
                || has(0x2270_6EFA)?
                || catalog_model_lighting(Some(visual)) != Some(true)
            {
                continue;
            }
            let (Some(slots), Some(rig)) = (
                catalog_visual_resource(Some(visual), oh_formats::lot::RSLT_TYPE)?,
                catalog_visual_resource(Some(visual), types::RIG)?,
            ) else {
                continue;
            };
            // An object without a Script component needs no managed factory,
            // and an import would not read the lights.
            let mut unscripted = objk.to_vec();
            if has(SCRIPT_COMPONENT)? {
                let hash = SCRIPT_COMPONENT.to_le_bytes();
                let at = unscripted.windows(4).position(|word| word == hash);
                let at = at.context("no Script hash")?;
                unscripted[at..at + 4].copy_from_slice(&TRANSFORM_COMPONENT.to_le_bytes());
            }
            let other = Tgi {
                type_id: types::MODL,
                group: 1,
                instance: 77,
            };
            let overrides = CatalogOverrides {
                model: Some(other),
                ..Default::default()
            };
            let lamp = create_from_objk(key, &unscripted, overrides, None)
                .map_err(|(stage, error)| error.context(format!("{key} {stage}")))?
                .context("no lamp")?;
            assert_eq!(
                reader::model_links(lamp),
                Some((Some(slots), Some(rig), Some(1.))),
                "{key}"
            );
            destroy(lamp);
            made += 1;
            if made == 50 {
                break;
            }
        }
        eprintln!("lamps with slots and a rig: {made}");
        assert!(made > 0);
        assert_eq!(world.unsupported_calls()?, Default::default());
        Ok(())
    }

    /// Every installed entry without a Script component follows the calls the
    /// scripts make for a prop: create, place, fade, move and destroy.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn installed_scriptless_entries_make_usable_props() -> Result<()> {
        use oh_world::native_objects::appearance::Command;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _models = crate::sim_models::SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        extern "system" fn no_parser(
            _: *const u8,
            _: usize,
            _: *const u16,
        ) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        // The rig of a Sim template comes from the installed species table.
        // Another test in this process may have mounted it.
        crate::resources::oh_xml_enable(Some(no_parser));
        let world = mount()?;
        let _jobs = crate::sim_models::begin(world.handle(), []);
        let sim_count = || crate::sim_models::snapshot(world.handle(), |guid, _| Some(guid)).len();
        let (mut made, mut sims, mut missing) = (0, 0, 0);
        let (mut drawn, mut bare, mut unread) = (0, Vec::new(), Vec::new());
        let (mut refused, mut without_rig) = (Vec::new(), 0);
        for entry in player_vfs()?.iter_type(types::OBJD) {
            let key = entry.tgi();
            let Some(data) = catalog_resource(key)? else {
                continue;
            };
            let objk = objd::model_link(&data)?.map_or(Ok(None), catalog_resource)?;
            let Some(objk) = objk else {
                assert_eq!(create_pinned(key, &[]), 0);
                missing += 1;
                continue;
            };
            if objd::objk_has_component(&objk, SCRIPT_COMPONENT)? {
                assert!(objd::parse_objk_script_class(&objk)?.is_some(), "{key}");
                continue;
            }
            assert_eq!(objd::parse_objk_script_class(&objk)?, None, "{key}");
            if objd::objk_has_component(&objk, SIM_COMPONENT)? {
                // A Sim template names its outfit and takes the rig from it.
                let named = objd::parse_objk_sim_outfit_key(&objk)?.context("no outfit key")?;
                // An outfit may be stored under the paired group.
                let found = crate::resources::find_outfit(named)?;
                let guid = match create_object(key, &[]) {
                    Ok(guid) => guid.with_context(|| format!("no Sim for {key}"))?,
                    Err(failure) => {
                        // Without the outfit nothing names a rig.
                        assert_eq!((failure.stage, found), ("sim", None), "{key}");
                        assert_eq!((sim_count(), reader::created_count()), (0, 0));
                        refused.push(key);
                        continue;
                    }
                };
                assert!(!reader::can_get_proxy(guid, true));
                let outfit = reader::component_queries::outfit(guid);
                assert_eq!(
                    crate::resources::managed_key(outfit),
                    found.unwrap_or(named),
                    "{key}"
                );
                assert_eq!(sim_count(), 1);
                destroy(guid);
                assert_eq!(reader::object_is_valid(guid), 0);
                assert_eq!((sim_count(), reader::created_count()), (0, 0));
                sims += 1;
                continue;
            }
            match objd::parse_objk(&objk)?.map(has_triangles) {
                Some(Ok(true)) => drawn += 1,
                Some(Ok(false)) | None => bare.push(key),
                Some(Err(error)) => unread.push(format!("{key}: {error:#}")),
            }
            if objd::objk_has_component(&objk, 0xEE17_C6AD)?
                && catalog_visual_resource(objd::parse_objk(&objk)?, types::RIG)?.is_none()
            {
                without_rig += 1;
            }
            let guid = create_object(key, &[])
                .map_err(|failure| failure.error.context(failure.stage))?
                .with_context(|| format!("no object for {key}"))?;
            assert!(!reader::can_get_proxy(guid, true));
            let outside = [-20_000.; 3];
            assert_eq!(
                reader::add_object_to_managers(guid, 0, outside, [0., 0., 1.]),
                1
            );
            let fade = |target| {
                let command = Command::Opacity {
                    target,
                    duration: 0.,
                };
                reader::update_appearance(guid, Some(command), "World_ObjectSetOpacity")
            };
            fade(0.);
            reader::set_object_position(guid, [2., 0., 4.]);
            reader::set_object_forward(guid, [1., 0., 0.]);
            fade(1.);
            assert_eq!(reader::object_position(guid), [2., 0., 4.]);
            destroy(guid);
            assert_eq!(reader::object_is_valid(guid), 0);
            made += 1;
        }
        eprintln!("scriptless entries: made={made} sims={sims} missing_objk={missing}");
        eprintln!(
            "Sims without an installed outfit: {refused:?}\n\
             models: drawn={drawn} without_triangles={bare:?} unread={unread:?} \
             animated_without_rig={without_rig}"
        );
        assert!(made > 0);
        assert_eq!(world.unsupported_calls()?, Default::default());
        Ok(())
    }

    /// An OBJK with Transform and Steering components and an optional
    /// `steeringInstance` name, as the catalog factory reads it.
    pub(crate) fn steering_objk(instance: Option<&str>) -> Vec<u8> {
        let mut data = 7_u32.to_le_bytes().to_vec();
        data.resize(12, 0);
        data.push(2);
        data.extend(TRANSFORM_COMPONENT.to_le_bytes());
        data.extend(STEERING_COMPONENT.to_le_bytes());
        data.push(u8::from(instance.is_some()));
        if let Some(name) = instance {
            let key = "steeringInstance";
            data.extend((key.len() as u32).to_le_bytes());
            data.extend(key.as_bytes());
            data.push(3);
            data.extend((name.len() as u32).to_le_bytes());
            data.extend(name.as_bytes());
        }
        let offset = data.len() as u32 - 8;
        data[4..8].copy_from_slice(&offset.to_le_bytes());
        data
    }

    #[test]
    fn a_refused_creation_names_its_check_and_inputs() {
        let key = Tgi {
            type_id: 0x0319_E4F1,
            group: 2,
            instance: 3,
        };
        let outfit = Tgi {
            type_id: types::SIMO,
            group: 0,
            instance: 0x132D_22D8_FA34_CADA,
        };
        let overrides = CatalogOverrides {
            outfit: Some(outfit),
            ..Default::default()
        };
        let failure = create_catalog(key, overrides, Some(5)).unwrap_err();
        assert_eq!(failure.stage, "catalog_key");
        assert_eq!(
            failure.line(key, 12),
            "CREATE_FAIL key=0319E4F1:00000002:0000000000000003 stage=catalog_key overrides=12 \
             class=- outfit=025ED6F4:00000000:132D22D8FA34CADA rig=- \
             error=unsupported object catalog key 0319E4F1:00000002:0000000000000003"
        );
    }

    #[test]
    fn creation_data_names_without_an_established_effect_are_refused() {
        let key = Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        };
        for name in ["modelPtr", "canHaveFur", "footprintKey"] {
            let failure = create_object(PROP, &creation_data(&[(name, key)])).unwrap_err();
            assert_eq!(failure.stage, "overrides");
            assert!(failure.error.to_string().contains(name));
        }
        // Fur without a finished model would choose how its key is loaded.
        for model in [&[][..], &[("modelPtr", 0)]] {
            let mut numbers = vec![("canHaveFur", 1)];
            numbers.extend(model);
            let failure = create_object(PROP, &numbers_data(&numbers)).unwrap_err();
            assert_eq!(failure.stage, "overrides");
        }
    }

    fn numbers_data(numbers: &[(&str, u32)]) -> Vec<u8> {
        let mut bytes = (numbers.len() as u32).to_le_bytes().to_vec();
        for (name, value) in numbers {
            bytes.extend([2, name.len() as u8]);
            bytes.extend(name.as_bytes());
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    /// Creation data of the Sim that Create a Sim shows.
    pub(crate) fn preview_data(model: u32, slots: Tgi) -> Vec<u8> {
        let mut data = numbers_data(&[
            ("modelPtr", model),
            ("enableSimPoseProcessing", 1),
            ("animationRunsInRealtime", 1),
            ("canHaveFur", 1),
        ]);
        entry(&mut data, b"slotKey", slots);
        data[..4].copy_from_slice(&5_u32.to_le_bytes());
        data
    }

    #[test]
    fn the_slot_table_of_the_creation_data_replaces_the_one_of_the_model() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = mount()?;
        let table = Tgi {
            type_id: oh_formats::lot::RSLT_TYPE,
            group: 0,
            instance: 0x77,
        };
        let catalog = Tgi {
            instance: 0x88,
            ..table
        };
        let data = objk_naming(&[TRANSFORM_COMPONENT, 0x2954_E734], "slotKey", catalog);
        let null = Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        };
        for (given, expected) in [
            (None, Some(catalog)),
            (Some(table), Some(table)),
            (Some(null), None),
        ] {
            let given = given.map(|key| creation_data(&[("slotKey", key)]));
            let object = create_entry(&data, given.as_deref().unwrap_or_default())?;
            assert_eq!(
                reader::slot_table(object.context("no object")?),
                Some(expected)
            );
        }
        let wrong = Tgi {
            type_id: types::RIG,
            ..table
        };
        assert!(create_entry(&data, &creation_data(&[("slotKey", wrong)])).is_err());
        Ok(())
    }

    #[test]
    fn create_array_rejects_non_byte_input_and_preserves_the_callers_array() {
        use crate::native::safearray;
        let wrong = safearray::allocate(&[777_u16]).unwrap();
        // SAFETY: the test owns a valid descriptor of a different element type.
        unsafe {
            assert_eq!(create_from_array(1, 2, 3, wrong), 0);
            assert_eq!(safearray::read::<u16>(wrong), Some(Some(vec![777])));
            safearray::destroy(wrong);
        }
    }

    #[test]
    fn omitted_creation_data_uses_catalog_defaults_but_rejects_truncated_counts() {
        for data in [&[][..], &[0, 0, 0, 0]] {
            let args = CatalogOverrides::parse(data).unwrap();
            let script = args.script(Some("Catalog.Class")).unwrap();
            assert_eq!(&*script.class_name, "Catalog.Class");
            assert!(script.allow_catalog_class_update);
            assert!(args.rig.is_none() && args.outfit.is_none());
        }
        for len in 1..4 {
            assert!(CatalogOverrides::parse(&[0; 3][..len]).is_err());
        }
    }

    fn entry(bytes: &mut Vec<u8>, name: &[u8], value: Tgi) {
        bytes.extend([1, name.len() as u8]);
        bytes.extend(name);
        bytes.extend(value.instance.to_le_bytes());
        bytes.extend(value.group.to_le_bytes());
        bytes.extend(value.type_id.to_le_bytes());
    }

    #[test]
    fn slot_component_follows_transform_or_an_explicit_slot_key() -> Result<()> {
        for (component, property, expected) in [
            (TRANSFORM_COMPONENT, false, Some(None)),
            (SLOT_COMPONENT, false, Some(None)),
            (0, true, Some(None)),
            (0, false, None),
        ] {
            let mut data = 7_u32.to_le_bytes().to_vec();
            data.resize(12, 0);
            data.push(u8::from(component != 0));
            if component != 0 {
                data.extend(component.to_le_bytes());
            }
            data.push(u8::from(property));
            if property {
                data.extend(7_u32.to_le_bytes());
                data.extend(b"slotKey\x01");
                data.extend(u32::MAX.to_le_bytes());
            }
            let offset = data.len() as u32 - 8;
            data[4..8].copy_from_slice(&offset.to_le_bytes());
            assert_eq!(catalog_parts(&data, false, false, None)?.0.slots, expected);
        }
        Ok(())
    }

    #[test]
    fn catalog_animation_comes_from_the_objk_list_or_a_rig() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let [rigged, plain] = [5, 6].map(|id| key(types::VPXY, id));
        let [bones, other] = [7, 8].map(|id| key(types::RIG, id));
        let null = key(0, 0);
        // One reference, then the bounds and no slot area resource.
        let vpxy = |reference: Tgi| {
            let mut body = vec![1, 1, 0, 0, 0, 0, 2];
            body.resize(body.len() + 29, 0);
            let mut data = b"VPXY".to_vec();
            for word in [4, 4 + body.len() as u32, 20] {
                data.extend(word.to_le_bytes());
            }
            data.extend(body);
            for word in [1, reference.type_id, 0, reference.instance as u32, 0] {
                data.extend(word.to_le_bytes());
            }
            data
        };
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(rigged, &vpxy(bones), false)?;
        writer.add(plain, &vpxy(key(types::MODL, 7)), false)?;
        let package = oh_dbpf::Package::from_bytes(writer.finish()?)?;
        let _mount = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;

        let listed: &[u32] = &[ANIMATION_COMPONENT];
        for (components, model, given, expected) in [
            (&[][..], plain, None, None),
            (&[], rigged, None, Some(Some(bones))),
            (listed, plain, None, Some(None)),
            (listed, rigged, None, Some(Some(bones))),
            (&[], plain, Some(other), Some(Some(other))),
            (&[], rigged, Some(other), Some(Some(other))),
            (&[], rigged, Some(null), Some(None)),
        ] {
            let objk = objk_naming(components, "modelKey", model);
            let found = catalog_parts(&objk, false, false, given)?.2.animation_rig;
            assert_eq!(found, expected, "{components:X?} {model} {given:?}");
        }
        Ok(())
    }

    /// The rooms light a bought lamp with this resource, and the save names it.
    #[test]
    fn a_created_lamp_takes_its_light_resource_from_the_model() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let (lamp, plain, light) = (key(types::VPXY, 15), key(types::VPXY, 16), key(LITE, 17));
        let vpxy = |reference: Tgi| {
            let mut body = vec![1, 1, 0, 0, 0, 0, 2];
            body.resize(body.len() + 29, 0);
            let mut data = b"VPXY".to_vec();
            for word in [4, 4 + body.len() as u32, 20] {
                data.extend(word.to_le_bytes());
            }
            data.extend(body);
            for word in [1, reference.type_id, 0, reference.instance as u32, 0] {
                data.extend(word.to_le_bytes());
            }
            data
        };
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(lamp, &vpxy(light), false)?;
        writer.add(plain, &vpxy(key(types::MODL, 7)), false)?;
        let package = oh_dbpf::Package::from_bytes(writer.finish()?)?;
        let _mount = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
        for (model, expected) in [(lamp, Some(light)), (plain, None)] {
            let objk = objk_naming(&[], "modelKey", model);
            let receivers = catalog_parts(&objk, false, false, None)?.1;
            assert_eq!(receivers.lite, expected);
        }
        Ok(())
    }

    #[test]
    fn catalog_lighting_comes_from_the_objk_list_or_a_lite_in_the_model() -> Result<()> {
        // An OBJK with no properties and the given component list.
        let objk = |components: &[u32]| {
            let mut data = 7_u32.to_le_bytes().to_vec();
            data.resize(12, 0);
            data.push(components.len() as u8);
            data.extend(components.iter().flat_map(|c| c.to_le_bytes()));
            data.push(0);
            let offset = data.len() as u32 - 8;
            data[4..8].copy_from_slice(&offset.to_le_bytes());
            data
        };
        let lighting = |components: &[u32]| -> Result<Option<bool>> {
            Ok(catalog_parts(&objk(components), false, false, None)?
                .0
                .lighting)
        };
        assert_eq!(lighting(&[LIGHTING_COMPONENT])?, Some(true));
        assert_eq!(lighting(&[TRANSFORM_COMPONENT])?, Some(false));
        assert_eq!(lighting(&[])?, Some(false));

        // A VPXY with one single reference to the given key.
        let vpxy = |key: Tgi| {
            let body = [1_u8, 1, 0, 0, 0, 0];
            let mut data = b"VPXY".to_vec();
            for word in [4_u32, 4 + body.len() as u32, 20] {
                data.extend(word.to_le_bytes());
            }
            data.extend(body);
            data.extend(1_u32.to_le_bytes());
            data.extend(key.type_id.to_le_bytes());
            data.extend(key.group.to_le_bytes());
            data.extend(key.instance.to_le_bytes());
            data
        };
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: 9,
        };
        assert_eq!(model_lighting(&vpxy(key(LITE))), Some(true));
        assert_eq!(model_lighting(&vpxy(key(types::MODL))), Some(false));
        assert_eq!(model_lighting(b"VPXY"), None);
        // A model that is not a VPXY has no established reference list.
        assert_eq!(catalog_model_lighting(Some(key(types::MODL))), None);
        Ok(())
    }

    #[test]
    fn a_created_object_takes_its_footprint_from_the_objk_or_the_model() -> Result<()> {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let area = |instance| key(oh_formats::footprint::TYPE_ID, instance);
        let keyed = |version: u32, body: Vec<u8>, keys: &[Tgi]| {
            let mut data = version.to_le_bytes().to_vec();
            data.extend((4 + body.len() as u32).to_le_bytes());
            data.extend((keys.len() as u32 * 16 + 4).to_le_bytes());
            data.extend(body);
            data.extend((keys.len() as u32).to_le_bytes());
            for key in keys {
                data.extend(key.type_id.to_le_bytes());
                data.extend(key.group.to_le_bytes());
                data.extend(key.instance.to_le_bytes());
            }
            data
        };
        // An OBJK with a component list and an optional `footprintKey`.
        let objk = |component: Option<u32>, named: bool| {
            let mut body = vec![u8::from(component.is_some())];
            body.extend(component.iter().flat_map(|c| c.to_le_bytes()));
            body.push(u8::from(named));
            if named {
                body.extend(12_u32.to_le_bytes());
                body.extend(b"footprintKey\x01");
                body.extend(0_u32.to_le_bytes());
            }
            keyed(7, body, &[area(1)])
        };
        // A VPXY with the given references and slot area resource.
        let vpxy = |references: &[u8], slots: Option<u8>| {
            let mut body = vec![references.len() as u8];
            for &index in references {
                body.extend([1, index, 0, 0, 0]);
            }
            body.push(2);
            body.extend([0; 28]);
            body.push(u8::from(slots.is_some()));
            body.extend(slots.into_iter().flat_map(|index| [index, 0, 0, 0]));
            let keys = [key(LITE, 9), area(2), area(3)];
            [b"VPXY".to_vec(), keyed(4, body, &keys)].concat()
        };
        let plain = objk(None, false);
        let of = |objk: &[u8], vpxy: Option<Vec<u8>>| catalog_footprint(objk, vpxy.as_deref());

        assert_eq!(of(&plain, None)?, None);
        assert_eq!(of(&plain, Some(vpxy(&[0], None)))?, None);
        let listed = objk(Some(FOOTPRINT_COMPONENT), false);
        assert_eq!(of(&listed, None)?, Some([None; 2]));
        // The model alone gives the component. Its first area resource is
        // the placement one, the resource after the bounds has the slots.
        let model = vpxy(&[0, 1, 2], Some(2));
        assert_eq!(
            of(&plain, Some(model.clone()))?,
            Some([Some(area(2)), Some(area(3))])
        );
        assert_eq!(
            of(&plain, Some(vpxy(&[0], Some(2))))?,
            Some([None, Some(area(3))])
        );
        // An OBJK property wins over the model.
        let named = objk(None, true);
        assert_eq!(of(&named, None)?, Some([Some(area(1)), None]));
        assert_eq!(
            of(&named, Some(model))?,
            Some([Some(area(1)), Some(area(3))])
        );
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_created_object_reads_the_areas_that_its_model_names() -> Result<()> {
        reads_model_areas(|key| key)
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn a_created_object_finds_its_areas_under_the_paired_key() -> Result<()> {
        // The game's packages are asked for the exact key first.
        reads_model_areas(|key| oh_vfs::paired_key(key).expect("no pair"))
    }

    /// Reads the areas of a model that names one FTPT key, stored under
    /// `stored`.
    #[cfg(native_stubs)]
    fn reads_model_areas(stored: impl Fn(Tgi) -> Tgi) -> Result<()> {
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let words = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let model = Tgi {
            type_id: types::VPXY,
            group: 0,
            instance: 5,
        };
        let area = Tgi {
            type_id: oh_formats::footprint::TYPE_ID,
            ..model
        };
        // The key table of an OBJK or a VPXY with one key.
        let keyed = |version: u32, body: &[u8], key: Tgi| {
            let mut data = words(&[version, 4 + body.len() as u32, 20]);
            data.extend(body);
            data.extend(words(&[1, key.type_id, key.group, 5, 0]));
            data
        };
        let mut body = vec![0, 1];
        body.extend(words(&[8]));
        body.extend(b"modelKey\x01");
        body.extend(words(&[0]));
        let objk = keyed(7, &body, model);
        // One reference, then the bounds and no slot area resource.
        let mut body = vec![1, 1, 0, 0, 0, 0, 2];
        body.resize(body.len() + 29, 0);
        let vpxy = [b"VPXY".to_vec(), keyed(4, &body, area)].concat();
        // One enabled area with no vertices.
        let mut block = b"FTPT".to_vec();
        block.extend(words(&[6]));
        block.extend([1, 7, 0, 0, 0, 0, 7]);
        block.resize(block.len() + 3 + 1 + 12 + 1 + 16 + 1, 0);
        let mut ftpt = words(&[3, 1, 0, 0, 1, 5, 0, area.type_id, 0, 44, block.len() as u32]);
        ftpt.extend(block);
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(model, &vpxy, false)?;
        writer.add(stored(area), &ftpt, false)?;
        let package = oh_dbpf::Package::from_bytes(writer.finish()?)?;
        let _mount = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;

        let keys = catalog_parts(&objk, false, false, None)?.0.footprint;
        assert_eq!(keys, Some([Some(area), None]));
        let state = crate::footprints::load_created(keys.context("no component")?)?;
        assert!(state.context("no state")?.is_enabled(7));
        Ok(())
    }

    /// `Newspaper.OnCreation` switches this area off.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn the_installed_newspaper_can_switch_its_flat_area_off() -> Result<()> {
        use oh_world::native_objects::NativeObjects;
        use reader::footprints::{enable, is_enabled, reset};
        const FLAT: &[u8] = b"newspaperpetflat_ftp_placementpathingshape";
        let area = FLAT.iter().fold(0x811C_9DC5_u32, |hash, &byte| {
            hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
        });
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            42,
            vec![],
            Default::default(),
            None,
        )?;
        let vfs = player_vfs()?;
        let (catalog, objk) = vfs
            .iter_type(types::OBJD)
            .find_map(|entry| {
                let link = objd::parse(&vfs.read(&entry).ok()?).ok()?.model_link?;
                let objk = catalog_resource(link).ok()??;
                let class = objd::parse_objk_script_class(&objk).ok()??;
                class.ends_with(".Newspaper").then_some((entry.tgi(), objk))
            })
            .context("no newspaper")?;
        let (model, _, animation) = catalog_parts(&objk, false, false, None)?;
        let object = reader::stage_catalog_object(catalog, model, animation)?.guid;
        assert_eq!(is_enabled(object, area), 1);
        assert_eq!(enable(object, area, false), 2);
        assert_eq!(is_enabled(object, area), 0);
        assert_eq!(reset(object), 1);
        assert_eq!(is_enabled(object, area), 1);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn catalog_steering_takes_its_type_from_the_instance_name() -> Result<()> {
        for (name, kind) in [
            (None, 0),
            (Some("Sim"), 1),
            (Some("GameSim"), 1),
            (Some("AnimatedBoat"), 1),
            (Some("Car"), 2),
            (Some("Bicycle"), 3),
            (Some("Paddleboat"), 4),
            (Some("Rail"), 5),
        ] {
            let (model, _, _) = catalog_parts(&steering_objk(name), false, false, None)?;
            assert_eq!(model.steering, Some(kind));
        }
        assert!(catalog_parts(&steering_objk(Some("Glider")), false, false, None).is_err());
        let mut data = 7_u32.to_le_bytes().to_vec();
        data.resize(12, 0);
        data.extend([0, 0]);
        data[4..8].copy_from_slice(&6_u32.to_le_bytes());
        assert_eq!(catalog_parts(&data, false, false, None)?.0.steering, None);
        Ok(())
    }

    #[test]
    fn the_catalog_marks_models_for_builders_and_for_the_distant_view() -> Result<()> {
        for (tail, flags) in [(0_u8, 0), (1, 1 << 31), (2, 1 << 30)] {
            let mut data = 7_u32.to_le_bytes().to_vec();
            data.extend(8_u32.to_le_bytes());
            data.resize(12, 0);
            data.push(1);
            data.extend(0x2954_E734_u32.to_le_bytes());
            data.extend([0, tail]);
            let size = data.len() as u32 - 8;
            data[4..8].copy_from_slice(&size.to_le_bytes());
            let (_, receivers, _) = catalog_parts(&data, false, false, None)?;
            assert_eq!(receivers.model_flags, flags);
        }
        Ok(())
    }

    #[test]
    fn accepts_sim_keys_in_either_order_and_preserves_null_rig() {
        let outfit = Tgi {
            instance: 123,
            type_id: types::SIMO,
            group: 7,
        };
        let rig = Tgi {
            instance: 0,
            type_id: 0,
            group: 0,
        };
        for reverse in [false, true] {
            let mut data = 3_u32.to_le_bytes().to_vec();
            let mut keys: [(&[u8], Tgi); 2] = [(b"rigKey", rig), (b"simOutfitKey", outfit)];
            if reverse {
                keys.reverse();
            }
            for (name, key) in keys {
                entry(&mut data, name, key);
            }
            data.extend(b"\x02\x13scriptUnrefreshable\x01\0\0\0");
            data.resize(256, 0);
            let args = CatalogOverrides::parse(&data).unwrap();
            assert_eq!(args.rig, Some(rig));
            assert_eq!(args.outfit, Some(outfit));
            assert!(args.script_unrefreshable);
            assert!(args.script_class.is_none());
        }
    }

    #[test]
    fn object_factory_matches_names_by_id_but_preserves_the_class_value() {
        let mut data = 4_u32.to_le_bytes().to_vec();
        data.extend(b"\0\x0bscriptClass\x06MyType");
        data.extend(b"\x02\x13SCRIPTUNREFRESHABLE\0\0\0\0");
        let key = Tgi {
            type_id: types::SIMO,
            group: 2,
            instance: 12,
        };
        entry(&mut data, b"SIMOUTFITKEY", key);
        entry(&mut data, b"RigKey", key);
        let args = CatalogOverrides::parse(&data).unwrap();
        assert_eq!(args.script_class, Some("MyType"));
        assert!(args.script_unrefreshable);
        assert_eq!(args.outfit, Some(key));
        assert_eq!(args.rig, Some(key));

        data[..4].copy_from_slice(&5_u32.to_le_bytes());
        data.extend(b"\0\x0bSCRIPTCLASS\x06Sample");
        assert!(CatalogOverrides::parse(&data).is_err());
    }

    #[test]
    fn animation_options_are_typed_presence_flags_even_for_zero() {
        for (key, real, pose) in [
            ("animationRunsInRealtime", true, false),
            ("enableSimPoseProcessing", false, true),
        ] {
            let mut data = 1_u32.to_le_bytes().to_vec();
            data.extend([2, key.len() as u8]);
            data.extend(key.as_bytes());
            data.extend(0_u32.to_le_bytes());
            let options = CatalogOverrides::parse(&data).unwrap();
            assert_eq!(options.realtime, real);
            assert_eq!(options.sim_pose, pose);
            data[4] = 0;
            assert!(CatalogOverrides::parse(&data).is_err());
            data[4] = 2;
            data[0] = 2;
            data.extend_from_within(4..);
            assert!(CatalogOverrides::parse(&data).is_err());
        }
    }

    #[test]
    fn script_refresh_depends_on_the_typed_property_being_present() {
        for custom in [false, true] {
            for value in [None, Some(0), Some(1), Some(2), Some(u32::MAX)] {
                let count = u32::from(custom) + u32::from(value.is_some());
                let mut data = count.to_le_bytes().to_vec();
                if custom {
                    data.extend(b"\0\x0bScriptClass\x06Sample");
                }
                if let Some(value) = value {
                    data.extend(b"\x02\x13scriptUnrefreshable");
                    data.extend(value.to_le_bytes());
                }
                let args = CatalogOverrides::parse(&data).unwrap();
                let script = args.script(Some("Catalog")).unwrap();
                assert_eq!(
                    &*script.class_name,
                    if custom { "Sample" } else { "Catalog" }
                );
                assert_eq!(script.allow_catalog_class_update, value.is_none());
            }
        }
    }

    #[test]
    fn rejects_mistyped_or_repeated_script_refresh_properties() {
        let wrong_type = b"\x01\0\0\0\0\x13scriptUnrefreshable\x011";
        assert!(CatalogOverrides::parse(wrong_type).is_err());
        let mut data = 2_u32.to_le_bytes().to_vec();
        for value in [0_u32, 1] {
            data.extend(b"\x02\x13scriptUnrefreshable");
            data.extend(value.to_le_bytes());
        }
        assert!(CatalogOverrides::parse(&data).is_err());
    }

    #[test]
    fn rejects_duplicate_untyped_and_unknown_parameters_before_staging() {
        let key = Tgi {
            instance: 1,
            type_id: 2,
            group: 3,
        };
        for name in [b"rigKey".as_slice(), b"simOutfitKey", b"unknown"] {
            let mut data = 2_u32.to_le_bytes().to_vec();
            entry(&mut data, name, key);
            entry(&mut data, name, key);
            assert!(CatalogOverrides::parse(&data).is_err());
            let mut data = vec![1, 0, 0, 0, 2, name.len() as u8];
            data.extend(name);
            data.extend(1_u32.to_le_bytes());
            assert!(CatalogOverrides::parse(&data).is_err());
        }
        let args = CatalogOverrides::parse(b"\x01\0\0\0\0\x0bScriptClass\x06Sample").unwrap();
        assert_eq!(args.script_class, Some("Sample"));
        assert_eq!(args.rig, None);
        assert_eq!(args.outfit, None);
    }
}
