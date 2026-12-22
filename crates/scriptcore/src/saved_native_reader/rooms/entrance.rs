//! Current lot entrance used by the front-door, location and route queries.

use super::{portals, query, Package, Reader};
use oh_formats::lot_routing::LotPlacement;

fn placement(reader: &Reader, lot: u64) -> Option<LotPlacement> {
    if lot == 0 || lot == u64::MAX || lot == reader.global_object_group {
        return None;
    }
    reader
        .routing
        .as_ref()?
        .lots
        .iter()
        .copied()
        .find(|p| p.id() == lot)
}

pub(crate) fn set_front_door(lot: u64, owner: u64, mode: u32) -> bool {
    if !matches!(mode, 1 | 2) {
        return false;
    }
    let changed = query("World_SetLotFrontDoorImpl", lot, |reader, package| {
        if placement(reader, lot).is_none() {
            return Ok(false);
        }
        if owner != 0
            && !portals(reader, package, lot, |map| {
                Ok(map
                    .lot
                    .connectivity
                    .portal_list
                    .iter()
                    .any(|p| p.owner == owner))
            })?
        {
            return Ok(false);
        }
        let mut state = reader.portal_edits.entrance(lot);
        if !state.select(mode, owner) {
            return Ok(false);
        }
        reader.portal_edits.set_entrance(lot, state);
        Ok(true)
    });
    if changed {
        crate::saved_native_reader::lot_state::modes::refresh_entrance();
    }
    changed
}

pub(crate) fn uses_point(lot: u64) -> bool {
    query(
        "World_LotIsEntranceFromTargetPointImpl",
        lot,
        |reader, _| {
            Ok(placement(reader, lot).is_some() && reader.portal_edits.entrance(lot).enabled)
        },
    )
}

pub(crate) fn point(lot: u64) -> [f32; 3] {
    query("World_LotGetEntraceTargetPointImpl", lot, |reader, _| {
        Ok(placement(reader, lot)
            .map(|frame| frame.local_to_world(reader.portal_edits.entrance(lot).point))
            .unwrap_or_default())
    })
}

pub(crate) fn set_point(lot: u64, enabled: bool, point: [f32; 3]) {
    if enabled && !point.into_iter().all(f32::is_finite) {
        return;
    }
    let changed = query(
        "World_LotSetEntranceByTargetPointImpl",
        lot,
        |reader, package| {
            let Some(frame) = placement(reader, lot) else {
                return Ok(false);
            };
            let mut state = reader.portal_edits.entrance(lot);
            if enabled {
                state.point = frame.world_to_local(point);
            }
            state.enabled = enabled;
            state.refresh_boundary = true;
            reader.portal_edits.set_entrance(lot, state);
            if let Some(rebuilt) = portals(reader, package, lot, |map| {
                Ok(Some((*map.lot.connectivity).clone()))
            })? {
                reader.portal_edits.cache_entrance(lot, rebuilt);
            }
            Ok(true)
        },
    );
    if changed {
        crate::saved_native_reader::lot_state::modes::refresh_entrance();
    }
}

/// Use the adjusted portal's current start, including any shift along the
/// edge. Looking the owner up in the original table would lose this shift.
pub(in crate::saved_native_reader) fn boundary(
    reader: &Reader,
    package: &Package,
    lot: u64,
) -> Option<([f32; 2], i32)> {
    let frame = placement(reader, lot)?;
    portals(reader, package, lot, |map| {
        let current = &map.lot.connectivity;
        let start = current
            .areas
            .get(usize::from(current.shared_area))
            .and_then(|area| area.portals.get(current.main_entrance as usize))
            .and_then(|p| p.as_deref())
            .map(|portal| portal.ends[0]);
        Ok(start.map(|p| {
            let [x, _, z] = frame.local_to_world([p.x, 0., p.z]);
            ([x, z], p.level.max(0))
        }))
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use crate::route_search::{
        planner::portal_cost::PortalObject, portal_edits::PortalEdits, world_portals::LotPortals,
    };
    use std::sync::Arc;

    #[test]
    fn clearing_one_mode_keeps_target_and_auto_falls_back_to_calculated() {
        let mut edits = PortalEdits::default();
        let mut state = edits.entrance(8);
        state.enabled = true;
        state.point = [4., 0., 7.];
        assert!(!state.select(0, 100));
        assert!(state.select(1, 0));
        assert!(state.enabled);
        assert!(state.select(2, 101));
        assert!(!state.enabled);
        assert!(state.select(1, 100));
        let mut lot = LotPortals::default();
        for owner in [101, 100] {
            lot.connectivity_mut()
                .portal_list
                .push(Arc::new(PortalObject {
                    owner,
                    ..Default::default()
                }));
        }
        state.apply(lot.connectivity_mut());
        assert_eq!(lot.front_door(0), 100);
        lot.connectivity_mut().portal_list.reverse();
        state.apply(lot.connectivity_mut());
        assert_eq!(lot.front_door(1), 100);
        assert!(state.select(1, 0));
        state.apply(lot.connectivity_mut());
        assert_eq!(lot.front_door(0), 101);
        edits.set_entrance(8, state);
        assert_eq!(edits.entrance(8).point, [4., 0., 7.]);
        assert_eq!(edits.entrance(9).point, [0.; 3]);
    }
}
