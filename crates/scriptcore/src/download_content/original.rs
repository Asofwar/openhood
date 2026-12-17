//! Original DownloadContent imports use one-dimensional VT_UI1 and VT_UI8
//! SAFEARRAYs. By-reference results are initialized SAFEARRAY** variables.
//! The managed aliases keep their existing pinned-buffer contract.
use super::{household, inventory, lot_bin, publish, sim_storage, streams::Transfer};
use crate::{native::safearray, social::passport::Destination};
use std::ffi::{c_void, OsString};

type Ptr = *mut c_void;

/// # Safety
/// Non-null inputs are borrowed SAFEARRAY descriptors. The three arrays
/// remain live until their contents have been copied.
unsafe fn input([keys, ids, script]: [Ptr; 3]) -> Option<Transfer> {
    // SAFETY: the common reader checks the element type and bounds and
    // releases every data lock before returning to application code.
    let (keys, ids, script) = unsafe {
        (
            safearray::read::<u8>(keys)?.unwrap_or_default(),
            safearray::read::<u64>(ids)?.unwrap_or_default(),
            safearray::read::<u8>(script)?.unwrap_or_default(),
        )
    };
    Transfer::decode(&keys, ids, script)
}

/// # Safety
/// The first three descriptors satisfy input(). Tags is a byte SAFEARRAY.
unsafe fn content([keys, ids, script, tags]: [Ptr; 4]) -> Option<(Transfer, Vec<u8>)> {
    if keys.is_null() || ids.is_null() || script.is_null() {
        return None;
    }
    // SAFETY: all four descriptors are borrowed for this call.
    unsafe {
        Some((
            input([keys, ids, script])?,
            safearray::read::<u8>(tags)?.unwrap_or_default(),
        ))
    }
}

/// # Safety
/// The caller lends four Automation arrays as specified by content().
pub(crate) unsafe fn export(
    ty: u32,
    id: u64,
    name: Option<Vec<u16>>,
    arrays: [Ptr; 4],
    shader: i64,
) -> i8 {
    let Some(name) = name else { return 0 };
    let Some((data, tags)) = (unsafe { content(arrays) }) else {
        return 0;
    };
    publish::items::export_data(ty, id, name, Some(data), Some(tags), shader)
}

