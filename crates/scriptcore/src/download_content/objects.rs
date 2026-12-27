//! Object graphs in inventories and content packages. Catalog ordinals
//! refer to the global table. Material overrides use the local directory.
//! A skipped entry leaves a hole, never a shift in script-visible indices.

mod fields;
mod read;
mod write;

use super::{sim_storage, source, streams::Transfer};
use crate::{
    design::{reset_object_texture_once, Drawn},
    object_factory, resources, save_resource_scope as scope,
    saved_native_reader::inventory as native,
};
use fields::*;
use oh_dbpf::{Package, Tgi};
use oh_formats::types::{SIMO, TXTC, TXTF};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

const TRANSFORM: u32 = 0x54cb_7ebb;
const MODEL: u32 = 0x2954_e734;
const SCRIPT: u32 = 0x2317_7498;
const VISUAL: u32 = 0x50b3_d17c;
const SIM: u32 = 0x2270_6efa;
const FOOTPRINT: u32 = 0xc807_312a;
const TREE: u32 = 0xc602_cd31;
const COMPONENTS: u32 = 0x4290_6a09 ^ WORDS;
const CATALOG: u32 = 0x9ef5_22d6 ^ SHORT;
const CLASS: u32 = 0xbe0e_9060 ^ STRING;
const OUTFIT: u32 = 0xb639_6505 ^ INDEX;
const POSITION: u32 = 0x5e19_d274;
const ROTATION: u32 = 0xf24b_36f0;
const PARENT: u32 = 0x5f63_17d5;
const OCCUPY: u32 = 0xc488_03db;
const BONE: u32 = 0x9066_1788;
const SLOT: u32 = 0x405d_f7a1;
const ENABLED: u32 = 0x68cd_f632 ^ BYTE;
const AREAS: [u32; 2] = [0xc6a6_2be3 ^ WORDS, 0xfd36_b161 ^ WORDS];

type Resources = BTreeMap<Tgi, Vec<u8>>;
type Export = (Vec<u8>, Vec<Tgi>, Resources);

pub(super) fn local_key(key: &Tgi) -> bool {
    let group = key.group & 0xff_ffff;
    match key.type_id {
        SIMO | TXTF | TXTC | 0xb4dd_716b | 0x044a_e110 | 0xdea2_951c => true,
        0x0166_1233 => group == 0xc3_bdf7,
        0x00b2_d882 => matches!(group, 0x72_2299 | 0x69_d005),
        0x0b2c_b440 => group == 0xcc_b050,
        _ => false,
    }
}

fn null() -> Tgi {
    resources::managed_key([0; 16])
}

pub(super) fn dependencies(local: &mut Vec<Tgi>, entries: &mut Resources) {
    for (k, v) in sim_storage::collect_resources(local, null()) {
        entries.entry(k).or_insert(v);
    }
    for &k in local.iter().filter(|k| k.type_id != 0) {
        if let std::collections::btree_map::Entry::Vacant(slot) = entries.entry(k) {
            if let Some(bytes) = sim_storage::resource(&k) {
                slot.insert(bytes);
            }
        }
    }
}

pub(super) fn capture(transfer: &mut Transfer) -> Option<Export> {
    capture_at(transfer, |_| {})
}

pub(super) fn capture_at(
    transfer: &mut Transfer,
    place: impl Fn(&mut native::State),
) -> Option<Export> {
    let mut local = transfer
        .keys
        .iter()
        .copied()
        .filter(local_key)
        .collect::<Vec<_>>();
    let mut entries = Resources::new();
    let mut tree = Fields::default();
    for (index, &guid) in transfer.ids.iter().enumerate() {
        let Some(mut object) = native::snapshot(guid) else {
            continue;
        };
        place(&mut object);
        let row = write::object(&object, &transfer.ids, &mut transfer.keys, &mut local)?;
        entries.extend(object.extra.inline);
        tree.put(STREAM ^ u32::try_from(index).ok()?, row);
    }
    Some((tree.finish()?, local, entries))
}

pub(super) fn cancel(created: Vec<u64>) {
    for guid in created.into_iter().rev() {
        object_factory::destroy(guid)
    }
}

/// Puts the objects into their slots, then starts the scripts in the order of
/// the stream. The original starts none before: a script asks for what its
/// object holds and makes its own if there is nothing, as planted soil does.
/// A script can also remove an object of the list, started or not.
fn finish<L, T>(
    links: Vec<L>,
    attach: impl Fn(L),
    created: Vec<T>,
    id: impl Fn(&T) -> u64,
    exists: impl Fn(u64) -> bool,
    run: impl Fn(T) -> bool,
) -> Vec<u64> {
    links.into_iter().for_each(attach);
    let mut started = Vec::with_capacity(created.len());
    for object in created {
        let id = id(&object);
        if exists(id) && run(object) {
            started.push(id);
        }
    }
    started.retain(|&id| exists(id));
    started
}

/// The objects of a content package as its stream has them.
#[cfg(test)]
pub(super) fn states(data: &[u8], transfer: &Transfer, local: &[Tgi]) -> Vec<native::State> {
    let tree = Read::new(data).unwrap();
    (0..transfer.ids.len() as u32)
        .filter_map(|index| read::object(&tree.child(index)?, transfer, local))
        .map(|(state, _)| state)
        .collect()
}

