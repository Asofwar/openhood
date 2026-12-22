//! Where a Sim is and how far along its route, for the hourly Sim trace.
//! See docs/scriptcore/LiveSession.md.

use super::super::super::READERS;

/// Writes the world position and the distance walked on the current route.
/// A part that is not known stays NaN. The result is 1 with a route in
/// progress, 0 without one and -1 without a saved world.
///
/// Reads only. It leaves no trace line and records no unsupported call.
#[no_mangle]
pub extern "system" fn oh_sim_hour_v1(guid: u64, out: Option<&mut [f32; 4]>) -> i32 {
    let Some(out) = out else {
        return -1;
    };
    *out = [f32::NAN; 4];
    let Ok(readers) = READERS.read() else {
        return -1;
    };
    let Some(reader) = readers.active.as_ref() else {
        return -1;
    };
    if let Some(pose) = reader.world.world_pose(guid) {
        out[..3].copy_from_slice(&pose.position);
    }
    let follower = reader.routes.followers.get(&guid);
    if let Some(follower) = follower {
        out[3] = follower.motion.distance();
    }
    i32::from(follower.is_some())
}
