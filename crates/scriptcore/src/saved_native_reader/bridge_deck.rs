//! Whether a road bridge deck may give the ground height at a point.
//!
//! A bridge's setup reads the bridge object's three routing slots and, unless
//! the bridge spline keeps its shape, replaces the spline by the straight line
//! from the first slot to the last. OpenHood does not model the deck heights
//! nor when the setup runs, so it only rules a bridge out where neither the
//! saved spline nor that line can hold the point.

use oh_formats::lot;

use super::Reader;

/// Routing slot names the bridge setup reads, first and last.
const FIRST_SLOT: u32 = 0x5D21_45D9;
const LAST_SLOT: u32 = 0x9D1B_9A27;
/// Routing slots a bridge object needs for its setup.
const SLOT_COUNT: usize = 3;

/// Whether some bridge deck may hold the point.
pub(super) fn may_hold(reader: &Reader, point: [f32; 2]) -> bool {
    let Some(roads) = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.roads.as_ref())
    else {
        return false;
    };
    roads.may_reach_bridge_deck(point, |object| rebuilt_line(reader, object))
}

/// The straight line the setup of the bridge `object` would give, in world
/// X and Z: `Ok(None)` when the object cannot be set up, `Err(())` when
/// OpenHood cannot tell.
fn rebuilt_line(reader: &Reader, object: u64) -> Result<Option<[[f32; 2]; 2]>, ()> {
    let handle = reader.world.handle_for_guid(object).ok_or(())?;
    let saved = reader.world.get(handle).ok_or(())?;
    let key = saved.slot_resource.ok_or(())?;
    let slots = crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_routing_slots(bytes)?))
        .map_err(|_| ())?;
    if slots.len() != SLOT_COUNT {
        return Ok(None);
    }
    let pose = reader.world.world_pose(object).ok_or(())?;
    let end = |name: u32| -> Result<[f32; 2], ()> {
        let slot = slots.iter().find(|slot| slot.name_hash == name).ok_or(())?;
        let [x, _, z] = pose.transform_point(slot.matrix.map(|row| row[3]));
        [x, z]
            .into_iter()
            .all(f32::is_finite)
            .then_some([x, z])
            .ok_or(())
    };
    Ok(Some([end(FIRST_SLOT)?, end(LAST_SLOT)?]))
}