/// The world holds the design and the texture programs of a model inside the
/// object, content packages keep them beside it. Without this the object cannot
/// be written with its world.
fn embed(extra: &mut native::Extras, resource: impl Fn(&Tgi) -> Option<Vec<u8>>) {
    let programs = extra.compositors.iter();
    let programs = programs.filter(|key| matches!(key.type_id, TXTC | TXTF));
    for key in extra.design.iter().chain(programs) {
        if extra.inline.contains_key(key) {
            continue;
        }
        if let Some(bytes) = resource(key) {
            extra.inline.insert(*key, bytes);
        }
    }
}

/// The preset of every object with a design of its own.
fn presets<'a>(
    tree: &'a Read,
    transfer: &'a Transfer,
    local: &'a [Tgi],
) -> impl Iterator<Item = Vec<u8>> + 'a {
    (0..transfer.ids.len()).filter_map(|index| {
        let row = tree.child(u32::try_from(index).ok()?)?;
        let (item, _) = read::object(&row, transfer, local)?;
        let key = item.extra.design?;
        let mut inline = item.extra.inline;
        inline.remove(&key).or_else(|| sim_storage::resource(&key))
    })
}

pub(super) fn restore(
    owner: &Arc<Package>,
    data: &[u8],
    transfer: &mut Transfer,
    local: &[Tgi],
) -> Option<Vec<u64>> {
    restore_at(owner, data, transfer, local, |_| {})
}

pub(super) fn restore_at(
    owner: &Arc<Package>,
    data: &[u8],
    transfer: &mut Transfer,
    local: &[Tgi],
    place: impl Fn(&mut native::State),
) -> Option<Vec<u64>> {
    let tree = Read::new(data)?;
    let mut used = HashSet::new();
    for id in &mut transfer.ids {
        *id = native::allocate(&used)?;
        used.insert(*id);
    }
    if !Arc::ptr_eq(owner, &scope::active_package().ok()??) {
        return None;
    }
    let mut created = Vec::new();
    let mut links = Vec::new();
    let mut drawn = Drawn::ahead(presets(&tree, transfer, local));
    for (index, &guid) in transfer.ids.iter().enumerate() {
        let Some(row) = tree.child(index as u32) else {
            continue;
        };
        let Some((mut item, fallback)) = read::object(&row, transfer, local) else {
            continue;
        };
        let original = item.catalog;
        let mut replaced = false;
        let imported = object_factory::import_object(
            guid,
            original,
            item.class.as_deref(),
            item.outfit.flatten(),
        );
        let prepared = if let Some(prepared) = imported {
            prepared
        } else {
            let Some((key, prepared)) = fallback
                .into_iter()
                .chain([Tgi {
                    group: 0,
                    ..original
                }])
                .filter(|k| k.type_id != 0 && *k != original)
                .find_map(|k| {
                    let outfit = item.outfit.flatten();
                    Some((k, object_factory::import_object(guid, k, None, outfit)?))
                })
            else {
                continue;
            };
            item.catalog = key;
            replaced = true;
            prepared
        };
        place(&mut item);
        embed(&mut item.extra, sim_storage::resource);
        let pose = item.pose;
        if native::install(guid, item, replaced).is_none() {
            object_factory::discard(prepared);
            continue;
        }
        if !replaced {
            reset_object_texture_once(guid, &mut drawn);
        }
        created.push(prepared);
        if let Some(pose) = pose.filter(|p| p.parent.is_some()) {
            links.push((guid, pose))
        }
    }
    Some(finish(
        links,
        // Native placement handles cycles, disabled slots and occupied holders.
        |(id, pose)| native::attach(id, pose),
        created,
        object_factory::Prepared::id,
        native::contains,
        object_factory::start_imported,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn scripts_start_when_all_objects_stand_in_their_slots() {
        let log = RefCell::new(Vec::new());
        let gone = RefCell::new(Vec::new());
        let kept = finish(
            vec![12_u64],
            |id| log.borrow_mut().push(("attach", id)),
            vec![10, 11, 12, 13, 14],
            |&id| id,
            |id| !gone.borrow().contains(&id),
            |id| {
                log.borrow_mut().push(("start", id));
                // The script of 12 removes an object that runs and one that waits.
                if id == 12 {
                    gone.borrow_mut().extend([10, 13]);
                }
                id != 11
            },
        );
        assert_eq!(kept, [12, 14]);
        assert_eq!(
            log.into_inner(),
            [
                ("attach", 12),
                ("start", 10),
                ("start", 11),
                ("start", 12),
                ("start", 14)
            ]
        );
    }

    #[test]
    fn a_placed_object_holds_its_design_and_programs() {
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: 1,
        };
        let design = key(0x044a_e110);
        let mut extra = native::Extras {
            design: Some(design),
            compositors: vec![key(TXTC), key(TXTF), key(0x00b2_d882)],
            inline: [(key(TXTF), vec![7])].into(),
            ..Default::default()
        };
        embed(&mut extra, |key| Some(key.type_id.to_le_bytes().to_vec()));
        assert_eq!(extra.inline.len(), 3);
        assert_eq!(extra.inline[&design], 0x044a_e110u32.to_le_bytes());
        assert_eq!(extra.inline[&key(TXTC)], TXTC.to_le_bytes());
        assert_eq!(extra.inline[&key(TXTF)], [7]);
    }
}
