//! Scripted orbit changes, map mode and the main camera's two boolean events.
use super::{apply_pose, record_unimplemented_in, transition, travel, Reader, READERS};
use crate::saved_camera::SavedCameraView;
use std::sync::OnceLock;

#[cfg(test)]
mod tests;

const MAP_VIEW_ENABLED: u32 = 3;
const AT_MAX_ZOOM: u32 = 4;
pub(super) const LERP: &str = "Camera_RequestLerpToZoomAndRotation";
/// How near the limit of the regular distance the camera is at it.
pub(super) const AT_LIMIT: f32 = 0.01;
type MapSink = extern "system" fn(u32, u32) -> i32;
static MAP_EVENTS: OnceLock<MapSink> = OnceLock::new();

/// The managed bridge roots this delegate for the lifetime of the host.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_camera_enable_map_events(sink: Option<MapSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| MAP_EVENTS.set(sink).is_ok()))
}

pub(super) fn controller_event(event: u32, value: u32) {
    if let Some(sink) = MAP_EVENTS.get() {
        sink(event, value);
    }
}

fn notify(event: u32, enabled: bool) {
    let status = MAP_EVENTS
        .get()
        .map_or(0, |sink| sink(event, u32::from(enabled)));
    if crate::callback::ran(status) {
        return;
    }
    // The handler could not be bound.
    super::super::record_unimplemented(if event == MAP_VIEW_ENABLED {
        "OnCameraMapViewEnabled"
    } else {
        "OnCameraAtMaxZoom"
    });
}

pub(super) fn notify_mode(enabled: bool) {
    notify(MAP_VIEW_ENABLED, enabled);
}

pub(crate) fn enable(seconds: f32) {
    request(seconds, None);
}

pub(crate) fn disable(distance: f32, pitch_degrees: f32, seconds: f32) {
    request(seconds, Some((distance, pitch_degrees)));
}

pub(super) fn entry(entering: bool) -> &'static str {
    if entering {
        "Camera_EnableMapViewMode"
    } else {
        "Camera_DisableMapViewMode"
    }
}

/// Unlike an explicit map toggle, a new view can replace a running curve
/// without changing mode or saving a return pose.
///
/// A move that is under way gives the view the time it has left. The
/// scripts ask for no time of their own after they moved the target.
pub(crate) fn lerp(zoom: f32, pitch: f32, yaw: f32, seconds: f32) {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let (enabled, left) = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        let left = super::take_player_view(reader);
        let seconds = reader.camera_travel.map_or(seconds, |t| t.remaining());
        let transition = &mut reader.camera_transition;
        let accepted = match (reader.applied_camera, reader.camera_tuning.get(&0)) {
            (Some(view), Some(tuning)) => {
                transition.lerp(view, tuning, reader.camera_map, [zoom, pitch, yaw, seconds])
            }
            _ => false,
        };
        if !accepted {
            record_unimplemented_in(reader, LERP);
            return;
        }
        super::count_request(reader);
        let enabled = match travel::redirect(reader, package.as_deref(), [zoom, pitch, yaw]) {
            Some(map) => {
                reader.camera_transition.cancel();
                map
            }
            None => reader.camera_transition.effective_map(),
        };
        let changed = std::mem::replace(&mut reader.camera_map, enabled) != enabled;
        (changed.then_some(enabled), left)
    };
    if left {
        super::disable_object_follow();
    }
    if let Some(enabled) = enabled {
        notify(MAP_VIEW_ENABLED, enabled);
    }
}

fn request(seconds: f32, exit: Option<(f32, f32)>) {
    let enabled = exit.is_none();
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let (handle, reenter, redirected, left) = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        // Only the main controller (type 0) owns this view. Loading tuning
        // for the map-locked controller (type 3) never selects that controller.
        if reader.camera_map == enabled {
            return;
        }
        let left = super::take_player_view(reader);
        let seconds = reader.camera_travel.map_or(seconds, |t| t.remaining());
        let transition = &mut reader.camera_transition;
        let accepted = match (reader.applied_camera, reader.camera_tuning.get(&0)) {
            (Some(view), Some(tuning)) => match exit {
                None => transition.enable(view, tuning, seconds),
                Some((distance, pitch)) => {
                    transition.disable(view, tuning, distance, pitch, seconds)
                }
            },
            _ => false,
        };
        if !accepted {
            record_unimplemented_in(reader, entry(enabled));
            return;
        }
        reader.camera_map = enabled;
        let mut reenter = transition.effective_map();
        let mut redirected = false;
        if let Some([distance, pitch]) = transition.end() {
            let end = [distance, pitch, transition::UNSET];
            if let Some(map) = travel::redirect(reader, package.as_deref(), end) {
                reader.camera_transition.cancel();
                (reenter, redirected) = (map, true);
            }
        }
        super::count_request(reader);
        (reader.handle, !enabled && reenter, redirected, left)
    };
    if left {
        super::disable_object_follow();
    }

    // Listeners read the new flag and may start another transition immediately.
    notify(MAP_VIEW_ENABLED, enabled);
    if !reenter {
        return;
    }
    // A requested exit too close to map distance turns the mode back on.
    // An intervening callback may have replaced either the scene or the orbit.
    {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        let pending = redirected || reader.camera_transition.effective_map();
        if reader.handle != handle || reader.camera_map || !pending {
            return;
        }
        reader.camera_map = true;
    }
    notify(MAP_VIEW_ENABLED, true);
}

