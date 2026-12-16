//! Restore the content directory first, then stage the native objects.
//! The managed script receives the remapped IDs in original index order.
use super::{
    bins, fit::Fit, header, key, objects, snapshot, store, Block, Directory, HEADER, KEYS, OBJECTS,
    SCRIPT,
};
use crate::{
    download_content::{source::Reader, streams::Transfer},
    save_resource_scope as scope,
    saved_native_reader::inventory as native,
};
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::{floors::height_grid_key, parse_description};
use std::{collections::BTreeMap, ffi::c_void};

fn read(package: &Package, key: Tgi) -> Option<Vec<u8>> {
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == key && e.has_stream())?;
    Some(package.read(entry).ok()?.into_owned())
}

pub(in crate::download_content) fn restore(
    id: u64,
    lot: u64,
    turn: u16,
    position: u16,
    publish: impl FnOnce(&Transfer) -> Option<()>,
) -> Option<u16> {
    let package = scope::active_package().ok()??;
    let saved = snapshot(id, id)?;
    let lookup = |ty| saved.get(&key(ty, id)).map(|bytes| bytes.as_ref());
    let src = lookup(HEADER)?;
    let dst = read(&package, key(HEADER, lot))?;
    let from = parse_description(src).ok()?;
    let to = parse_description(&dst).ok()?;
    let fit = Fit::choose(
        &from,
        &to,
        saved.get(&height_grid_key(id))?,
        &read(&package, height_grid_key(lot))?,
        turn,
        position,
    )?;
    let mut edits = BTreeMap::new();
    for e in package
        .entries()
        .iter()
        .filter(|e| e.tgi.instance == lot && store::layer(e.tgi))
    {
        edits.insert(e.tgi, None);
    }
    edits.insert(key(HEADER, lot), Some(header::placed(src, &dst)?));
    for (&k, bytes) in &saved {
        if k.instance != id || !store::layer(k) {
            continue;
        }
        let target = Tgi { instance: lot, ..k };
        let old = if k == height_grid_key(id) || k == oh_formats::lot::floors::terrain_grid_key(id)
        {
            read(&package, target)
        } else {
            None
        };
        let out = fit.layer(
            k,
            bytes,
            old.as_deref(),
            [from.level_range[0], to.level_range[0]],
        )?;
        edits.insert(target, Some(out));
    }
    let changed = edits.keys().copied().collect();
    let next = package.with_overlay(edits).ok()?;
    let script = Block::read(lookup(SCRIPT)?, false)?;
    let native_block = Block::read(lookup(OBJECTS)?, true)?;
    let mut list = Reader(lookup(store::IDS)?);
    let count = list.u32()? as usize;
    let mut transfer = Transfer {
        keys: native_block.global,
        ids: list.ids(count)?,
        script: script.bytes.to_vec(),
    };
    let directory = Directory::read(lookup(KEYS)?)?;
    let refs = directory
        .owned()
        .chain(native_block.local.iter().copied())
        .chain(script.global.iter().copied().filter(objects::local_key))
        .collect::<Vec<_>>();
    bins::acquire(&package, &refs)?;
    let created = objects::restore_at(
        &package,
        native_block.bytes,
        &mut transfer,
        &native_block.local,
        |item| fit.transform(&from, &to, item),
    )?;
    transfer.keys = script.global;
    if native::register_lot(lot, &created).is_none()
        || scope::install_lot(&package, next, &changed, || publish(&transfer)).is_none()
    {
        objects::cancel(created);
        return None;
    }
    native::finish_lot(lot, &created);
    Some(fit.turn)
}

/// # Safety
/// Rotation and alignment are two borrowed ushort references. The three
/// outputs are supplied by the managed content-array adapter.
pub(crate) unsafe fn place(
    id: u64,
    lot: u64,
    turn: *mut c_void,
    position: *mut c_void,
    keys: *mut c_void,
    ids: *mut c_void,
    script: *mut c_void,
) -> i8 {
    if turn.is_null() || position.is_null() || keys.is_null() || ids.is_null() || script.is_null() {
        return 0;
    }
    // SAFETY: The managed locals remain pinned until this call returns.
    let (angle, align) = unsafe {
        (
            turn.cast::<u16>().read_unaligned(),
            position.cast::<u16>().read_unaligned(),
        )
    };
    let Some(chosen) = restore(id, lot, angle, align, |data| {
        // SAFETY: The three out locals are distinct and live for this call.
        unsafe { data.publish(keys, ids, script) }
    }) else {
        return 0;
    };
    // SAFETY: Writable ref parameter as described above.
    unsafe { turn.cast::<u16>().write_unaligned(chosen) };
    1
}
