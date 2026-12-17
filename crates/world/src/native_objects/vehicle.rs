//! Vehicle parameters owned by the native Steering component.

use bevy_ecs::component::Component;

use super::NativeObjects;

/// The two managed audio event names passed to car locomotion.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteSoundSpec {
    /// NUL-free UTF-16 name of the start and sustained driving event.
    pub start_loop: Vec<u16>,
    /// NUL-free UTF-16 name of the stop event.
    pub stop: Vec<u16>,
}

/// Dimensions and associations of a local Steering avoidance field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clearance {
    /// Current collision radius.
    pub radius: f32,
    /// Forward and rear distances along the local path axis.
    pub offsets: [f32; 2],
    /// Local body extents in +X, +Z, -X, -Z order.
    pub sides: [f32; 4],
    /// Spacing contributed by a paired actor.
    pub separation: f32,
    /// Select the extended footprint instead of a round one.
    pub extended: bool,
    /// Number of entries retained by the local controller.
    pub history: u32,
}

/// User options of the steering controller's local avoidance field.
/// These are component state, independent of the current route's filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvoidanceSettings {
    /// Raw multiplier used by the neighbor search.
    pub range_scale: f32,
    /// Smoothed contribution, limited to the unit interval.
    pub smoothing: f32,
    /// Advanced local avoidance enabled by the script.
    pub advanced: bool,
    /// Allow the moving controller to handle an encountered obstruction.
    pub handle_obstructions: bool,
    /// Geometry adapted to the current activity.
    pub clearance: Option<Clearance>,
    /// Active swimming override.
    pub snorkeling: bool,
    /// Whether this actor is driving a paired motion.
    pub paired: bool,
    /// The partner whose shape supplies the combined clearance.
    pub partner: u64,
}

/// One slot in a multi-actor animation. Empty slots retain their ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteMember {
    /// Saved or runtime identity, with zero reserved for an empty slot.
    pub guid: u64,
    /// Style, age, gender and species in that order.
    pub spec: [u32; 4],
}

/// Steering keeps its own group when scripts edit or destroy a route.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteGroup {
    /// Additional animation controllers in managed array order.
    pub members: Vec<RouteMember>,
    /// Route the other actors as requested by the multi-actor start.
    pub route_members: bool,
}

/// Steering settings retained independently of the active locomotion body.
#[derive(Clone, Component, Debug, PartialEq)]
pub struct VehicleRouteSettings {
    /// Car speed passed to the locomotion body.
    pub speed: f32,
    /// Car acceleration passed to the locomotion body.
    pub acceleration: f32,
    /// Opacity conflict priority for this Steering component.
    pub fade_priority: u32,
    /// Whether the scripts mark this vehicle as a player object.
    pub is_player_object: bool,
    /// Steering option bits stored separately from the route's options.
    pub steering_options: u32,
    /// Script-controlled avoidance field parameters.
    pub avoidance: AvoidanceSettings,
    /// Style, age, gender and species of the most recent animation specification.
    pub animation_spec: [u32; 4],
    /// Actors submitted with the most recent grouped animation.
    pub group: RouteGroup,
    /// Driving events passed to the locomotion body.
    pub audio: RouteSoundSpec,
}

static DEFAULT_SETTINGS: VehicleRouteSettings = VehicleRouteSettings {
    speed: 5.0,
    acceleration: 5.0,
    fade_priority: 0,
    is_player_object: false,
    steering_options: 0,
    animation_spec: [0; 4],
    group: RouteGroup {
        members: Vec::new(),
        route_members: false,
    },
    avoidance: AvoidanceSettings {
        range_scale: 1.,
        smoothing: 0.,
        advanced: false,
        handle_obstructions: true,
        clearance: None,
        snorkeling: false,
        paired: false,
        partner: 0,
    },
    audio: RouteSoundSpec {
        start_loop: Vec::new(),
        stop: Vec::new(),
    },
};

/// One update to the persistent Steering settings.
pub enum VehicleRouteUpdate {
    /// Changes the car speed.
    Speed(f32),
    /// Changes the car acceleration.
    Acceleration(f32),
    /// Changes the fade priority.
    FadePriority(u32),
    /// Sets or clears the player flag on the Steering agent.
    PlayerObject(bool),
    /// Change only the selected steering bits.
    SteeringOption(u32, bool),
    /// Assign the avoidance range multiplier without clamping.
    AvoidanceRange(f32),
    /// Limit the new smoothing value on assignment.
    AvoidanceSmoothing(f32),
    /// Switch advanced local avoidance.
    AdvancedAvoidance(bool),
    /// Change local obstacle handling.
    HandleObstructions(bool),
    /// Replace the local shape and activity flags together.
    Avoidance(AvoidanceSettings),
    /// Publish new animation flags before refreshing body dimensions.
    AnimationSpec([u32; 4]),
    /// Replace both parallel input arrays and the start option as a unit.
    Group(RouteGroup),
    /// Changes the pair of driving event names without starting playback.
    Sound(RouteSoundSpec),
}

impl NativeObjects {
    /// Updates settings on an existing Steering component.
    pub fn update_vehicle_route(&mut self, guid: u64, update: VehicleRouteUpdate) {
        self.bump_revision();
        let Some(handle) = self.handle_for_guid(guid) else {
            return;
        };
        if !self
            .get(handle)
            .is_some_and(|object| object.spatial.steering)
        {
            return;
        }
        let Some(entity) = self.entity_for_handle(handle) else {
            return;
        };
        let mut entity = self.world.entity_mut(entity);
        if !entity.contains::<VehicleRouteSettings>() {
            entity.insert(DEFAULT_SETTINGS.clone());
        }
        let Some(mut settings) = entity.get_mut::<VehicleRouteSettings>() else {
            return;
        };
        match update {
            VehicleRouteUpdate::Speed(value) => settings.speed = value,
            VehicleRouteUpdate::Acceleration(value) => settings.acceleration = value,
            VehicleRouteUpdate::FadePriority(value) => settings.fade_priority = value,
            VehicleRouteUpdate::PlayerObject(value) => settings.is_player_object = value,
            VehicleRouteUpdate::Sound(value) => settings.audio = value,
            VehicleRouteUpdate::SteeringOption(bits, on) => {
                // The original guard is a signed comparison against four.
                if (bits as i32) < 4 {
                    if on {
                        settings.steering_options |= bits;
                    } else {
                        settings.steering_options &= !bits;
                    }
                }
            }
            VehicleRouteUpdate::AvoidanceRange(value) => settings.avoidance.range_scale = value,
            VehicleRouteUpdate::AvoidanceSmoothing(value) => {
                settings.avoidance.smoothing = value.clamp(0., 1.)
            }
            VehicleRouteUpdate::Avoidance(value) => settings.avoidance = value,
            VehicleRouteUpdate::AnimationSpec(value) => settings.animation_spec = value,
            VehicleRouteUpdate::Group(value) => settings.group = value,
            VehicleRouteUpdate::AdvancedAvoidance(value) => settings.avoidance.advanced = value,
            VehicleRouteUpdate::HandleObstructions(value) => {
                settings.avoidance.handle_obstructions = value
            }
        }
    }

    /// Reads the live Steering settings, including values set before route start.
    pub fn vehicle_route_settings(&self, guid: u64) -> Option<&VehicleRouteSettings> {
        let handle = self.handle_for_guid(guid)?;
        if !self.get(handle)?.spatial.steering {
            return None;
        }
        let entity = self.entity_for_handle(handle)?;
        Some(self.world.get(entity).unwrap_or(&DEFAULT_SETTINGS))
    }
}
