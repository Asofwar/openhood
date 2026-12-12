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
    /// Driving events passed to the locomotion body.
    pub audio: RouteSoundSpec,
}

static DEFAULT_SETTINGS: VehicleRouteSettings = VehicleRouteSettings {
    speed: 5.0,
    acceleration: 5.0,
    fade_priority: 0,
    is_player_object: false,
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
