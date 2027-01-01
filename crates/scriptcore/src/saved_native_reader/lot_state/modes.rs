//! World options survive a change of lot. The two entrance effects belong to
//! the current lot and must be released on leaving the editor.
use super::super::{
    destroy_dynamic_in, lot_main_entrance, manager_of_object, swarm, Reader, READERS,
};
use oh_world::native_objects::effect::EffectCommand;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

static BUY_DEBUG: AtomicU8 = AtomicU8::new(0);
static TESTING: AtomicU8 = AtomicU8::new(0);
static RESTRICT: AtomicU8 = AtomicU8::new(1);
static IMPRESSIONS: AtomicU8 = AtomicU8::new(1);

pub(crate) fn is_restricted() -> bool {
    RESTRICT.load(Relaxed) != 0
}

pub(crate) fn has_building(reader: &Reader, id: u64) -> bool {
    reader
        .room_markers
        .rooms(3, id)
        .is_some_and(|rooms| !rooms.is_empty())
        || super::super::lot_roster::contents(reader, id)
            .into_iter()
            .any(|guid| super::worth::shell(reader, guid))
}

/// In a residential building the editor admits only private space. Clearing
/// a roof also requires permission to alter the building itself, so even a
/// private sector cannot be removed while this restriction is active.
/// Callers already hold the reader and supply their package snapshot.
pub(in crate::saved_native_reader) fn floor_removal_restricted(
    reader: &Reader,
    package: &oh_dbpf::Package,
    id: u64,
) -> anyhow::Result<bool> {
    if !is_restricted() || !reader.play_mode.editor() {
        return Ok(false);
    }
    let class = match reader.lot_state.get(&id).and_then(|lot| lot.kind.as_ref()) {
        Some(kind) => kind.class,
        None => crate::save_handles::lot_kind(package, id)?.class,
    };
    Ok(class == 0 && has_building(reader, id))
}

pub(crate) fn restrict(value: i32) {
    if RESTRICT.swap(value as u8, Relaxed) != value as u8 {
        if let Some(lot) = crate::display_levels::active() {
            super::mark_worth_dirty(lot);
        }
    }
}

pub(crate) fn buy_debug(value: i32) {
    if BUY_DEBUG.swap(value as u8, Relaxed) != value as u8 {
        if let Ok(mut readers) = READERS.lock() {
            if let Some(reader) = readers.active.as_mut().filter(|r| r.play_mode.editor()) {
                update_debug_models(reader);
            }
        }
    }
}

fn update_debug_models(reader: &mut Reader) {
    let active = crate::display_levels::active();
    let mut lots = Vec::new();
    for (&id, lot) in &mut reader.lot_state {
        if lot.debug_visible && Some(id) != active {
            lots.push((id, false));
            lot.debug_visible = false;
        }
    }
    if let Some(id) = active.filter(|id| reader.lot_ids.contains(id)) {
        let shown = BUY_DEBUG.load(Relaxed) != 0 && reader.play_mode.editor();
        reader.lot_state.entry(id).or_default().debug_visible = shown;
        lots.push((id, shown));
    }
    for (id, shown) in lots {
        for guid in super::super::lot_roster::contents(reader, id) {
            if is_debug_model(reader, guid) {
                reader.world.set_scene_visible(guid, shown);
            }
        }
    }
}

fn is_debug_model(reader: &Reader, guid: u64) -> bool {
    reader
        .components
        .get(&guid)
        .and_then(|c| c.transfer.as_ref())
        .is_some_and(|model| is_debug(model.model_flags))
}

pub(in crate::saved_native_reader) fn is_debug(model_flags: u32) -> bool {
    model_flags != u32::MAX && model_flags >> 31 != 0
}

/// Debug models participate in normal scene visibility once their lot is
/// being edited. The flag never overrides hidden, hand or CAS state.
pub(in crate::saved_native_reader) fn model_visible(reader: &Reader, guid: u64) -> bool {
    !is_debug_model(reader, guid)
        || (BUY_DEBUG.load(Relaxed) != 0
            && reader.play_mode.editor()
            && crate::display_levels::active()
                .is_some_and(|id| id != 0 && manager_of_object(reader, guid) == Some(id)))
}

pub(crate) fn ads(value: i32) {
    IMPRESSIONS.store(value as u8, Relaxed);
}

