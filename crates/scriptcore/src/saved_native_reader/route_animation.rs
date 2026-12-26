//! Steering setup for a saved follower. See docs/scriptcore/RouteAnimation.md.

use super::Reader;
use crate::route_plan::Unsupported;
use oh_world::native_objects::vehicle::{RouteGroup, RouteMember};
use oh_world::native_objects::NativeTransform;

mod clip_speed;
mod locomotion;
pub(crate) use locomotion::estimated_travel_time;
pub(super) use locomotion::{Ask, Heard, Request, StairMotion, Timeline};
#[cfg(test)]
pub(super) use {clip_speed::use_test_events, locomotion::use_test_table};

pub(super) fn angle([x, _, z]: [f32; 3], [dx, _, dz]: [f32; 3]) -> f32 {
    let norm = ((x * x + z * z) * (dx * dx + dz * dz)).sqrt();
    if norm <= f32::EPSILON {
        return 0.;
    }
    let cos = ((z * dz + x * dx) / norm).clamp(-1., 1.);
    let radians = f64::from(cos).acos() as f32;
    if z * dx - x * dz < 0. {
        -radians
    } else {
        radians
    }
}

/// The script receives the full vector before the speed estimator rounds
/// its length to centimetres. Take no ownership of the playing controller.
pub(super) fn displacement(key: oh_dbpf::Tgi) -> Option<[f32; 3]> {
    if key.type_id != oh_formats::types::CLIP {
        return None;
    }
    let bytes = crate::object_factory::saved_or_catalog(key).ok()??;
    let clip = oh_formats::clip::parse_root_motion(&bytes).ok()?;
    clip_speed::displacement(&clip).ok()
}

/// The channels of a clip that carry whoever plays it.
#[derive(Clone, Debug)]
pub(super) struct RootMotion(std::sync::Arc<oh_formats::clip::Clip<'static>>);

impl PartialEq for RootMotion {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl RootMotion {
    /// `None` for a clip that stays in place.
    pub(super) fn read(bytes: &[u8]) -> Option<Self> {
        let clip = oh_formats::clip::parse_root_motion(bytes).ok()?;
        let clip = oh_formats::clip::Clip { name: "", ..clip };
        // A clip that cannot be measured now cannot be measured later either.
        clip_speed::evaluate(&clip, false).ok()?;
        (!clip.channels.is_empty()).then(|| Self(clip.into()))
    }

    /// The way between two instants of the clip, seen from the first one.
    pub(super) fn between(&self, from: f32, to: f32, mirror: bool) -> Option<NativeTransform> {
        let step = clip_speed::interval(&self.0, mirror, from, to).ok()?;
        Some(NativeTransform {
            position: step.position,
            rotation: step.rotation,
            parent: None,
        })
    }
}

const ROUTE_BACKWARDS: u32 = 1 << 2;
const KEEP_REAR_OFFSET: u64 = 1 << 45;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Dimensions {
    offsets: [f32; 2],
    radius: f32,
    rear_correction: f32,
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
        let rear_correction =
            if route_options.is_some_and(|options| options & KEEP_REAR_OFFSET != 0) {
                rear
            } else {
                0.
            };
        Self {
            offsets,
            radius,
            rear_correction,
        }
    }
}

/// Settings retained by Steering across route and body changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Animation {
    spec: [u32; 4],
    dimensions: Option<Dimensions>,
    pub(super) members: Vec<RouteMember>,
    extra_rear: f32,
    animated: Option<locomotion::Animated>,
    pub(super) speed: f32,
    pub(super) acceleration: f32,
}

impl Animation {
    pub(super) fn stop_distance(&self) -> Option<f32> {
        self.animated.as_ref().map(|p| p.stop_threshold)
    }

    pub(super) fn timeline(&self) -> Result<Timeline, Unsupported> {
        let mut line = Timeline::new(self.animated.clone().ok_or(Unsupported)?)?;
        line.attach(&self.members)?;
        Ok(line)
    }

    /// Missing objects do not get a controller, but still occupy their
    /// original slot in the route and in Steering.
    pub(super) fn attach(
        &mut self,
        reader: &Reader,
        guid: u64,
        group: &RouteGroup,
        options: u64,
    ) -> Result<(), Unsupported> {
        self.members = group
            .members
            .iter()
            .copied()
            .filter(|m| {
                m.guid != 0
                    && m.guid != guid
                    && reader.components.get(&m.guid).is_some_and(
                        super::component_queries::SavedComponents::has_animation_component,
                    )
            })
            .collect();
        if let [RouteMember {
            guid: id,
            spec: [_, age, _, species @ (0x400 | 0x500)],
        }] = group.members.as_slice()
        {
            if *id != 0 && options & KEEP_REAR_OFFSET != 0 {
                self.extra_rear = crate::resources::steering_dimensions(*age | *species)
                    .map_err(|_| Unsupported)?
                    .map_or(0., |v| v[1]);
                if let Some(profile) = &mut self.animated {
                    profile.stop_threshold += self.extra_rear;
                }
            }
        }
        Ok(())
    }

