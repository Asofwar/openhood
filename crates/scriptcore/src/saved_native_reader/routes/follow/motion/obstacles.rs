//! A look-ahead query uses its own cursor and copy of the controller's
//! history. It must not advance the actor or consume an animation event.

use super::{prediction::Prediction, squared, Drive, Motion, Reader, RoutingPath, Unsupported};
use crate::route_search::SearchWorld;
use crate::saved_native_reader::{
    record_unimplemented,
    routes::{avoidance, obstruction::query_world},
    steering_flags, SavedPayload, READERS,
};
use oh_world::native_objects::{rotate_vector, vehicle::VehicleRouteSettings, NativeObjectState};
use std::{array::from_fn, ffi::c_void, ptr};

type Point = [f32; 3];
const ENTRY: &str = "Route_FindObstaclesForSimAlongRoute";

impl Motion {
    fn forecast(&self) -> Option<&Prediction> {
        match &self.drive {
            Drive::Simple(body) => body.prediction.as_ref(),
            Drive::Animated(body) => Some(&body.prediction),
            Drive::Vehicle(body) => body.prediction.as_ref(),
            Drive::Rail(_) => None,
        }
    }
}

fn parent(object: &NativeObjectState) -> u64 {
    object
        .transform
        .and_then(|t| t.parent)
        .map_or(0, |p| p.guid)
}

fn object(reader: &Reader, guid: u64) -> Option<&NativeObjectState> {
    reader.world.get(reader.world.handle_for_guid(guid)?)
}

fn profile(settings: &VehicleRouteSettings, guid: u64) -> Result<u32, Unsupported> {
    let [_, age, gender, species] = settings.animation_spec;
    let spec = age | gender | species;
    if spec == 0 {
        steering_flags(guid)
    } else {
        Ok(spec)
    }
}

fn controller(reader: &Reader, mut id: u64) -> Result<u64, Unsupported> {
    let mut seen = Vec::new();
    while let Some(settings) = reader.world.vehicle_route_settings(id) {
        if seen.contains(&id) {
            return Err(Unsupported);
        }
        seen.push(id);
        if let Some(member) = settings
            .group
            .members
            .first()
            .filter(|m| m.guid != 0 && settings.group.route_members)
        {
            if member.spec[3] & 0xcf00 != 0x200
                && settings.animation_spec[3] & 0xcf00 != 0xe00
                && reader.world.vehicle_route_settings(member.guid).is_some()
            {
                return Ok(member.guid);
            }
            break;
        }
        let next = object(reader, id).map_or(0, parent);
        if next == 0 {
            let partner = settings.avoidance.partner;
            if partner != 0 && reader.world.vehicle_route_settings(partner).is_some() {
                return Ok(partner);
            }
            break;
        }
        if reader.world.vehicle_route_settings(next).is_none() {
            break;
        }
        id = next;
    }
    Ok(id)
}

fn distance_sq(a: Point, b: Point) -> f32 {
    squared(from_fn(|i| a[i] - b[i]))
}

fn checks_idle(source: u32, other: u32) -> bool {
    !matches!(other & 0xcf00, 0x4100..=0x4300)
        || matches!(source & 0xcf00, 0xc00..=0xf00 | 0x4100..=0x4300 | 0x4500..=0x4600)
}

struct Sweep<'a> {
    actor: u64,
    origin: Point,
    options: u32,
    flags: u32,
    field: &'a Prediction,
    scale: f32,
    bound: Option<(Point, f32)>,
    endpoint: Option<Point>,
}

impl Sweep<'_> {
    fn overlaps(&self, center: Point, radius: f32, motion: Option<&Prediction>) -> bool {
        let Some((origin, bound)) = self.bound else {
            return false;
        };
        let own = self.field.radius();
        let (other, limit, samples) = match motion.and_then(|m| m.bounds().map(|b| (m, b))) {
            Some((other, (at, size))) => {
                let reach = (self.scale - 1.) * own * 2.3 + own * 1.3 + bound;
                (at, reach + size * 2.3, other.points())
            }
            None => (center, bound + radius * 2.3, std::slice::from_ref(&center)),
        };
        if distance_sq(origin, other) >= limit * limit {
            return false;
        }
        let near = own + radius;
        self.field
            .active()
            .iter()
            .any(|&a| samples.iter().any(|&b| distance_sq(a, b) <= near * near))
    }

    fn append_agents(
        &self,
        reader: &Reader,
        ignored: &[u64],
        path: &RoutingPath,
        out: &mut Vec<u64>,
    ) -> Result<(), Unsupported> {
        let agents: Vec<_> = reader
            .world
            .iter()
            .filter(|o| o.spatial.steering && matches!(o.spatial.steering_kind, 1 | 4))
            .collect();
        for other in agents.into_iter().rev() {
            let id = other.guid;
            let owner = parent(other);
            if id == self.actor
                || ignored.contains(&id)
                || owner == self.actor
                || ignored.contains(&owner)
                || path.profile_obstacles.contains(&owner)
                || (self.options & 1 != 0 && reader.world.is_ghost(id))
            {
                continue;
            }
            let at = reader.world.transform_pose(id).ok_or(Unsupported)?.position;
            if (at[1] - self.origin[1]).abs() > 1.5 {
                continue;
            }
            let lead = if reader.world.vehicle_route_settings(owner).is_some() {
                owner
            } else {
                id
            };
            let Some(settings) = reader.world.vehicle_route_settings(lead) else {
                continue;
            };
            let other_field = reader
                .routes
                .followers
                .get(&lead)
                .and_then(|f| f.motion.forecast())
                .filter(|m| !m.points().is_empty());
            let radius = if let Some(field) = other_field {
                field.radius()
            } else {
                let flags = profile(settings, lead)?;
                if !checks_idle(self.flags, flags) {
                    continue;
                }
                settings
                    .avoidance
                    .clearance
                    .or_else(|| avoidance::normal(flags))
                    .map_or(0.15, |shape| shape.radius)
            };
            if self.overlaps(at, radius, other_field)
                || self.endpoint.is_some_and(|end| distance_sq(at, end) < 0.25)
            {
                out.push(id);
            }
        }
        Ok(())
    }
}

