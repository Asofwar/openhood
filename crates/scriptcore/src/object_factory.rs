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

use crate::{
    resources::{find_installed_resource, read_installed_resource},
    saved_native_reader as reader,
};

type CreateProxy = extern "system" fn(u64, *const u8, usize) -> i32;
type RemoveProxy = extern "system" fn(u64) -> i32;

struct Callbacks {
    create: CreateProxy,
    remove: RemoveProxy,
}

static CALLBACKS: OnceLock<Callbacks> = OnceLock::new();
const ENTRY_POINT: &str = "Simulator_CreateObjectImpl";
const TRANSFORM_COMPONENT: u32 = 0x54CB_7EBB;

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
    if reader::destroy_dynamic(guid)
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
    let Some(catalog) = find_installed_resource(key)? else {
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
    let object_key = read_installed_resource(objk)?;
    let script_class = override_class
        .or(objd::parse_objk_script_class(&object_key)?)
        .filter(|class| !class.is_empty())
        .context("catalog object has no script class")?;
    let visual = objd::parse_objk(&object_key)?;
    let has_transform = objd::objk_has_component(&object_key, TRANSFORM_COMPONENT)?;
    let object = reader::stage_object(key, visual, has_transform)?;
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