    pub(super) fn animated_rear(&self) -> f32 {
        self.rear() + self.extra_rear
    }

    pub(super) fn enable_animated(&mut self, flags: u32) -> Result<(), Unsupported> {
        if self.animated.is_none() {
            self.animated = Some(locomotion::animated(
                self.spec,
                flags,
                self.animated_rear(),
                None,
            )?);
        }
        Ok(())
    }

    pub(super) fn spec(&self) -> [u32; 4] {
        self.spec
    }

    pub(super) fn clearance(&self) -> Option<([f32; 2], f32)> {
        self.dimensions.map(|d| (d.offsets, d.radius))
    }

    /// Raw lookup mask shared by steering and route obstacle queries.
    pub(super) fn age_species(&self) -> u32 {
        self.spec[1] | self.spec[3]
    }

    /// Simple movement shortens its path by the original rear offset,
    /// independently of the direction used by the steering controller.
    pub(super) fn rear(&self) -> f32 {
        self.dimensions
            .map_or(0., |dimensions| dimensions.rear_correction)
    }

    /// The forecast starts behind the current location by the leading
    /// offset, after applying the direction of this route.
    pub(super) fn prediction_dimensions(&self) -> Option<[f32; 2]> {
        self.dimensions.map(|d| [d.offsets[0], d.radius])
    }
}

/// Decode style, age, gender and species using the route's wire order.
pub(super) fn decode_spec(spec: [u8; 16]) -> [u32; 4] {
    std::array::from_fn(|index| {
        let start = index * 4;
        u32::from_le_bytes(spec[start..start + 4].try_into().unwrap())
    })
}

pub(crate) fn can_transition_walkstyle(from: u32, to: u32, mask: u32) -> bool {
    locomotion::can_transition(from, to, mask).unwrap_or_else(|_| {
        super::record_unimplemented("RouteManager_CanTransitionWalkstyle");
        false
    })
}

/// This query does not need an active route or mutate the current body.
pub(crate) fn minimum_locomotion_distance(owner: u64, spec: [u8; 16]) -> f32 {
    let has_animation = super::READERS.lock().is_ok_and(|readers| {
        readers
            .active
            .as_ref()
            .and_then(|reader| reader.components.get(&owner))
            .is_some_and(super::component_queries::SavedComponents::has_animation_component)
    });
    if !has_animation {
        return 0.;
    }
    locomotion::minimum_distance(decode_spec(spec)).unwrap_or_else(|_| {
        super::record_unimplemented("RouteManager_CalculateMinimumDistanceForLocomotionAnimSpec");
        0.
    })
}

/// The reader is already locked during BeginFollowing. Vehicle bodies do not
/// expose the animated Sim interface, even when their host has SACS drivers.
pub(super) fn apply(
    reader: &Reader,
    guid: u64,
    animation: &mut Animation,
    spec: [u8; 16],
    flags: u32,
    simple: bool,
    route_options: Option<u64>,
) -> Result<(), Unsupported> {
    let handle = reader.world.handle_for_guid(guid).ok_or(Unsupported)?;
    let object = reader.world.get(handle).ok_or(Unsupported)?;
    let settings = reader
        .world
        .vehicle_route_settings(guid)
        .ok_or(Unsupported)?;
    let spec = decode_spec(spec);
    let speed = match object.spatial.steering_kind {
        1 => locomotion::speed(spec)?,
        _ => settings.speed,
    };
    let mut next = Animation {
        spec,
        speed,
        acceleration: settings.acceleration,
        ..Animation::default()
    };
    next.dimensions = crate::resources::steering_dimensions(next.age_species())
        .map_err(|_| Unsupported)?
        .map(|source| Dimensions::new(source, flags, route_options))
        .or(animation.dimensions);
    if object.spatial.steering_kind == 1 && !simple {
        let rear = next.rear();
        next.animated = Some(locomotion::animated(
            spec,
            flags,
            rear,
            animation.animated.as_ref(),
        )?);
    }
    *animation = next;
    Ok(())
}

/// Only the simple body clears the scuba body flag. A missing body keeps it set.
pub(super) fn set_body(reader: &mut Reader, guid: u64, simple: bool) {
    if let Some(components) = reader.components.get_mut(&guid) {
        components.set_route_body(simple);
    }
}

/// Read the live scuba mode again after the stop notification.
pub(super) fn clear_body(reader: &mut Reader, guid: u64) {
    if let Some(components) = reader.components.get_mut(&guid) {
        components.clear_route_body();
    }
}

#[cfg(test)]
pub(super) fn animation_flags(reader: &Reader, guid: u64) -> Option<u32> {
    reader.components.get(&guid)?.animation_flags()
}

#[cfg(test)]
mod tests;
