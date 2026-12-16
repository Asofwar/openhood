//! The route owns the original list. Steering retains its own copy until
//! the next animation update, even if the route handle goes out of scope.
use super::{Reader, RouteGroup, VehicleRouteUpdate};

pub(super) fn publish(reader: &mut Reader, guid: u64, group: RouteGroup, animated: bool) {
    if animated {
        configure(reader, &group);
    }
    reader
        .world
        .update_vehicle_route(guid, VehicleRouteUpdate::Group(group));
}

/// Vehicle companions of a visible Sim use compact collision dimensions.
/// Other components keep their current activity-specific configuration.
pub(super) fn configure(reader: &mut Reader, group: &RouteGroup) {
    for member in &group.members {
        let guid = member.guid;
        if guid == 0
            || !reader
                .world
                .handle_for_guid(guid)
                .and_then(|h| reader.world.get(h))
                .is_some_and(|object| object.spatial.steering_kind == 2)
        {
            continue;
        }
        let Some(settings) = reader.world.vehicle_route_settings(guid) else {
            continue;
        };
        let mut field = settings.avoidance;
        let rear = field.clearance.map_or(0., |shape| shape.offsets[1]);
        field.clearance = Some(oh_world::native_objects::vehicle::Clearance {
            offsets: [0.5, rear],
            sides: [0.25; 4],
            radius: 0.25,
            separation: field.clearance.map_or(0., |shape| shape.separation),
            extended: field.clearance.is_some_and(|shape| shape.extended),
            history: field.clearance.map_or(10, |shape| shape.history),
        });
        reader
            .world
            .update_vehicle_route(guid, VehicleRouteUpdate::Avoidance(field));
    }
}
