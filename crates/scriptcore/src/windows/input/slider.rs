//! Built-in slider procedure, reached only after unhandled script messages.
//! The thumb centers on the pointer and one press on the track jumps there.
use super::*;

#[cfg(test)]
mod tests;

const VALUE: u32 = 0xeec1_e001;
const MIN: u32 = 0xeec1_e002;
const MAX: u32 = 0xeec1_e003;
const ORIENTATION: u32 = 0xeec1_e004;
/// `UIValueChangedEventArgs`: control id, old value, new value.
const CHANGED: u32 = 0xef00_a884;
const THUMB: usize = 1;
const TRACK: usize = 2;

/// The components under the pointer and under the held button.
#[derive(Clone, Copy, Default)]
pub(in crate::windows) struct Parts {
    hot: Option<usize>,
    pressed: Option<usize>,
}

impl Parts {
    /// The picture state of an enabled component.
    pub(in crate::windows) fn state(self, part: usize) -> u32 {
        if self.hot != Some(part) {
            0
        } else if self.pressed == Some(part) {
            3
        } else {
            2
        }
    }
}

#[derive(Clone, Copy)]
struct Track {
    regions: [[f32; 4]; 7],
    axis: usize,
}

impl Track {
    /// The thumb covers the track.
    fn part_at(&self, point: [f32; 2]) -> Option<usize> {
        [THUMB, TRACK, 0].into_iter().find(|&part| {
            let [l, t, r, b] = self.regions[part];
            (l..r).contains(&point[0]) && (t..b).contains(&point[1])
        })
    }

    /// The nearest value for a thumb centered on `point`. A vertical slider
    /// has its largest value at the top.
    fn value_at(&self, point: [f32; 2], [min, max]: [i32; 2]) -> i32 {
        let axis = self.axis;
        let length = |part: usize| self.regions[part][axis + 2] - self.regions[part][axis];
        let travel = length(TRACK) - length(THUMB);
        let start = (point[axis] - length(THUMB) * 0.5).max(0.).min(travel);
        let ratio = start / travel;
        let steps = (f64::from(max.wrapping_sub(min)) * f64::from(ratio) + 0.5).floor();
        // A thumb as long as the track has no ratio. The original conversion
        // to an integer then gives the smallest one.
        let steps = if steps.is_nan() {
            i32::MIN
        } else {
            steps as i32
        };
        if axis == 0 {
            min.wrapping_add(steps)
        } else {
            max.wrapping_sub(steps)
        }
    }
}

fn limited(value: i32, [min, max]: [i32; 2]) -> i32 {
    value.min(max).max(min)
}

impl Router<'_> {
    fn is_slider(&self, handle: u32) -> bool {
        lock(self.windows)
            .windows
            .get(&handle)
            .is_some_and(|w| w.attached && family(w) == Family::Slider)
    }

    /// A slider without a drawable has no components to hit.
    fn track(&self, handle: u32) -> Option<Track> {
        let axis = {
            let r = lock(self.windows);
            let w = r.windows.get(&handle)?;
            w.properties.get(&DRAWABLE_PROPERTY)?;
            usize::from(w.word_or(ORIENTATION, 2) != 1)
        };
        // Image sizes are read without the window lock.
        let regions = image_frame::control_regions(self.windows, handle)?;
        Some(Track { regions, axis })
    }

    fn slider_parts(&self, handle: u32, change: impl FnOnce(&mut Parts)) {
        let mut r = lock(self.windows);
        if let Some(w) = r.windows.get_mut(&handle) {
            change(&mut w.slider);
            r.invalidate(handle);
        }
    }

    pub(super) fn slider_leave(&self, handle: u32) {
        if self.is_slider(handle) {
            self.slider_parts(handle, |parts| parts.hot = None);
        }
    }

    pub(super) fn slider_control(&self, event: UiEvent) -> bool {
        let handle = event.window;
        if !matches!(event.kind, DOWN | MOVE | UP) || !self.is_slider(handle) {
            return false;
        }
        let point = [event.area[0], event.area[1]];
        let held = self.slot(MOUSE).capture == Some(handle);
        match event.kind {
            DOWN => {
                let track = self.track(handle);
                let part = track.and_then(|track| track.part_at(point));
                self.slider_parts(handle, |parts| parts.pressed = part);
                if part.is_none() {
                    return true;
                }
                self.capture(MOUSE, Some(handle), false);
                if part == Some(TRACK) {
                    self.slide(handle, track, point);
                }
            }
            MOVE if held => {
                let pressed = lock(self.windows)
                    .windows
                    .get(&handle)
                    .and_then(|w| w.slider.pressed);
                if pressed == Some(THUMB) {
                    self.slide(handle, self.track(handle), point);
                }
            }
            _ => {
                if event.kind == UP {
                    self.release(MOUSE, handle);
                    self.slider_parts(handle, |parts| parts.pressed = None);
                }
                // Releasing the capture can run a script that moves the slider.
                let part = self.track(handle).and_then(|track| track.part_at(point));
                self.slider_parts(handle, |parts| parts.hot = part);
            }
        }
        true
    }

    /// Store the value under the pointer and tell the scripts. A disabled
    /// slider keeps its value.
    fn slide(&self, handle: u32, track: Option<Track>, point: [f32; 2]) {
        let event = {
            let mut r = lock(self.windows);
            let Some(w) = r
                .windows
                .get_mut(&handle)
                .filter(|w| w.attached && w.flags & 2 != 0)
            else {
                return;
            };
            let limits = [w.word_or(MIN, 0) as i32, w.word_or(MAX, 256) as i32];
            let Some(value) = track.map(|track| track.value_at(point, limits)) else {
                return;
            };
            let value = limited(value, limits);
            // A script can store any value. The layout limits it before the
            // pointer reads it.
            let old = limited(w.word_or(VALUE, 0) as i32, limits);
            w.properties.insert(VALUE, PropertyValue::Signed(value));
            if value == old {
                return;
            }
            let command = w.word_or(COMMAND, 0);
            let id = if command == 0 { w.id } else { command };
            let event = UiEvent {
                destination: w.parent.unwrap_or(0),
                second: old,
                third: value,
                source: handle,
                ..window_event(handle, CHANGED, id as i32)
            };
            r.invalidate(handle);
            event
        };
        command(self.windows, self.callback, event);
        let mut registry = lock(self.windows);
        let Some(w) = registry.windows.get_mut(&handle) else {
            return;
        };
        let mut sent = Vec::new();
        first_change_flag(w, handle, &mut sent);
        deliver(
            self.windows,
            registry,
            &|event| {
                (self.callback)(event);
            },
            handle,
            sent,
        );
    }
}
