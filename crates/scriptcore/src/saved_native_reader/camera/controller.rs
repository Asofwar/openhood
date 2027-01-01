//! Camera controller selection and mode switches belong to the loaded
//! world. The debug view is separate. CAS temporarily owns the scene view
//! and gives the saved pose back when another controller takes over.
use super::{apply_pose, map, Reader, SavedCameraView, READERS};

#[derive(Default)]
pub(in crate::saved_native_reader) struct State {
    before_cas: Option<(u32, Option<SavedCameraView>)>,
    pub(super) cas: super::cas::Camera,
    before_debug: Option<SavedCameraView>,
    before_photo: Option<SavedCameraView>,
    pub(super) photo: Option<super::photo::Photo>,
    pub(in crate::saved_native_reader) flight: super::flight::Flight,
    pub(super) plop: bool,
    pub(super) stairs: bool,
    pub(super) locked: bool,
    pub(super) entry: bool,
    pub(super) tutorial: bool,
    pub(super) motion: super::motion::Motion,
    pub(super) limit: super::map::Limit,
    pub(super) tether: Option<super::tether::Tether>,
    pub(in crate::saved_native_reader) boat: Option<super::super::lot_state::houseboat::Tracking>,
}

impl State {
    fn switch(
        &mut self,
        from: u32,
        to: u32,
        current: Option<SavedCameraView>,
    ) -> Option<SavedCameraView> {
        let mut view = current;
        let mut from = from;
        if to == super::cas::CONTROLLER {
            if from != to {
                self.before_cas = Some((from, current));
            }
            return current;
        }
        if from == super::cas::CONTROLLER {
            if let Some((suspended, pose)) = self.before_cas.take() {
                from = suspended;
                view = pose;
                if to == suspended {
                    return view;
                }
            }
        }
        if from == 5 && to != 5 {
            view = self.before_photo.take().or(view);
            self.photo = None;
        }
        if from == 3 {
            view = self.before_debug.take().or(view);
        }
        if to == 3 {
            self.before_debug = view;
        }
        if to == 5 && from != 5 {
            self.before_photo = view;
        }
        view
    }
}

pub(super) fn select_in(reader: &mut Reader, kind: u32) {
    let old = reader.camera_controller_type;
    if old != kind {
        if kind == super::cas::CONTROLLER {
            super::cas::enter(reader);
        }
        reader.cas_scene.set_camera(kind == super::cas::CONTROLLER);
    }
    reader.camera_controller_type = kind;
    let view = reader
        .camera_controls
        .switch(old, kind, reader.applied_camera);
    if let Some(view) = view {
        if reader.applied_camera != Some(view) {
            apply_pose(reader, view.eye, view.target);
        }
    } else if old == super::cas::CONTROLLER {
        reader.applied_camera = None;
    }
    // CAS has no view of the player.
    super::place_observers(reader);
}

pub(crate) fn select(kind: u32) -> i8 {
    {
        let Ok(mut readers) = READERS.lock() else {
            return 1;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 1;
        };
        select_in(reader, kind);
    }
    // The manager broadcasts the selected number even on a reselection.
    // An event listener can inspect or replace the controller immediately.
    map::controller_event(2, kind);
    1
}

pub(super) fn main_mode(change: impl FnOnce(&mut State)) -> bool {
    READERS.lock().is_ok_and(|mut readers| {
        let Some(reader) = readers
            .active
            .as_mut()
            .filter(|r| r.camera_controller_type == super::MAIN_CONTROLLER)
        else {
            return false;
        };
        change(&mut reader.camera_controls);
        true
    })
}

pub(crate) fn stairs(value: i8) {
    main_mode(|mode| mode.stairs = value != 0);
}
pub(crate) fn plop(enabled: bool) {
    main_mode(|mode| mode.plop = enabled);
}
pub(crate) fn tutorial(value: i8) -> i8 {
    if main_mode(|mode| mode.tutorial = value != 0) {
        value
    } else {
        0
    }
}
pub(crate) fn entry(value: i8) -> i8 {
    if main_mode(|mode| mode.entry = value != 0) {
        value
    } else {
        0
    }
}

/// The longest step of a camera in seconds. After a longer frame the original
/// moves its camera by this much and drops the rest, so that a player sees the
/// whole flight over the town also when the first frames after a load are slow.
const LONGEST_STEP: f32 = 0.5;

pub(in crate::saved_native_reader) fn advance(
    reader: &mut Reader,
    seconds: f32,
    delta: [f32; 2],
) -> (bool, Option<bool>) {
    let seconds = seconds.min(LONGEST_STEP);
    if reader.camera_controller_type != super::MAIN_CONTROLLER {
        // A walk under another camera is not one of the main camera.
        super::forget_walk();
    }
    if reader.camera_controller_type == super::cas::CONTROLLER {
        super::cas::advance(reader, seconds);
        return (false, None);
    }
    if reader.camera_controller_type == 6 {
        super::flight::advance(reader, seconds);
        return (false, None);
    }
    if reader.camera_controller_type == 5 {
        super::photo::advance(reader, seconds, delta);
        return (false, None);
    }
    if reader.camera_controller_type != super::MAIN_CONTROLLER {
        return (false, None);
    }
    let changing = reader.camera_transition.active();
    super::super::lot_state::houseboat::step(reader, changing);
    let left = super::take_walk(reader);
    let lost = left || super::step_follow(reader, seconds);
    let moved = super::travel::advance(reader, seconds);
    let zoom = map::advance(reader, seconds).or(moved);
    let (left, moved) = super::motion::advance(reader, seconds, delta);
    let zoom = map::seen_limit(reader, moved.or(zoom));
    super::roof::step(reader, seconds);
    super::tether::constrain(reader);
    super::shake::advance(reader, seconds);
    (lost || left, zoom)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cas_and_debug_restore_the_scene_camera() {
        let mut state = State::default();
        let main = Some(SavedCameraView {
            eye: [1., 2., 3.],
            target: [0.; 3],
        });
        let other = Some(SavedCameraView {
            eye: [8., 3., 7.],
            target: [1.; 3],
        });
        assert_eq!(state.switch(1, 4, main), main);
        assert_eq!(state.switch(4, 4, other), other);
        assert_eq!(state.switch(4, 3, other), main);
        assert_eq!(state.switch(3, 1, other), main);
    }
}
