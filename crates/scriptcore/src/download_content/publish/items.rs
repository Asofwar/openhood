//! Build an export from the script tables before releasing the pinned
//! descriptors. A CAS Sim may not yet have a persistent description ID.
use super::{meta::Meta, output, Entries};
use crate::{
    download_content::{
        household, inventory, lot_bin, objects, relocate, sim_storage, source,
        streams::{self, Transfer},
    },
    resources,
};
use oh_dbpf::Tgi;
use oh_formats::types::{SIME, SIMO};
use std::{collections::BTreeMap, ffi::c_void};

pub(super) fn kind(ty: u32) -> Option<&'static str> {
    Some(match ty {
        0x04f8_8964 => "sim",
        0x0b3a_415e => "household",
        0x436f_ee4c => "lot",
        0x0c1d_d59b => "inventory",
        0x05f8_f5d9 | 0x02dc_343f | 0x139f_7591 | 0x319e_4f1d => "object",
        0x034a_eecb | 0x02cc_e279 => "CASpart",
        0x0341_acc9 => "pattern",
        0x0632_61da => "haircolorinfo",
        0x3a65_af29 => "pethaircolorinfo",
        0x0632_6213 => "objectcolorinfo",
        0x0632_61f0 => "cascolorinfo",
        0x044a_e110 => "preset",
        0x06bc_1f92 => "world",
        0x0354_796a => "skin",
        0x025e_d6f4 => "outfit",
        0xdea2_951c => "coatset",
        _ => return None,
    })
}

pub(super) fn sim(mut transfer: Transfer, id: u64, shader: i64, passport: bool) -> Option<Entries> {
    let outfit = transfer.keys.iter().find(|k| k.type_id == SIMO).copied();
    let mut records =
        sim_storage::collect_resources(&mut transfer.keys, resources::managed_key([0; 16]));
    let mut local = transfer
        .keys
        .iter()
        .copied()
        .filter(objects::local_key)
        .collect::<Vec<_>>();
    objects::dependencies(&mut local, &mut records);
    if let Some(outfit) = outfit {
        for index in std::iter::once(-1).chain(i32::try_from(shader).ok().filter(|n| *n >= 0)) {
            if let Some((k, _)) = crate::windows::portrait_target(outfit, index, 3, 0, 0, 0) {
                if let Some(image) = sim_storage::resource(&k) {
                    records.insert(k, image);
                }
            }
        }
    }
    let key = Tgi {
        type_id: SIME,
        group: u32::from(passport),
        instance: if id == 0 { relocate::fresh_id()? } else { id },
    };
    let description = sim_storage::export_description(transfer)?;
    records.insert(key, description);
    Some(records.into_iter().map(|(k, v)| (k, v.into())).collect())
}

fn content(
    ty: u32,
    id: u64,
    name: String,
    mut data: Transfer,
    meta: Meta,
    shader: i64,
) -> Option<()> {
    let label = kind(ty)?;
    let records = match label {
        "sim" => sim(data, id, shader, false)?,
        "lot" | "household" => lot_bin::snapshot(id, id)?,
        "inventory" => {
            let (tree, mut local, mut dep) = objects::capture(&mut data)?;
            objects::dependencies(&mut local, &mut dep);
            dep.insert(inventory::key(id), inventory::encode(&data, &tree, &local)?);
            dep.into_iter().map(|(k, v)| (k, v.into())).collect()
        }
        _ => {
            let key = data
                .keys
                .iter()
                .find(|k| k.type_id == ty && (id == 0 || k.instance == id))
                .copied()
                .unwrap_or(Tgi {
                    type_id: ty,
                    group: 0,
                    instance: id,
                });
            extract(key)?
        }
    };
    if label == "household" && !records.contains_key(&household::household(id)) {
        return None;
    }
    output(label, records, meta, &name)
}

fn extract(key: Tgi) -> Option<Entries> {
    if source::source(resources::managed_key_bytes(Some(key))) != 3 {
        return None;
    }
    let mut records = BTreeMap::new();
    let mut keys = vec![key];
    objects::dependencies(&mut keys, &mut records);
    if !records.contains_key(&key) {
        return None;
    }
    Some(records.into_iter().map(|(k, v)| (k, v.into())).collect())
}

