//! Scoped creation of detached catalog objects during original script startup.

use std::{
    io::{self, Write},
    panic::catch_unwind,
    sync::OnceLock,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    objd,
    object_overrides::{self, Value},
    types,
};

use crate::{resources::player_vfs, saved_native_reader as reader};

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
    let result = catch_unwind(|| {
        ensure!(
            !overrides.is_null() && (4..=1024 * 1024).contains(&length),
            "invalid object override buffer"
        );
        let bytes = unsafe { std::slice::from_raw_parts(overrides, length) };
        create_object(
            Tgi {
                instance,
                group,
                type_id,
            },
            bytes,
        )
    });
    let guid = match result {
        Ok(Ok(guid)) => guid.unwrap_or(0),
        Ok(Err(error)) => {
            reader::record_unimplemented(ENTRY_POINT);
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot create catalog object: {error:#}"
            );
            0
        }
        Err(_) => {
            reader::record_unimplemented(ENTRY_POINT);
            0
        }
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

pub(crate) fn destroy(guid: u64) {
    // Standalone Swarm objects have native Effect and Transform but no ScriptProxy.
    let removed = match reader::destroy_dynamic(guid) {
        Some(remove_proxy) => Ok(Some(remove_proxy)),
        None => reader::destroy_saved(guid),
    };
    let remove_proxy = match removed {
        Ok(Some(removed)) => removed,
        Ok(None) => return,
        Err(_) => {
            reader::record_unimplemented("Simulator_DestroyObjectImpl");
            return;
        }
    };
    if remove_proxy
        && !CALLBACKS
            .get()
            .is_some_and(|callbacks| (callbacks.remove)(guid) == 1)
    {
        reader::record_unimplemented("Simulator_DestroyObjectImpl");
    }
}

fn create_object(key: Tgi, bytes: &[u8]) -> Result<Option<u64>> {
    let callbacks = CALLBACKS
        .get()
        .context("managed object factory is unavailable")?;
    ensure!(
        key.type_id == types::OBJD,
        "unsupported object catalog key {key}"
    );
    let Some(catalog) = catalog_resource(key)? else {
        return Ok(None);
    };
    let mut override_class = None;
    let mut refresh_flag = None;
    for parameter in object_overrides::parse(bytes)? {
        match (parameter.key, parameter.value) {
            ("ScriptClass", Value::String(class)) if override_class.is_none() => {
                override_class = Some(class);
            }
            ("scriptUnrefreshable", Value::Integer(flag @ 0..=1)) if refresh_flag.is_none() => {
                refresh_flag = Some(flag);
            }
            (key, _) => anyhow::bail!("unsupported or duplicate catalog override {key}"),
        }
    }

    let objk = objd::parse(&catalog)?
        .model_link
        .filter(|key| key.type_id == types::OBJK)
        .context("catalog object has no OBJK link")?;
    let object_key = catalog_resource(objk)?.context("missing catalog OBJK")?;
    let script_class = override_class
        .or(objd::parse_objk_script_class(&object_key)?)
        .filter(|class| !class.is_empty())
        .context("catalog object has no script class")?;
    let visual = objd::parse_objk(&object_key)?;
    let slot_resource = catalog_slot_resource(&object_key, visual)?;
    let has_transform = objd::objk_has_component(&object_key, TRANSFORM_COMPONENT)?;
    let has_model = objd::objk_has_component(&object_key, 0x2954_E734)?;
    // VisualState descriptor +0x18 (0x95F200) tests Effect | Model | Script.
    let has_visual = has_model
        || objd::objk_has_component(&object_key, 0x80D9_1E9E)?
        || objd::objk_has_component(&object_key, 0x2317_7498)?
        || objd::objk_has_component(&object_key, 0x50B3_D17C)?;
    // The Model component takes its key from the OBJK `modelKey` (`0x94AC4F`).
    let appearance = oh_world::native_objects::appearance::Appearance {
        model_source: visual.filter(|_| has_model),
        ..oh_world::native_objects::appearance::Appearance::from_catalog(has_model, has_visual)
    };
    // The Footprint component reads its resources from OBJK properties (`0x945E90`).
    let footprint = objd::objk_has_component(&object_key, 0xC807_312A)?
        .then(|| objd::parse_objk_footprint_keys(&object_key))
        .transpose()?;
    let object = reader::stage_object(key, visual, slot_resource, has_transform, appearance)?;
    if let Some(keys) = footprint {
        reader::footprints::set_created(object, keys);
    }
    if let Some(materials) = visual.and_then(|visual| catalog_materials(visual).ok()) {
        reader::bind_catalog_materials(object, materials);
    }
    if (callbacks.create)(object.guid, script_class.as_ptr(), script_class.len()) != 1 {
        reader::rollback_object(object);
        return Ok(None);
    }
    if reader::publish_object(object) {
        return Ok(Some(object.guid));
    }
    (callbacks.remove)(object.guid);
    reader::rollback_object(object);
    anyhow::bail!("object scope changed while creating {key}")
}

fn catalog_materials(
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

pub(super) fn saved_or_catalog(key: Tgi) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
    if let Some(data) = crate::save_resource_scope::with_resource(&key, |bytes| Ok(bytes.to_vec()))?
    {
        return Ok(Some(std::borrow::Cow::Owned(data)));
    }
    catalog_resource(key)
}

pub(super) fn read_model_bindings<'a>(
    visual: Tgi,
    read: impl Fn(Tgi) -> Result<Option<std::borrow::Cow<'a, [u8]>>>,
) -> Result<oh_world::native_objects::appearance::CatalogMaterials> {
    let model = if visual.type_id == types::MODL {
        visual
    } else {
        ensure!(
            visual.type_id == types::VPXY,
            "unsupported model resource {visual}"
        );
        let data = read(visual)?.context("missing VPXY")?;
        let links = objd::parse_vpxy(&data)?;
        let mut models = links.iter().filter(|link| link.type_id == types::MODL);
        let model = *models.next().context("missing model")?;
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

pub(super) fn catalog_resource(key: Tgi) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
    let vfs = player_vfs()?;
    let Some(entry) = vfs.get(&key) else {
        return Ok(None);
    };
    match vfs.read(&entry) {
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

fn catalog_slot_resource(object: &[u8], visual: Option<Tgi>) -> Result<Option<Tgi>> {
    use oh_formats::lot::RSLT_TYPE;

    if !objd::objk_has_component(object, SLOT_COMPONENT)? {
        return Ok(None);
    }
    if let Some(key) = objd::parse_objk_slot_key(object)? {
        ensure!(
            key.map_or(true, |key| key.type_id == RSLT_TYPE),
            "invalid catalog slot key {key:?}"
        );
        return Ok(key);
    }
    let Some(visual) = visual.filter(|key| key.type_id == types::VPXY) else {
        return Ok(None);
    };
    let vfs = crate::resources::player_vfs()?;
    let Some(resource) = vfs.get(&visual) else {
        return Ok(None);
    };
    let slots = objd::parse_vpxy_references(&vfs.read(&resource)?)?;
    Ok(slots
        .into_iter()
        .find(|reference| reference.key.type_id == RSLT_TYPE)
        .map(|reference| reference.key))
}
