//! Names are resolved against the user's mounted key maps. Keep this lookup
//! outside the driver lock: decompressing a map can be slow on the first call.
use std::{ffi::c_void, ptr::null_mut};

use super::super::{with_driver, with_object};
use crate::{
    resources::{name_map::mapped, task_string},
    saved_sacs::Parameter,
};

const MISSING: &str = "<State Machine Driver Not Found>";

pub(super) fn output(value: Option<&str>) -> *mut c_void {
    value
        .and_then(|s| task_string(&s.encode_utf16().collect::<Vec<_>>(), 0u16).ok())
        .map_or(null_mut(), |v| v.cast())
}

pub(crate) fn name(driver: u32, index: u32) -> *mut c_void {
    output(match with_driver(driver, |d| d.parameter_name(index)) {
        None => Some(MISSING),
        Some(None) => Some("<Parameter Index Out of Bounds>"),
        Some(Some(hash)) => mapped(u64::from(hash)),
    })
}

pub(crate) fn value(driver: u32, hash: u32) -> *mut c_void {
    let result = with_driver(driver, |d| d.parameter_value(hash));
    output(match &result {
        None => Some(MISSING),
        Some(Parameter::Unopened) => Some("invalid parameter"),
        Some(Parameter::Text(text)) => Some(text.as_str()),
        Some(Parameter::Hash(key)) => mapped(u64::from(*key)),
    })
}

pub(crate) fn debug(object: u64) -> *mut c_void {
    // The shipping component emits zero debug lines. An absent component
    // and an unknown object take distinct branches before the line walk.
    output(with_object(object, |o| {
        if o.sacs {
            ""
        } else {
            "<Sacs Component Not Found>"
        }
    }))
}
