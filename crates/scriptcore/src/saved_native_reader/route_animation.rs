//! Steering setup for a saved follower. See docs/scriptcore/RouteAnimation.md.

use super::Reader;
use crate::route_plan::Unsupported;

const ROUTE_BACKWARDS: u32 = 1 << 2;
const KEEP_REAR_OFFSET: u64 = 1 << 45;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Dimensions {
    offsets: [f32; 2],
    radius: f32,
}

impl Dimensions {
    fn new([front, rear, radius]: [f32; 3], flags: u32, route_options: Option<u64>) -> Self {
        let mut offsets = [front, rear];
        if flags & ROUTE_BACKWARDS != 0 {
            offsets.swap(0, 1);
        }
        if route_options.is_some_and(|options| options & KEEP_REAR_OFFSET == 0) {
            offsets[1] = 0.;
        }
        Self { offsets, radius }
    }
}

/// Settings retained by Steering across route and body changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Animation {
    spec: [u32; 4],
    dimensions: Option<Dimensions>,
    pub(super) speed: f32,
    pub(super) acceleration: f32,
}

/// The reader is already locked during BeginFollowing. Vehicle bodies do not
/// expose the animated Sim interface, even when their host has SACS drivers.
pub(super) fn apply(
    reader: &Reader,
    guid: u64,
    animation: &mut Animation,
    spec: [u8; 16],
    flags: u32,
    _simple: bool,
    route_options: Option<u64>,
) -> Result<(), Unsupported> {
    let handle = reader.world.handle_for_guid(guid).ok_or(Unsupported)?;
    let object = reader.world.get(handle).ok_or(Unsupported)?;
    if object.spatial.steering_kind == 1 {
        // Sim speed depends on the selected locomotion cycle.
        return Err(Unsupported);
    }
    let settings = reader
        .world
        .vehicle_route_settings(guid)
        .ok_or(Unsupported)?;
    let spec = std::array::from_fn(|index| {
        let start = index * 4;
        u32::from_le_bytes(spec[start..start + 4].try_into().unwrap())
    });
    let [_, age, _, species] = spec;
    if let Some(source) =
        crate::resources::steering_dimensions(age | species).map_err(|_| Unsupported)?
    {
        animation.dimensions = Some(Dimensions::new(source, flags, route_options));
    }
    animation.spec = spec;
    animation.speed = settings.speed;
    animation.acceleration = settings.acceleration;
    Ok(())
}

/// Only the simple body clears the scuba body flag. A missing body keeps it set.
pub(super) fn set_body(reader: &mut Reader, guid: u64, simple: bool) {
    if let Some(components) = reader.components.get_mut(&guid) {
        components.set_route_body(simple);
    }
}

#[cfg(test)]
pub(super) fn animation_flags(reader: &Reader, guid: u64) -> Option<u32> {
    reader.components.get(&guid)?.animation_flags()
}

#[cfg(test)]
mod tests;
