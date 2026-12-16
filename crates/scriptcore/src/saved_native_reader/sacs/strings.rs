//! Names are resolved against the user's mounted key maps. Keep this lookup
//! outside the driver lock: decompressing a map can be slow on the first call.
use std::{collections::HashMap, ffi::c_void, ptr::null_mut, sync::OnceLock};

use super::super::{with_driver, with_object};
use crate::{
    resources::{catalog_index, task_string},
    saved_sacs::Parameter,
};

const MISSING: &str = "<State Machine Driver Not Found>";

fn rows(mut bytes: &[u8]) -> Option<Vec<(u32, String)>> {
    fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
        let result = bytes.get(..N)?.try_into().ok()?;
        *bytes = &bytes[N..];
        Some(result)
    }
    if u32::from_le_bytes(take(&mut bytes)?) != 1 {
        return None;
    }
    let count = u32::from_le_bytes(take(&mut bytes)?) as usize;
    if count > bytes.len() / 12 {
        return None;
    }
    let mut names = Vec::new();
    for _ in 0..count {
        let id = u64::from_le_bytes(take(&mut bytes)?);
        let n = u32::from_le_bytes(take(&mut bytes)?) as usize;
        let text = bytes.get(..n)?;
        if let Ok(id) = u32::try_from(id) {
            let name = text
                .iter()
                .copied()
                .take_while(|&c| c != 0)
                .map(char::from)
                .collect();
            names.push((id, name));
        }
        bytes = &bytes[n..];
    }
    Some(names)
}

fn mapped(key: u32) -> Option<&'static str> {
    static KEYS: OnceLock<HashMap<u32, (i32, String)>> = OnceLock::new();
    let vfs = catalog_index()?;
    let names = KEYS.get_or_init(|| {
        let mut names = HashMap::<u32, (i32, String)>::new();
        let _ = vfs.visit_physical_type(oh_formats::types::NMAP, |priority, _, bytes| {
            let Some(entries) = bytes.ok().and_then(|data| rows(&data)) else {
                return;
            };
            for (id, text) in entries {
                if names.get(&id).map_or(true, |(old, _)| priority > *old) {
                    names.insert(id, (priority, text));
                }
            }
        });
        names
    });
    names.get(&key).map(|(_, text)| text.as_str())
}

pub(super) fn output(value: Option<&str>) -> *mut c_void {
    value
        .and_then(|s| task_string(&s.encode_utf16().collect::<Vec<_>>(), 0u16).ok())
        .map_or(null_mut(), |v| v.cast())
}

pub(crate) fn name(driver: u32, index: u32) -> *mut c_void {
    output(match with_driver(driver, |d| d.parameter_name(index)) {
        None => Some(MISSING),
        Some(None) => Some("<Parameter Index Out of Bounds>"),
        Some(Some(hash)) => mapped(hash),
    })
}

pub(crate) fn value(driver: u32, hash: u32) -> *mut c_void {
    let result = with_driver(driver, |d| d.parameter_value(hash));
    output(match &result {
        None => Some(MISSING),
        Some(Parameter::Unopened) => Some("invalid parameter"),
        Some(Parameter::Text(text)) => Some(text.as_str()),
        Some(Parameter::Hash(key)) => mapped(*key),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn name_maps_keep_the_full_key_and_reject_truncation() {
        let mut bytes = vec![];
        for word in [1u32, 2, 9, 1, 1] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.push(b'x');
        for word in [9u32, 0, 2] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(b"ok");
        assert_eq!(rows(&bytes), Some(vec![(9, "ok".to_owned())]));
        bytes.pop();
        assert_eq!(rows(&bytes), None);
    }
}
