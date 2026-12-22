//! Repeat the goals of a live session on the mounted save.

use super::*;

/// The options of a scripted walk and the path type of an adult Sim.
const OPTIONS: [u64; 2] = [0x1000_0008_20A1_4510, 2];
const PATH: u32 = 0x2110;

/// One radial goal of a Sim.
pub(crate) struct Ask {
    pub(crate) follower: u64,
    pub(crate) target: u64,
    pub(crate) center: [f32; 3],
    pub(crate) radii: [f32; 2],
    pub(crate) lot: u64,
    pub(crate) rooms: Vec<i32>,
}

/// Position of an object and its lot, level and room.
pub(crate) fn placed(guid: u64) -> Option<([f32; 3], (u64, i32, i32))> {
    let position = {
        let readers = super::super::READERS.lock().ok()?;
        let world = &readers.active.as_ref()?.world;
        world.transform_pose(guid)?.position
    };
    Some((position, super::super::object_location(guid)?))
}

/// Plans to the goal as a script does and returns the status. The search
/// writes its trace to stderr.
pub(crate) fn plan(ask: &Ask) -> u32 {
    let handle = create::create(ask.follower, PATH);
    {
        let mut readers = super::super::READERS.lock().expect("reader lock");
        let reader = readers.active.as_mut().expect("mounted reader");
        reader.routes.trace = Trace::new(Some("1"));
        let slot = reader.object_handles[&handle];
        let Some(SavedPayload::Route(route)) = &mut reader.payloads[slot] else {
            panic!("a new route");
        };
        for (bits, secondary) in OPTIONS.into_iter().zip([false, true]) {
            route.get_mut().set_option(bits as i64, true, secondary);
        }
    }
    create::set_rooms(handle, ask.lot, Some(Some(ask.rooms.clone())), 2);
    let [min_radius, max_radius] = ask.radii;
    let shape = oh_formats::save_native::route::DestinationShape::Radial {
        cone_vector: [0.0, 0.0, 1.0],
        center_point: ask.center,
        target_id: ask.target,
        facing_preference: 0,
        cone_angle_radians: std::f32::consts::TAU,
        min_radius,
        max_radius,
        preferred_radius: -1.0,
        preferred_spacing: std::f32::consts::PI / 8.5,
        vertical_raycast_offset: 0.0,
    };
    assert!(create::add(handle, 0, 1.0, Some(None), shape));
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let result = dispatch(
        "Route_Plan",
        |reader, calls| run_plan(reader, package.as_deref(), handle, Request::Plan, calls),
        |_| Ok(0),
    );
    u32::from_le_bytes(result[..4].try_into().expect("a status word"))
}