fn query(reader: &Reader, actor: u64, handle: u32) -> Result<Vec<u64>, Unsupported> {
    let Some(actor_settings) = reader.world.vehicle_route_settings(actor) else {
        return Ok(Vec::new());
    };
    let Some(SavedPayload::Route(route)) = reader
        .object_handles
        .get(&handle)
        .and_then(|&slot| reader.payloads.get(slot)?.as_ref())
    else {
        return Ok(Vec::new());
    };
    let route = route.try_borrow().map_err(|_| Unsupported)?;
    let plan = route.plan_state();
    let Some(index) = plan.current_index() else {
        return Ok(Vec::new());
    };
    let path = &plan.subpaths[index];
    let id = controller(reader, actor)?;
    let settings = reader.world.vehicle_route_settings(id).ok_or(Unsupported)?;
    let Some(transform) = reader.world.current_rigid_transform(id) else {
        return Ok(Vec::new());
    };
    let active = reader.routes.followers.get(&id);
    let flags = profile(settings, id)?;
    let mut field = active
        .and_then(|a| a.motion.forecast())
        .cloned()
        .unwrap_or_else(|| Prediction::with_dimensions(0., 0.15, 0));
    field.set_species(flags);
    let scale = settings.avoidance.range_scale;
    field.range(scale);
    if let Some(clearance) = settings
        .avoidance
        .clearance
        .or_else(|| avoidance::normal(flags))
    {
        field.clearance(clearance);
    }
    let offset = match active.map(|a| &a.motion.drive) {
        Some(Drive::Vehicle(vehicle)) => vehicle.forecast_offset(),
        None if object(reader, id).is_some_and(|o| o.spatial.steering_kind == 4) => 2.,
        _ => 0.,
    };
    let delta = rotate_vector(transform.rotation, [0., 0., offset]);
    let reference = from_fn(|i| transform.position[i] + delta[i]);
    let mut progress = plan.progress.get(index).copied().unwrap_or_default();
    field.rebuild(
        &mut progress.cursor,
        path,
        progress.distance,
        reference,
        transform.position,
    )?;
    let mut hits = if reader.routing.is_some() && !field.active().is_empty() {
        query_world(reader, route.filter_copy(), |world| {
            let hits = world.forecast_obstacles(
                field.active(),
                field.radius(),
                flags,
                &path.profile_obstacles,
            )?;
            world.world_failure()?;
            Ok(hits)
        })?
    } else {
        Vec::new()
    };
    let origin = reader
        .world
        .transform_pose(actor)
        .ok_or(Unsupported)?
        .position;
    let options = actor_settings.steering_options;
    let next = plan
        .subpaths
        .get(index + 1)
        .or_else(|| plan.loop_start.and_then(|l| plan.subpaths.get(l)));
    let endpoint = path.end_point().filter(|&point| {
        options & 2 != 0
            && path.hash == 0xc660_0b67
            && next.is_some_and(|p| p.hash == 0xe99b_65d5)
            && distance_sq(origin, point) < 5.
    });
    let sweep = Sweep {
        actor,
        origin,
        options,
        flags,
        field: &field,
        scale,
        bound: field.bounds(),
        endpoint,
    };
    sweep.append_agents(reader, &route.filter_copy().ignored, path, &mut hits)?;
    Ok(hits)
}

pub(crate) fn find_route_obstacles(guid: u64, handle: u32) -> *mut c_void {
    export_obstacles(guid, handle, |ids| {
        let words: Vec<_> = ids
            .iter()
            .flat_map(|&id| [id as u32, (id >> 32) as u32])
            .collect();
        crate::slots::allocate_words(&words)
    })
}

pub(crate) fn native_route_obstacles(guid: u64, handle: u32) -> *mut c_void {
    export_obstacles(guid, handle, crate::native::safearray::allocate)
}

fn export_obstacles(
    guid: u64,
    handle: u32,
    allocate: impl FnOnce(&[u64]) -> anyhow::Result<*mut c_void>,
) -> *mut c_void {
    let hits = {
        let Ok(readers) = READERS.lock() else {
            return ptr::null_mut();
        };
        let Some(reader) = readers.active.as_ref() else {
            return ptr::null_mut();
        };
        query(reader, guid, handle)
    };
    let Ok(hits) = hits else {
        record_unimplemented(ENTRY);
        return ptr::null_mut();
    };
    allocate(&hits).unwrap_or_else(|_| {
        record_unimplemented(ENTRY);
        ptr::null_mut()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_exclusion_is_species_specific() {
        assert!(!checks_idle(0x101, 0x4202));
        assert!(checks_idle(0xc01, 0x4202));
        assert!(checks_idle(0x4102, 0x4204));
        assert!(checks_idle(0x101, 0x4501));
    }

    #[test]
    fn vertical_separation_contributes_to_both_distances() {
        assert_eq!(distance_sq([3., 7., 2.], [2., 5., 2.]), 5.);
        assert_eq!(distance_sq([0., 0.5, 0.], [0.; 3]), 0.25);
    }
}
