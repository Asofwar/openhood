//! Camera controller selection and mode switches belong to the loaded
//! world. The debug view is separate. CAS temporarily owns the scene view
//! and gives the saved pose back when another controller takes over.
use super::{apply_pose, map, Reader, SavedCameraView, READERS};

#[derive(Default)]
pub(in crate::saved_native_reader) struct State {
    before_cas: Option<SavedCameraView>,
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
        if from == 5 && to != 5 {
            view = self.before_photo.take().or(view);
            self.photo = None;
        }
        if from == 4 {
            view = self.before_cas.take().or(view);
        }
        if from == 3 {
            view = self.before_debug.take().or(view);
        }
        if to == 4 {
            self.before_cas = view;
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

pub(crate) fn select(kind: u32) -> i8 {
    {
        let Ok(mut readers) = READERS.lock() else {
            return 1;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 1;
        };
        let old = reader.camera_controller_type;
        reader.camera_controller_type = kind;
        if let Some(view) = reader
            .camera_controls
            .switch(old, kind, reader.applied_camera)
        {
            if reader.applied_camera != Some(view) {
                apply_pose(reader, view.eye, view.target);
            }
        }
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

pub(in crate::saved_native_reader) fn advance(
    reader: &mut Reader,
    seconds: f32,
    delta: [f32; 2],
) -> (bool, Option<bool>) {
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
    let lost = super::update_follow(reader);
    let moved = super::travel::advance(reader, seconds);
    let zoom = map::advance(reader, seconds).or(moved);
    let zoom = super::motion::advance(reader, seconds, delta).or(zoom);
    super::tether::constrain(reader);
    super::shake::advance(reader, seconds);
    (lost, zoom)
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
        assert_eq!(state.switch(4, 3, other), main);
        assert_eq!(state.switch(3, 1, other), main);
    }
}