/// Whether a view at this distance is too near for the map.
fn below_map(reader: &Reader, distance: f32) -> bool {
    let tuning = reader.camera_tuning.get(&0);
    tuning
        .and_then(|t| t.values.get(52))
        .is_some_and(|map| distance + 2. <= *map)
}

/// Ends the map for a view that does not belong to it. The caller tells the
/// scripts once the reader is unlocked if the result is true.
pub(super) fn leave_for(reader: &mut Reader, view: SavedCameraView) -> bool {
    let near = below_map(reader, transition::separation(view.eye, view.target));
    near && std::mem::take(&mut reader.camera_map)
}

/// The player can be near the ground while the map is open, as after the
/// placing of lots. The game has one camera, and a move that ends below the map
/// closes it, so the scripts' camera takes this view and the map ends. Lots are placed from any distance,
/// and a running move of the scripts comes first.
pub(in crate::saved_native_reader) fn close_for_player() {
    let left = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut().filter(|r| {
            r.camera_map
                && r.camera_controller_type == super::MAIN_CONTROLLER
                && !r.camera_controls.plop
                && !r.camera_transition.active()
                && r.camera_travel.is_none()
        }) else {
            return;
        };
        let Some(player) = reader.camera_visibility.player() else {
            return;
        };
        if !leave_for(reader, player.pose) {
            return;
        }
        super::take_player_view(reader)
    };
    if left {
        super::disable_object_follow();
    }
    notify_mode(false);
}

/// Apply the sampled pose to the same view used by scripts, particles and
/// sound. Return a zoom callback for delivery once the reader is unlocked.
pub(in crate::saved_native_reader) fn advance(reader: &mut Reader, seconds: f32) -> Option<bool> {
    let source = reader.camera_transition.source()?;
    let Some(view) = reader.applied_camera else {
        record_unimplemented_in(reader, source);
        return None;
    };
    let Some(&regular_max) = reader.camera_tuning.get(&0).and_then(|t| t.values.get(51)) else {
        record_unimplemented_in(reader, source);
        return None;
    };
    let mut transition = reader.camera_transition;
    let at_limit = |zoom: f32| (zoom - regular_max).abs() <= AT_LIMIT;
    let was = at_limit(transition.zoom(view));
    let Some(next) = transition
        .advance(view, seconds)
        .filter(|next| apply_pose(reader, next.eye, next.target))
    else {
        record_unimplemented_in(reader, source);
        return None;
    };
    reader.camera_transition = transition;
    let now = at_limit(transition.zoom(next));
    (was != now).then_some(now)
}

/// What the scripts know about the limit of the regular distance.
#[derive(Default)]
pub(super) struct Limit {
    told: bool,
    /// The camera came where it is by the player's hand in the window.
    pub(super) by_player: bool,
}

/// Adds the arrivals and departures of the view that the player moves in the
/// window to `moved`, the event of the game's own camera in this step.
pub(super) fn seen_limit(reader: &mut Reader, moved: Option<bool>) -> Option<bool> {
    let limit = &mut reader.camera_controls.limit;
    if let Some(now) = moved {
        *limit = Limit {
            told: now,
            by_player: false,
        };
        return moved;
    }
    let regular_max = *reader.camera_tuning.get(&0)?.values.get(51)?;
    let player = reader.camera_visibility.player().map(|view| view.pose);
    let distance = match player {
        Some(view) => transition::separation(view.eye, view.target),
        None => reader.camera_transition.zoom(reader.applied_camera?),
    };
    let now = !reader.camera_map && (distance - regular_max).abs() <= AT_LIMIT;
    let heard = player.is_some() || limit.by_player;
    let changed = heard && now != limit.told;
    *limit = Limit {
        told: now,
        by_player: heard && now,
    };
    changed.then_some(now)
}

pub(in crate::saved_native_reader) fn notify_zoom(at_max_zoom: bool) {
    notify(AT_MAX_ZOOM, at_max_zoom);
}
