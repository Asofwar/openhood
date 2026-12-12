//! `World_FindGoodLocationForSpecialLotObject` over the mounted save.
//!
//! The search walks a lot's edges and inner rings for a place where the
//! object passes the lot placement test. OpenHood reproduces that test only
//! for catalog objects whose test reduces to the lot bounds, the level
//! range and the room of room definition 1 (the residential mailbox and
//! trash can); others, and searches that reach the random last stage, are
//! unsupported.

use super::{record_unimplemented, READERS};
use crate::save_handles::{special_lot, SpecialLot};
use crate::special_lot_placement::{self, Candidate, CatalogPlacement};

const ENTRY: &str = "World_FindGoodLocationForSpecialLotObject";
/// Angles above this (a little over a full turn, not the exact turn) are
/// brought into one turn when a lot loads.
#[allow(clippy::approx_constant)]
const FULL_TURN_LIMIT: f32 = 6.283_19;

/// A placed object's position and rotation.
pub(crate) type Placement = ([f32; 3], [f32; 4]);

/// The lot's rotation as the lot keeps it: a stored angle past a full turn
/// is reduced by whole turns; negative angles stay.
fn lot_angle(heading: f32) -> f32 {
    if heading > FULL_TURN_LIMIT {
        let turn = std::f32::consts::TAU;
        heading - (heading / turn).floor() * turn
    } else {
        heading
    }
}

/// Lot-local to world, built like the lot's matrix from the rotation about
/// Y by the lot angle.
fn to_world(lot: &SpecialLot, [x, y, z]: [f32; 3]) -> [f32; 3] {
    let half = lot_angle(lot.heading) * 0.5;
    let (s, c) = half.sin_cos();
    let cos = 1. - 2. * s * s;
    let sin = 2. * s * c;
    let [tx, ty, tz] = lot.origin;
    [cos * x + sin * z + tx, y + ty, -sin * x + cos * z + tz]
}

fn catalog(
    object: &oh_world::native_objects::NativeObjectState,
    footprint: bool,
) -> Option<CatalogPlacement> {
    let key = object.catalog?;
    let data = crate::object_factory::catalog_resource(key).ok()??;
    let objd = oh_formats::objd::parse(&data).ok()?;
    Some(CatalogPlacement {
        object_flags: objd.object_flags,
        secondary_flags: objd.secondary_flags,
        wall_placement: objd.wall_placement,
        wall_cutouts: objd.wall_cutouts.len(),
        build_categories: objd.build_categories,
        placement_masks: objd.placement_masks,
        footprint,
    })
}

/// `Ok(None)` is the game's `false`; `Err(())` an answer OpenHood cannot give.
fn find(object: u64, near: u64, lot_id: u64) -> Result<Option<Placement>, ()> {
    let package = crate::save_resource_scope::active_package()
        .map_err(|_| ())?
        .ok_or(())?;
    let readers = READERS.lock().map_err(|_| ())?;
    let reader = readers.active.as_ref().ok_or(())?;
    let Some(state) = reader
        .world
        .handle_for_guid(object)
        .and_then(|handle| reader.world.get(handle))
    else {
        return Ok(None);
    };
    if lot_id == reader.global_object_group || !reader.lot_ids.contains(&lot_id) {
        return Ok(None);
    }
    if state.spatial.sim {
        return Err(());
    }
    let profile = catalog(state, reader.footprints.contains_key(&object)).ok_or(())?;
    if !profile.only_rooms_matter() {
        return Err(());
    }
    let lot = special_lot(&package, lot_id).map_err(|_| ())?;
    let midpoints = lot.size.midpoints();
    let world_midpoints = midpoints.map(|[x, z]| to_world(&lot, [x, 0., z]));
    let near_edge = (near != 0)
        .then(|| reader.world.world_pose(near))
        .flatten()
        .map(|pose| {
            let mut best = (0, f32::MAX);
            for (edge, point) in world_midpoints.iter().enumerate() {
                let d: [f32; 3] = std::array::from_fn(|axis| point[axis] - pose.position[axis]);
                let distance = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
                if distance < best.1 {
                    best = (edge, distance);
                }
            }
            best.0
        });
    let street_edge = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.roads.as_ref())
        .map_or(0, |roads| {
            roads.street_edge(world_midpoints.map(|[x, _, z]| [x, z]))
        });
    let [lowest, highest] = lot.level_range;
    let level_zero = lowest <= 0 && 0 <= highest;
    let found =
        special_lot_placement::search(lot.size, near_edge, street_edge, |candidate, modes| {
            if !level_zero {
                return Ok(false);
            }
            if modes.check_lot_objects {
                let room = lot
                    .level_zero_room([candidate.x, candidate.z])
                    .map_err(|_| ())?;
                if room != 0 {
                    return Ok(false);
                }
            }
            Ok(true)
        })?;
    let Candidate { x, z, facing } = found;
    let height = lot.floor([x, z]).map_err(|_| ())?;
    let position = to_world(&lot, [x, height, z]);
    let angle = lot_angle(lot.heading) + special_lot_placement::facing_angle(facing);
    let (sin, cos) = (angle * 0.5).sin_cos();
    Ok(Some((position, [0., sin, 0., cos])))
}

/// The answer for the managed call: `None` is `false`. An answer OpenHood
/// cannot give is recorded as unimplemented and answers `false`.
pub(crate) fn find_location(object: u64, near: u64, lot: u64) -> Option<Placement> {
    find(object, near, lot).unwrap_or_else(|()| {
        record_unimplemented(ENTRY);
        None
    })
}
