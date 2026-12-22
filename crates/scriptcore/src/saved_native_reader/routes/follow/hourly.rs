//! Where a Sim is and how far along its route, for the hourly Sim trace.
//! See docs/scriptcore/LiveSession.md.

use super::super::super::{outside, scene_entry, READERS};

/// Writes the world position, the distance walked on the current route and
/// how many plans of this Sim found no route since the world was loaded.
/// Then the opacity its scripts gave the model, whether a view of its lot
/// draws the model, its room, and the answer of `World_IsPositionOutside`.
/// A part that is not known stays NaN. The result is 1 with a route in
/// progress, 0 without one and -1 without a saved world.
///
/// A Sim in a car or in somebody's arms has no route of its own. Then
/// `carrier` is the nearest object above it that follows one, with the result
/// 2 and the carrier's distance, or else the object it is attached to.
///
/// Reads only. It leaves no trace line and records no unsupported call.
#[no_mangle]
pub extern "system" fn oh_sim_hour_v2(
    guid: u64,
    out: Option<&mut [f32; 9]>,
    carrier: Option<&mut u64>,
) -> i32 {
    let (Some(out), Some(carrier)) = (out, carrier) else {
        return -1;
    };
    let result = read(guid, out, carrier);
    // This query takes the reader lock itself.
    if !out[0].is_nan() {
        if let Ok(outside) = outside([out[0], out[1], out[2]]) {
            out[8] = f32::from(u8::from(outside));
        }
    }
    result
}

fn read(guid: u64, out: &mut [f32; 9], carrier: &mut u64) -> i32 {
    *out = [f32::NAN; 9];
    *carrier = 0;
    let Ok(readers) = READERS.read() else {
        return -1;
    };
    let Some(reader) = readers.active.as_ref() else {
        return -1;
    };
    if let Some(pose) = reader.world.world_pose(guid) {
        out[..3].copy_from_slice(&pose.position);
        out[6] = f32::from(u8::from(scene_entry::model_visible(reader, guid)));
    }
    if let Some(opacity) = reader.world.model_opacity(guid) {
        out[5] = opacity;
    }
    if let Some(room) = scene_entry::location(reader, guid).and_then(|at| at.room) {
        out[7] = f32::from(room);
    }
    let refused = reader.routes.refused_plans.borrow();
    out[4] = refused.get(&guid).copied().unwrap_or(0) as f32;
    let parent = |guid| {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        Some(object.transform?.parent?.guid)
    };
    *carrier = parent(guid).unwrap_or(0);
    // The world holds no cycle of parents; the bound only limits the work.
    let mut next = Some(guid);
    for _ in 0..8 {
        let Some(at) = next else { break };
        if let Some(follower) = reader.routes.followers.get(&at) {
            out[3] = follower.motion.distance();
            if at == guid {
                return 1;
            }
            *carrier = at;
            return 2;
        }
        next = parent(at);
    }
    0
}