/// # Safety
/// The caller lends four Automation arrays as specified by content().
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn invite(
    destination: Destination,
    passport: i32,
    index: u32,
    guid: i64,
    career: i64,
    level: i32,
    name: Option<Vec<u16>>,
    arrays: [Ptr; 4],
) -> i8 {
    if index >= 6 {
        return 0;
    }
    let Some((data, tags)) = (unsafe { content(arrays) }) else {
        return 0;
    };
    publish::items::invite_data(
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

/// # Safety
/// A non-null tags parameter is a live Automation byte array.
pub(crate) unsafe fn share(name: Option<OsString>, tags: Ptr, lot: bool) -> i8 {
    let Some(tags) = (unsafe { safearray::read::<u8>(tags) }) else {
        return 0;
    };
    publish::share_data(name, Some(tags.unwrap_or_default()), lot)
}

/// # Safety
/// The three arguments follow input()'s borrowed descriptor contract.
pub(crate) unsafe fn store_lot(id: u64, arrays: [Ptr; 3], date: i64) -> u64 {
    unsafe { input(arrays) }
        .and_then(|data| lot_bin::save(id, data, date))
        .unwrap_or_default()
}

/// # Safety
/// The three arguments follow input()'s borrowed descriptor contract.
pub(crate) unsafe fn store_household(id: u64, arrays: [Ptr; 3]) -> i8 {
    i8::from(
        unsafe { input(arrays) }
            .and_then(|data| household::save(id, data))
            .is_some(),
    )
}

/// # Safety
/// The three arguments follow input()'s borrowed descriptor contract.
pub(crate) unsafe fn store_inventory(arrays: [Ptr; 3]) -> u64 {
    unsafe { input(arrays) }.map_or(0, inventory::store_data)
}

/// # Safety
/// The three arguments follow input()'s borrowed descriptor contract.
pub(crate) unsafe fn save_sim(
    arrays: [Ptr; 3],
    name: Option<OsString>,
    outfit: [u8; 16],
    trait_index: i32,
    age_gender: u32,
) -> i8 {
    let Some(data) = (unsafe { input(arrays) }) else {
        return 0;
    };
    sim_storage::custom_data(data, name, outfit, trait_index, age_gender)
}

/// # Safety
/// The arrays are borrowed as for input(). Output is a separate, initialized
/// managed ResourceKey reference and remains writable through notification.
pub(crate) unsafe fn save_travel(arrays: [Ptr; 3], outfit: [u8; 16], output: Ptr) -> i8 {
    let Some(data) = (unsafe { input(arrays) }) else {
        return 0;
    };
    unsafe { sim_storage::travel_data(data, outfit, output) }
}

/// Hold freshly allocated descriptors until all three streams are available.
struct Array(Ptr);

impl Array {
    fn take(self) -> Ptr {
        let ptr = self.0;
        std::mem::forget(self);
        ptr
    }
}
impl Drop for Array {
    fn drop(&mut self) {
        // SAFETY: only an unpublished, exclusively owned descriptor reaches Drop.
        if let Err(error) = unsafe { safearray::release(self.0) } {
            eprintln!("Could not release content result: {error}");
        }
    }
}

/// # Safety
/// The caller lends three initialized SAFEARRAY** variables. An allocation
/// failure must leave the original references and their ownership intact.
unsafe fn publish(slots: [Ptr; 3], data: &Transfer) -> Option<()> {
    let table = sim_storage::key_table(&data.keys)?;
    let keys = Array(safearray::allocate_allow_empty(&table).ok()?);
    let ids = Array(safearray::allocate_allow_empty(&data.ids).ok()?);
    let script = Array(safearray::allocate_allow_empty(&data.script).ok()?);
    // SAFETY: every new descriptor is unlocked, owned and distinct. The
    // replacement consumes all descriptors even when a destination is locked.
    unsafe {
        safearray::adopt_all([
            (slots[0], keys.take()),
            (slots[1], ids.take()),
            (slots[2], script.take()),
        ])
    }
    .ok()
}

pub(crate) enum Source {
    Household(u64),
    Inventory(u64),
    Sim([u8; 16]),
}

/// # Safety
/// The three slots satisfy the by-reference contract of publish().
pub(crate) unsafe fn import(source: Source, slots: [Ptr; 3]) -> i8 {
    if slots.iter().any(|p| p.is_null()) {
        return 0;
    }
    // SAFETY: each service invokes its publisher synchronously at most once.
    let send = |data: &Transfer| unsafe { publish(slots, data) };
    match source {
        Source::Household(id) => household::import_to(id, send),
        Source::Inventory(id) => inventory::import_to(id, send),
        Source::Sim(key) => sim_storage::description_to(key, send),
    }
}

/// # Safety
/// Rotation and position are separate ushort references. The three arrays
/// satisfy publish() and are valid throughout the lot replacement.
pub(crate) unsafe fn place(id: u64, lot: u64, turn: Ptr, position: Ptr, slots: [Ptr; 3]) -> i8 {
    if turn.is_null() || position.is_null() || slots.iter().any(|p| p.is_null()) {
        return 0;
    }
    let (angle, align) = unsafe {
        (
            turn.cast::<u16>().read_unaligned(),
            position.cast::<u16>().read_unaligned(),
        )
    };
    // SAFETY: the publisher runs inside the transactional lot install.
    let Some(chosen) = lot_bin::restore(id, lot, angle, align, |data| unsafe {
        publish(slots, data)
    }) else {
        return 0;
    };
    unsafe { turn.cast::<u16>().write_unaligned(chosen) };
    1
}

/// # Safety
/// Output is a writable, initialized SAFEARRAY** variable for VT_UI1.
pub(crate) unsafe fn imported(out: Ptr, travel: i32) -> i32 {
    if out.is_null() {
        return 0;
    }
    let keys = sim_storage::imported_keys(travel);
    if keys.is_empty() {
        return 0;
    }
    let Ok(count) = i32::try_from(keys.len()) else {
        return 0;
    };
    let Some(bytes) = sim_storage::key_table(&keys) else {
        return 0;
    };
    if unsafe { safearray::replace_allow_empty(out, &bytes) }.is_err() {
        return 0;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::Tgi;

    #[test]
    fn original_array_contract_preserves_table_positions_and_full_width_ids() {
        let key = Tgi {
            type_id: 12,
            group: 8,
            instance: 55,
        };
        let data = Transfer {
            keys: vec![key, key],
            ids: vec![u64::MAX, 0, 12, 12],
            script: vec![0, 1, 255],
        };
        let mut values = [std::ptr::null_mut::<c_void>(); 3];
        let slots = values
            .each_mut()
            .map(|slot| std::ptr::from_mut(slot).cast());
        // SAFETY: three initialized local ref variables own all descriptors.
        unsafe {
            publish(slots, &data).unwrap();
            assert_eq!(input(values), Some(data.clone()));
            assert!(input([values[0], values[2], values[1]]).is_none());
            assert!(publish(
                [slots[0], std::ptr::null_mut(), slots[2]],
                &Transfer::default()
            )
            .is_none());
            assert_eq!(input(values), Some(data));
            publish(slots, &Transfer::default()).unwrap();
            assert_eq!(input(values), Some(Transfer::default()));
            for value in values {
                safearray::release(value).unwrap();
            }
        }
    }
}
