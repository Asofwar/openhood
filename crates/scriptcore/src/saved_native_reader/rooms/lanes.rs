//! Lanes of the objects with portals, asked for as their scripts do.

use oh_formats::lot::managers;

use super::*;
use crate::saved_native_reader::{placement::is_on_platform, slot_enabled};

/// Room definition of the platform grid.
const PLATFORM: i32 = 3;
const HUMAN_ADULT: u32 = 0x120;

pub(crate) struct Owner {
    pub(crate) guid: u64,
    pub(crate) catalog: Option<Tgi>,
    /// Routing rows of its slot table.
    pub(crate) table: Option<usize>,
    /// "Platform" or "Pool", from the lists of the lot.
    pub(crate) kind: Option<&'static str>,
    /// World X/Z and level of both ends of each portal.
    pub(crate) portals: Vec<[([f32; 2], i32); 2]>,
}

/// Every placed object with portals.
pub(crate) fn owners() -> Vec<Owner> {
    let readers = READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    let routing = reader.routing.as_ref().expect("routing");
    let mut owners = Vec::new();
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .expect("mounted package");
    let list = |lot, type_id, read: fn(&[u8]) -> Result<Vec<u64>, lot::Error>| {
        let key = Tgi {
            type_id,
            group: 0,
            instance: lot,
        };
        resource(&package, key)
            .expect("readable list")
            .map_or_else(Vec::new, |bytes| read(&bytes).expect("valid list"))
    };
    let kind = |lot, guid| {
        if list(lot, managers::PLATFORMS_TYPE, managers::platform_owners).contains(&guid) {
            Some("Platform")
        } else if list(lot, managers::POOLS_TYPE, managers::pool_owners).contains(&guid) {
            Some("Pool")
        } else {
            None
        }
    };
    for handle in 0..u32::try_from(reader.world.len() * 2).expect("object count") {
        let Some(object) = reader.world.get(handle) else {
            continue;
        };
        let lot = reader.locations.get(&object.guid).map_or(0, |l| l.lot);
        let Some(placement) = routing.lots.iter().find(|p| p.id() == lot) else {
            continue;
        };
        let end = |end: oh_formats::lot_routing::PortalEndpoint| {
            let [x, _, z] = placement.local_to_world([end.x, 0., end.z]);
            ([x, z], end.level)
        };
        let portals: Vec<_> = routing
            .portals_for_owner(lot, object.guid)
            .map(|portal| [end(portal.start), end(portal.end)])
            .collect();
        if !portals.is_empty() {
            owners.push(Owner {
                guid: object.guid,
                catalog: object.catalog,
                table: object.slot_resource.map(|key| {
                    crate::slots::find_slot_resource(key, |bytes| {
                        Ok(lot::parse_routing_slots(bytes)?.len())
                    })
                    .expect("readable slot table")
                    .unwrap_or_default()
                }),
                kind: kind(lot, object.guid),
                portals,
            });
        }
    }
    owners.sort_by_key(|owner| owner.guid);
    owners
}

/// Script name of a lane's slot.
pub(crate) fn slot(kind: &str, side: &str, lane: usize) -> u32 {
    crate::object_factory::override_id(&format!("RoutingSlot_{kind}_{side}{lane}"))
}

pub(crate) fn position(owner: u64, slot: u32, exit: bool) -> [f32; 3] {
    crate::slots::slot_position(owner, slot, HUMAN_ADULT, exit.into())
}

fn platform_room(owner: u64, slot: u32) -> i16 {
    let mut location = [0_u8; 12];
    let at = crate::slots::slot_position(owner, slot, 0, 0);
    crate::saved_native_reader::component_queries::lot_location_at_floor(
        at,
        location.as_mut_ptr().cast(),
        PLATFORM,
    );
    i16::from_le_bytes([location[10], location[11]])
}

/// Those of the lanes with nothing in the way of the Sim at either slot.
pub(crate) fn clear_lanes(owner: u64, sim: [f32; 3], lanes: &[usize], guid: u64) -> Vec<usize> {
    let sides = if is_on_platform(sim) == 0 {
        ["Outside", "Inside"]
    } else {
        ["Inside", "Outside"]
    };
    let clear = |lane, side, exit| {
        let name = slot("Platform", side, lane);
        let options = [4 << 32, 0];
        crate::saved_native_reader::slot_obstruction(
            owner,
            name,
            false,
            options,
            guid,
            HUMAN_ADULT,
            exit,
        ) == 0
    };
    let mut lanes = lanes.to_vec();
    lanes.retain(|&lane| clear(lane, sides[0], false) && clear(lane, sides[1], true));
    lanes
}

/// The lanes a platform's script may give to a Sim at `sim` whose path meets
/// the platform at `start`.
pub(crate) fn platform_lanes(owner: u64, sim: [f32; 3], start: [f32; 3]) -> Vec<usize> {
    let lanes = built_slots(owner).expect("slots").len() / 2;
    let side = if is_on_platform(sim) == 0 {
        "Outside"
    } else {
        "Inside"
    };
    let room = crate::saved_native_reader::room_at_position(start, PLATFORM);
    (0..lanes)
        .filter(|&lane| {
            let name = slot("Platform", side, lane);
            slot_enabled(owner, name) != 0 && platform_room(owner, name) == room
        })
        .collect()
}
