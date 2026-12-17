//! Per-lot changes made after loading. State dies with its saved world.
use super::READERS;
use crate::save_handles::LotKind;

pub(crate) mod deck;
pub(crate) mod hand;
pub(crate) mod houseboat;
pub(crate) mod land;
pub(crate) mod lifecycle;
pub(crate) mod modes;
pub(crate) mod trees;
pub(crate) mod tuning;
pub(crate) mod worth;

#[derive(Default)]
pub(super) struct Lot {
    dark: bool,
    pub(super) roofs: super::roofs::State,
    pub(super) weather: super::world_weather::Lot,
    attachment: Option<houseboat::Attachment>,
    kind: Option<LotKind>,
    text: [Option<(u64, Vec<u16>)>; 2],
    // Separate invalidation for ordinary structures, ordinary contents
    // and the two matching sets of apartment totals.
    worth_dirty: [bool; 4],
    worth: worth::Cache,
    entrance_effects: [u64; 2],
    debug_visible: bool,
    build_revision: u64,
}

pub(super) fn change(id: u64, f: impl FnOnce(&mut Lot)) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) {
        f(reader.lot_state.entry(id).or_default());
    }
}

pub(super) fn read<T: Default>(id: u64, f: impl FnOnce(&Lot) -> T) -> T {
    READERS
        .lock()
        .ok()
        .and_then(|r| {
            let reader = r.active.as_ref()?;
            reader.lot_state.get(&id).map(f)
        })
        .unwrap_or_default()
}

/// Empty names survive as explicit overrides even if the saved descriptor
/// held a localized key. Keep UTF-16 data intact across script calls.
pub(crate) fn set_name(id: u64, description: bool, value: Option<Vec<u16>>) {
    let units = value.unwrap_or_default();
    let hash = if units.is_empty() {
        0
    } else {
        super::component_queries::localization_hash(&units)
    };
    change(id, |lot| {
        lot.text[usize::from(description)] = Some((hash, units))
    });
}

pub(super) fn text(id: u64, index: usize) -> Option<(u64, Vec<u16>)> {
    read(id, |lot| lot.text.get(index).cloned().flatten())
}

#[cfg(native_stubs)]
pub(crate) fn set_uncharted(id: u64, radius: f32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(r) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) {
        r.discovery.set(id, radius);
    }
}

pub(crate) fn set_dark(id: u64, enabled: bool) {
    change(id, |lot| lot.dark = enabled);
}

/// Both the scene worker and the script query read the same flag.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_dark_lot_v1(id: u64) -> i8 {
    i8::from(read(id, |lot| lot.dark))
}

/// The package lock must not be taken while holding the reader. Retain
/// the world identity across the slow path and keep concurrently made edits.
fn with_kind<T>(
    id: u64,
    entry: &'static str,
    apply: impl FnOnce(&mut LotKind, &mut [bool; 4], &mut u64) -> T,
) -> Option<Option<T>> {
    let owner = {
        let mut readers = READERS.lock().ok()?;
        let reader = readers
            .active
            .as_mut()
            .filter(|r| r.lot_ids.contains(&id))?;
        let lot = reader.lot_state.entry(id).or_default();
        if let Some(kind) = lot.kind.as_mut() {
            return Some(Some(apply(
                kind,
                &mut lot.worth_dirty,
                &mut lot.build_revision,
            )));
        }
        reader.handle
    };
    let loaded = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .and_then(|p| crate::save_handles::lot_kind(&p, id).ok());
    let mut readers = READERS.lock().ok()?;
    let reader = readers
        .active
        .as_mut()
        .filter(|r| r.handle == owner && r.lot_ids.contains(&id))?;
    let lot = reader.lot_state.entry(id).or_default();
    if lot.kind.is_none() {
        lot.kind = loaded
    }
    let Some(kind) = lot.kind.as_mut() else {
        *reader.unimplemented.entry(entry).or_default() += 1;
        return Some(None);
    };
    Some(Some(apply(
        kind,
        &mut lot.worth_dirty,
        &mut lot.build_revision,
    )))
}

pub(super) fn kind<T>(
    id: u64,
    entry: &'static str,
    get: impl FnOnce(&LotKind) -> T,
) -> Option<Option<T>> {
    with_kind(id, entry, |kind, _, _| get(kind))
}

pub(crate) fn native_members(id: u64) -> Option<Vec<u64>> {
    let readers = READERS.lock().ok()?;
    let reader = readers
        .active
        .as_ref()
        .filter(|r| r.lot_ids.contains(&id))?;
    Some(
        super::lot_roster::contents(reader, id)
            .into_iter()
            .filter(|guid| {
                !reader.dynamic.get(guid).is_some_and(|d| d.script.is_some())
                    && !reader
                        .components
                        .get(guid)
                        .is_some_and(|c| c.script_class.is_some())
            })
            .collect(),
    )
}

pub(crate) fn export_kind(id: u64) -> Option<(u32, u32, f32, f32, bool, bool)> {
    kind(id, "DownloadContent_StoreLotContentsImpl", |k| {
        (
            k.class,
            k.subtype,
            k.beautiful_vista,
            k.additional_property_value,
            k.build_buy_enabled,
            k.houseboat,
        )
    })?
}

pub(crate) fn additional(id: u64) -> f32 {
    kind(id, "World_GetLotAdditionalPropertyValue", |k| {
        k.additional_property_value
    })
    .flatten()
    .unwrap_or_default()
}

fn classify(kind: &mut LotKind, class: u32) {
    if kind.class != class {
        kind.class = class;
        kind.subtype = 0;
    }
}

fn subtype(kind: &mut LotKind, class: u32, value: u32) {
    if kind.class == class {
        kind.subtype = value;
    }
}

pub(crate) fn set_class(id: u64, class: u32) {
    let _ = with_kind(id, "World_SetLotType", |kind, dirty, revision| {
        if kind.class != class {
            classify(kind, class);
            dirty.fill(true);
            *revision = revision.wrapping_add(1);
        }
    });
}

pub(crate) fn set_subtype(id: u64, class: u32, value: u32) {
    let entry = if class == 0 {
        "World_SetResidentialLotSubType"
    } else {
        "World_SetCommercialLotSubType"
    };
    let _ = with_kind(id, entry, |kind, _, _| subtype(kind, class, value));
}

pub(crate) fn set_build_buy(id: u64, enabled: bool) {
    let _ = with_kind(
        id,
        "World_SetLotBuildBuyEnabledFlag",
        |kind, dirty, revision| {
            if kind.build_buy_enabled != enabled {
                kind.build_buy_enabled = enabled;
                dirty.fill(true);
                *revision = revision.wrapping_add(1);
            }
        },
    );
}

pub(crate) fn mark_worth_dirty(id: u64) {
    change(id, worth::dirty);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_changes_clear_only_the_current_subtype() {
        let mut lot = LotKind {
            class: 0,
            subtype: 4,
            beautiful_vista: 3.0,
            dimensions: [12, 24],
            additional_property_value: -1.125,
            build_buy_enabled: false,
            houseboat: true,
        };
        classify(&mut lot, 0);
        subtype(&mut lot, 1, 10);
        assert_eq!(lot.subtype, 4);
        classify(&mut lot, 1);
        assert_eq!(lot.subtype, 0);
        subtype(&mut lot, 1, 12);
        subtype(&mut lot, 0, 9);
        assert_eq!(lot.subtype, 12);
        classify(&mut lot, u32::MAX);
        assert_eq!(lot.subtype, 0);
        assert!(lot.houseboat);
        assert!(!lot.build_buy_enabled);
    }
}
