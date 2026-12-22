//! Where a Sim is and how far along its route, for the hourly Sim trace.
//! See docs/scriptcore/LiveSession.md.

use super::super::super::READERS;

/// Writes the world position, the distance walked on the current route and
/// how many plans of this Sim found no route since the world was loaded.
/// A part that is not known stays NaN. The result is 1 with a route in
/// progress, 0 without one and -1 without a saved world.
///
/// A Sim in a car or in somebody's arms has no route of its own. Then
/// `carrier` is the nearest object above it that follows one, with the result
/// 2 and the carrier's distance, or else the object it is attached to.
///
/// Reads only. It leaves no trace line and records no unsupported call.
#[no_mangle]
pub extern "system" fn oh_sim_hour_v1(
    guid: u64,
    out: Option<&mut [f32; 5]>,
    carrier: Option<&mut u64>,
) -> i32 {
    let (Some(out), Some(carrier)) = (out, carrier) else {
        return -1;
    };
    *out = [f32::NAN; 5];
    *carrier = 0;
    let Ok(readers) = READERS.read() else {
        return -1;
    };
    let Some(reader) = readers.active.as_ref() else {
        return -1;
    };
    if let Some(pose) = reader.world.world_pose(guid) {
        out[..3].copy_from_slice(&pose.position);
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
