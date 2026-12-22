//! `World_FindGoodLocationForSpecialLotObject` over the mounted save.
//!
//! The search walks a lot's edges and inner rings for a place where the
//! object passes the lot placement test of `placement::subject`, with the
//! relaxations of each stage. What that test cannot answer, and a search
//! that reaches the random last stage, are unsupported.

use super::{
    ground_height,
    placement::{allowance, refuse, trace, PlacementSubject, PlacementTest},
    record_unimplemented, READERS,
};
use crate::{
    route_plan::Unsupported,
    route_search::{
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::WorldSources,
    },
    save_handles::{special_lot, SpecialLot},
    special_lot_placement::{self, Candidate},
};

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

/// `Ok(None)` is the game's `false`; an error an answer OpenHood cannot give.
fn find(object: u64, near: u64, lot: u64) -> Result<Option<Placement>, Unsupported> {
    // A managed overlap exception is asked between runs, without the lock.
    // Places that an earlier run decided are not tested again.
    allowance::scope(|| {
        let mut decided = Vec::new();
        loop {
            let found = run(object, near, lot, &mut decided);
            if !allowance::ask() {
                return found;
            }
        }
    })
}

fn run(
    object: u64,
    near: u64,
    lot_id: u64,
    decided: &mut Vec<bool>,
) -> Result<Option<Placement>, Unsupported> {
    let about = || format!("object={object:016X} near={near:016X} lot={lot_id:016X}");
    let Some(package) = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?
    else {
        return refuse("special_lot_package", about);
    };
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return refuse("special_lot_reader", about);
    };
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
        return refuse("special_lot_sim", about);
    }
    let mut subject = PlacementSubject::for_special_lot(reader, object)?;
    let ground = |x, z| ground_height(reader, &package, x, z);
    let Some(world) = SavedSearchWorld::from_routing(
        reader,
        &package,
        &reader.routes.cache,
        &ground,
        WorldSources::default(),
        RouteFilter::default(),
        None,
    ) else {
        return refuse("special_lot_map", about);
    };
    let Ok(lot) = special_lot(&package, lot_id) else {
        return refuse("special_lot_resources", about);
    };
    let midpoints = lot.size.midpoints();
    let world_midpoints = midpoints.map(|[x, z]| to_world(&lot, [x, 0., z]));
    let near_edge = (near != 0)
        .then(|| reader.world.transform_pose(near))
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
    let mut index = 0;
    let mut stopped = false;
    let mut test = |candidate: Candidate, modes: special_lot_placement::Modes| {
        if !level_zero {
            return Ok(false);
        }
        let local = [candidate.x, candidate.z];
        if modes.outside {
            let room = lot.level_zero_room(local).map_err(|_| Unsupported)?;
            if room != 0 {
                return Ok(false);
            }
        }
        subject.allow_uneven(modes.relaxed);
        let test = PlacementTest {
            lot: lot_id,
            local,
            angle: special_lot_placement::facing_angle(candidate.facing),
            options: 0,
            height: 0.,
            ignored: &[],
        };
        subject.can_place(&world, test)
    };
    let found =
        special_lot_placement::search(lot.size, near_edge, street_edge, |candidate, modes| {
            let place = index;
            index += 1;
            if let Some(&fits) = decided.get(place) {
                return Ok(fits);
            }
            match test(candidate, modes) {
                Ok(fits) if !allowance::waiting() => {
                    decided.push(fits);
                    Ok(fits)
                }
                _ => {
                    stopped = true;
                    Err(())
                }
            }
        });
    let Candidate { x, z, facing } = match found {
        Ok(found) => found,
        Err(()) if stopped => return Err(Unsupported),
        Err(()) => return refuse("special_lot_random", about),
    };
    let height = lot.floor([x, z]).map_err(|_| Unsupported)?;
    let position = to_world(&lot, [x, height, z]);
    let angle = lot_angle(lot.heading) + special_lot_placement::facing_angle(facing);
    let (sin, cos) = (angle * 0.5).sin_cos();
    Ok(Some((position, [0., sin, 0., cos])))
}

/// The answer for the managed call: `None` is `false`. An answer OpenHood
/// cannot give is recorded as unimplemented and answers `false`.
pub(crate) fn find_location(object: u64, near: u64, lot: u64) -> Option<Placement> {
    find(object, near, lot).unwrap_or_else(|Unsupported| {
        trace("special_lot", || {
            format!("object={object:016X} near={near:016X} lot={lot:016X}")
        });
        record_unimplemented(ENTRY);
        None
    })
}

#[cfg(test)]
#[path = "special_lot/installed_tests.rs"]
mod installed_tests;
