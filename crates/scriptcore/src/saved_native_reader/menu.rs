//! The interaction menu uses a private pose. Its graph and the Animation
//! component belong to the model, while the view target belongs to the scene.

use std::time::Instant;

use oh_dbpf::Tgi;

use super::{component_queries::PIE_MENU_POSE, sacs, Reader, SavedPayload, READERS};
use crate::sim_frame::pose::PieMenuV1;

mod profile;
use profile::Profile;

fn idle_graph() -> Tgi {
    Tgi {
        type_id: oh_formats::save_native::sacs::GRAPH_TYPE,
        group: 0,
        instance: crate::clip_ids::name_hash(b"cas_idle"),
    }
}

fn idle_driver(reader: &Reader, guid: u64) -> Option<u32> {
    let key = idle_graph();
    for &index in reader.sacs_drivers.get(&guid).into_iter().flatten() {
        let Ok(index) = usize::try_from(index) else {
            continue;
        };
        if let Some(Some(SavedPayload::Driver(item))) = reader.payloads.get(index) {
            if item.definition().0 == key {
                return reader
                    .object_handles
                    .iter()
                    .find_map(|(&handle, &slot)| (slot == index).then_some(handle));
            }
        }
    }
    // Runtime slots are allocated in order. Priority is not part of the key.
    reader
        .runtime_driver_hosts
        .iter()
        .filter_map(|(&handle, &host)| {
            (host == guid && reader.runtime_drivers.get(&handle)?.definition().0 == key)
                .then_some(handle)
        })
        .min()
}

pub(crate) fn install(guid: u64) {
    let frame = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers
            .active
            .as_mut()
            .filter(|r| r.world.handle_for_guid(guid).is_some())
        else {
            return;
        };
        let frame = idle_driver(reader, guid).map(|handle| sacs::ensure_animation(reader, handle));
        if let Some(components) = reader.components.get_mut(&guid) {
            components.install_menu_pose();
        }
        frame
    };
    if let Some(frame) = frame {
        sacs::deliver(frame);
    }
}

pub(super) struct State {
    scale: f32,
    target: [f32; 2],
    head: [f32; 2],
    eyes: [f32; 2],
    last: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            scale: 1.0,
            target: [0.; 2],
            head: [0.; 2],
            eyes: [0.; 2],
            last: None,
        }
    }
}

impl State {
    fn aim(&mut self, target: [f32; 2], now: Instant) {
        self.target = target;
        if self.last.is_none() {
            self.head = target;
            self.eyes = target;
            self.last = Some(now);
        }
    }

    fn sample(&mut self, profile: &Profile, ags: u32, active: bool, now: Instant) -> PieMenuV1 {
        let [fade_y, fade_z] = profile.mask.thresholds(ags);
        let mut result = PieMenuV1 {
            radius: self.scale * profile.mask.radius,
            fade_y,
            fade_z,
            ..PieMenuV1::default()
        };
        if !active {
            return result;
        }
        let mode = if matches!(ags & 0xcf00, 0 | 0x100) {
            &profile.human
        } else {
            &profile.pet
        };
        // The scene clock is unscaled and only advances once per frame.
        // Drawing the same model twice must not advance either filter.
        let last = self.last.replace(now).unwrap_or(now);
        let elapsed = now.saturating_duration_since(last).as_secs_f32();
        let head_step = (mode.head_rate * elapsed).clamp(0., 1.);
        let eye_step = (mode.eye_rate * elapsed).clamp(0., 1.);
        let mut gaze = [0., 0., profile.depth];
        for (axis, gaze_axis) in gaze[..2].iter_mut().enumerate() {
            self.head[axis] += (self.target[axis] - self.head[axis]) * head_step;
            self.eyes[axis] += (self.target[axis] - self.eyes[axis]) * eye_step;
            result.angles[axis] = self.head[axis] * profile.axes[axis] * mode.angles[axis];
            *gaze_axis = self.eyes[axis] * profile.axes[axis];
        }
        result.is_active = 1;
        result.gaze = gaze;
        result.eye_limit = profile.eye_limit;
        result
    }
}

pub(crate) fn set_target(target: [f32; 2]) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.menu_state.aim(target, reader.scene_clock);
        }
    }
}

pub(crate) fn set_scale(value: f32) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.menu_state.scale = if value > 0. && value < 3. { value } else { 1. };
        }
    }
}

/// Read the private scene parameters after releasing any previous world borrow.
/// A head material still uses its clipping mask without a pose controller.
pub fn pie_menu(guid: u64, age_gender_species: u32) -> Option<PieMenuV1> {
    parameters(guid, age_gender_species, profile::installed()?)
}

/// Resolve the installed camera fit for this outfit's age and species.
pub(crate) fn camera(ags: u32) -> Option<crate::sim_frame::UiSimCameraV1> {
    Some(profile::installed()?.camera.as_ref()?.for_flags(ags))
}

pub(crate) fn bounds_camera() -> Option<crate::sim_frame::UiSimCameraV1> {
    profile::installed()?.camera.as_ref()?.for_bounds()
}

fn parameters(guid: u64, age_gender_species: u32, profile: &Profile) -> Option<PieMenuV1> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    reader.world.handle_for_guid(guid)?;
    let active = reader
        .components
        .get(&guid)
        .and_then(|components| components.animation_flags())
        .is_some_and(|flags| flags & PIE_MENU_POSE != 0);
    Some(
        reader
            .menu_state
            .sample(profile, age_gender_species, active, reader.scene_clock),
    )
}

#[cfg(test)]
mod tests;