/// The release export has no file argument. A diagnostic consumer can opt
/// into a snapshot using the same native trace sink as other world exports.
pub(crate) fn export_info() {
    let Some((world, lots, objects, editing)) = READERS.lock().ok().and_then(|r| {
        let reader = r.active.as_ref()?;
        Some((
            reader.handle,
            reader.lot_ids.len(),
            reader.world.len(),
            reader.play_mode.editor(),
        ))
    }) else {
        return;
    };
    crate::native::record_native_call("World", "World_ExportInfoImpl", || {
        vec![serde_json::json!({
            "world": world, "lots": lots, "objects": objects, "editor": editing,
            "buyDebug": BUY_DEBUG.load(Relaxed) != 0,
            "testingCheats": TESTING.load(Relaxed) != 0,
            "restrictBuildBuyInBuildings": is_restricted(),
            "inGameAds": IMPRESSIONS.load(Relaxed) != 0,
        })]
    });
}

pub(crate) fn testing(value: i32) {
    if TESTING.swap(value as u8, Relaxed) != value as u8 {
        refresh_entrance();
    }
}

fn edited(reader: &Reader) -> Option<u64> {
    let lot = crate::display_levels::active()?;
    (TESTING.load(Relaxed) != 0 && reader.play_mode.editor() && reader.lot_ids.contains(&lot))
        .then_some(lot)
}

fn edge(local: [f32; 3], [x0, z0, x1, z1]: [f32; 4]) -> ([f32; 3], [f32; 3]) {
    let [x, y, z] = local;
    let mid_x = (x0 + x1) * 0.5;
    let mid_z = (z0 + z1) * 0.5;
    let (_, center, normal) = [
        (x - x0, [x0, y, mid_z], [-1., 0., 0.]),
        (x1 - x, [x1, y, mid_z], [1., 0., 0.]),
        (z - z0, [mid_x, y, z0], [0., 0., -1.]),
        (z1 - z, [mid_x, y, z1], [0., 0., 1.]),
    ]
    .into_iter()
    .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
    .unwrap();
    (center, normal)
}

/// Snapshot placement before calling Swarm. Its effects and callbacks re-enter
/// the reader, so claim only effects whose world and active lot still match.
pub(crate) fn refresh_entrance() {
    let (owner, id, placement) = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        update_debug_models(reader);
        let active = edited(reader);
        let mut obsolete = Vec::new();
        for (&id, lot) in &mut reader.lot_state {
            if Some(id) != active {
                obsolete.extend(
                    std::mem::take(&mut lot.entrance_effects)
                        .into_iter()
                        .filter(|&x| x != 0),
                );
            }
        }
        for guid in obsolete {
            destroy_dynamic_in(reader, guid);
        }
        let Some(id) = active else { return };
        let Some(place) = reader
            .routing
            .as_ref()
            .and_then(|r| r.lots.iter().find(|p| p.id() == id))
        else {
            return;
        };
        (reader.handle, id, *place)
    };
    let Some(position) = lot_main_entrance(id) else {
        release(id, owner);
        return;
    };
    let (center, normal) = edge(placement.world_to_local(position), placement.local_bounds());
    let origin = placement.local_to_world([0.; 3]);
    let outward = placement.local_to_world(normal);
    let forward = std::array::from_fn(|i| outward[i] - origin[i]);
    let line = placement.local_to_world(center);
    let effects = [("lotEntranceArrow", position), ("lotEntranceLine", line)];
    for (index, (name, anchor)) in effects.into_iter().enumerate() {
        let mut guid = super::read(id, |lot| lot.entrance_effects[index]);
        if guid == 0 {
            guid = swarm::create(Some(name.into()));
            if guid == 0 {
                continue;
            }
            let Ok(mut readers) = READERS.lock() else {
                return;
            };
            let Some(reader) = readers.active.as_mut() else {
                return;
            };
            if owner != reader.handle {
                return;
            }
            if edited(reader) != Some(id)
                || reader.lot_state.entry(id).or_default().entrance_effects[index] != 0
            {
                destroy_dynamic_in(reader, guid);
                continue;
            }
            reader.lot_state.entry(id).or_default().entrance_effects[index] = guid;
        }
        let start = std::array::from_fn(|i| anchor[i] - 0.2 * forward[i]);
        swarm::set_frame(guid, start, forward, [0., 1., 0.]);
        swarm::transition(
            guid,
            EffectCommand::Start {
                transition: 0,
                notify: false,
            },
        );
    }
}

fn release(id: u64, owner: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.handle == owner) else {
        return;
    };
    discard(reader, id);
}

pub(super) fn discard(reader: &mut Reader, id: u64) {
    if let Some(lot) = reader.lot_state.get_mut(&id) {
        for guid in std::mem::take(&mut lot.entrance_effects) {
            if guid != 0 {
                destroy_dynamic_in(reader, guid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_edge_preserves_height_on_a_rectangular_lot() {
        assert_eq!(
            edge([1., 3., 19.5], [0., 0., 8., 20.]),
            ([4., 3., 20.], [0., 0., 1.])
        );
    }
}