pub(crate) fn resource(
    raw: [u8; 16],
    title: Option<Vec<u16>>,
    description: Option<Vec<u16>>,
) -> i8 {
    let key = resources::managed_key(raw);
    let result = (|| {
        let kind = kind(key.type_id)?;
        let title = String::from_utf16_lossy(&title?);
        let description = String::from_utf16_lossy(&description.unwrap_or_default());
        let meta = Meta {
            title,
            description,
            ..Default::default()
        };
        let mut records = extract(key)?;
        if let Some((thumb, png)) = crate::design::color_thumbnail(key, records.get(&key)?) {
            records.insert(thumb, png);
        }
        output(kind, records, meta, kind)
    })();
    i8::from(result.is_some())
}

/// # Safety
/// The four pointers borrow the key, ID, script and metadata descriptors
/// pinned by the content export alias for the duration of this call.
pub(crate) unsafe fn export(
    ty: u32,
    id: u64,
    name: Option<Vec<u16>>,
    inputs: [*const c_void; 4],
    shader: i64,
) -> i8 {
    let [keys, ids, script, tags] = inputs;
    let Some(name) = name else {
        return 0;
    };
    if keys.is_null() || ids.is_null() || script.is_null() {
        return 0;
    }
    // SAFETY: The managed adapters provide the four borrowed descriptors.
    let (transfer, tags) = unsafe {
        (
            Transfer::input(keys, ids, script),
            streams::copy_bytes(tags),
        )
    };
    export_data(ty, id, name, transfer, tags, shader)
}

pub(in crate::download_content) fn export_data(
    ty: u32,
    id: u64,
    name: Vec<u16>,
    transfer: Option<Transfer>,
    tags: Option<Vec<u8>>,
    shader: i64,
) -> i8 {
    i8::from(
        transfer
            .and_then(|data| {
                content(
                    ty,
                    id,
                    String::from_utf16_lossy(&name),
                    data,
                    Meta::read(&tags?)?,
                    shader,
                )
            })
            .is_some(),
    )
}

#[allow(clippy::too_many_arguments)]
/// # Safety
/// The input arrays are pinned by the content adapter. No managed pointer
/// is retained in the transfer request or across the service callback.
pub(crate) unsafe fn invite(
    destination: crate::social::passport::Destination,
    passport: i32,
    index: u32,
    guid: i64,
    career: i64,
    level: i32,
    name: Option<Vec<u16>>,
    inputs: [*const c_void; 4],
) -> i8 {
    let [keys, ids, script, tags] = inputs;
    if keys.is_null() || ids.is_null() || script.is_null() || index >= 6 {
        return 0;
    }
    // SAFETY: All four descriptors are live for the duration of this call.
    let (data, metadata) = unsafe {
        (
            Transfer::input(keys, ids, script),
            streams::copy_bytes(tags),
        )
    };
    let Some((data, tags)) = data.zip(metadata) else {
        return 0;
    };
    invite_data(
        destination,
        passport,
        index,
        guid,
        career,
        level,
        name,
        data,
        tags,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::download_content) fn invite_data(
    destination: crate::social::passport::Destination,
    passport: i32,
    index: u32,
    guid: i64,
    career: i64,
    level: i32,
    name: Option<Vec<u16>>,
    data: Transfer,
    tags: Vec<u8>,
) -> i8 {
    use crate::social::passport::{self, Departure};
    let Some(mut meta) = Meta::read(&tags) else {
        return 0;
    };
    let name = name
        .map(|n| String::from_utf16_lossy(&n))
        .unwrap_or_default();
    if meta.title.is_empty() {
        meta.title = name.clone();
    }
    let Some(bytes) =
        sim(data, 0, -1, true).and_then(|entries| super::encode("sim", entries, &meta, None))
    else {
        return 0;
    };
    passport::upload(
        destination,
        Departure {
            passport,
            index,
            guid,
            career,
            level,
            sim: name,
        },
        bytes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_class_and_package_class_can_differ() {
        assert_eq!(kind(0x02cc_e279), Some("CASpart"));
        assert_eq!(kind(0x02dc_343f), Some("object"));
        assert_eq!(kind(0x04f8_8964), Some("sim"));
        assert!(kind(0).is_none());
    }
}
