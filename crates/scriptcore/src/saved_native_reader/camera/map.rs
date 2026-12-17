//! Scripted orbit changes, map mode and the main camera's two boolean events.
use super::{apply_pose, record_unimplemented_in, Reader, READERS};
use std::sync::OnceLock;

#[cfg(test)]
mod tests;

const MAP_VIEW_ENABLED: u32 = 3;
const AT_MAX_ZOOM: u32 = 4;
pub(super) const LERP: &str = "Camera_RequestLerpToZoomAndRotation";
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
    let map_view = event == MAP_VIEW_ENABLED;
    // A script exception is reported by the bridge and stops under its own
    // name, apart from a handler that could not be bound.
    let stop = match (status, map_view) {
        (1, _) => return,
        (crate::windows::services::SCRIPT_FAULT, true) => "OnCameraMapViewEnabled:script_exception",
        (crate::windows::services::SCRIPT_FAULT, false) => "OnCameraAtMaxZoom:script_exception",
        (_, true) => "OnCameraMapViewEnabled",
        (_, false) => "OnCameraAtMaxZoom",
    };
    super::super::record_unimplemented(stop);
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
pub(crate) fn lerp(zoom: f32, pitch: f32, yaw: f32, seconds: f32) {
    let enabled = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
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
        let enabled = transition.effective_map();
        if reader.camera_map == enabled {
            return;
        }
        reader.camera_map = enabled;
        enabled
    };
    notify(MAP_VIEW_ENABLED, enabled);
}

fn request(seconds: f32, exit: Option<(f32, f32)>) {
    let enabled = exit.is_none();
    let (handle, reenter) = {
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
        (reader.handle, !enabled && transition.effective_map())
    };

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
        if reader.handle != handle || reader.camera_map || !reader.camera_transition.effective_map()
        {
            return;
        }
        reader.camera_map = true;
    }
    notify(MAP_VIEW_ENABLED, true);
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
    let at_limit = |zoom: f32| (zoom - regular_max).abs() <= 0.01;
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

pub(in crate::saved_native_reader) fn notify_zoom(at_max_zoom: bool) {
    notify(AT_MAX_ZOOM, at_max_zoom);
}
