//! The main camera stays above the shown roof of the active lot.

use std::sync::Arc;

use super::{apply_pose, transition, Reader, SavedCameraView};
use crate::{
    saved_camera::CameraRaise,
    saved_native_reader::{lot_queries, roofs::points::Pieces},
};

/// What the original adds to the height of a roof under the eye.
const ROOF_CLEARANCE: f32 = 1.5;

/// The roof pieces of the last lot asked about. The key is the package, the lot
/// and the revision of its roof.
#[derive(Default)]
pub(in crate::saved_native_reader) struct Cache(Option<((usize, u64, u64), Option<Pieces>)>);

/// How far the applied view was moved up for a roof. It holds for the centre
/// of the orbit that it left.
#[derive(Clone, Copy, Default)]
pub(in crate::saved_native_reader) struct Raise {
    centre: [f32; 3],
    by: CameraRaise,
}

/// What the applied view contains for a roof.
pub(super) fn held(reader: &Reader) -> CameraRaise {
    let raise = reader.camera_raise;
    reader
        .applied_camera
        .map(|view| reader.camera_transition.centre(view))
        .filter(|centre| (0..3).all(|i| (centre[i] - raise.centre[i]).abs() <= super::ROUNDING))
        .map_or_else(Default::default, |_| raise.by)
}

/// Notes what the view that was just applied contains for a roof.
pub(super) fn hold(reader: &mut Reader, by: CameraRaise) {
    if let Some(view) = reader.applied_camera {
        let centre = reader.camera_transition.centre(view);
        reader.camera_raise = Raise { centre, by };
    }
}

/// Moves the applied view, and its height for a roof goes along. `to` gets the
/// points without that height.
pub(in crate::saved_native_reader) fn carry(
    reader: &mut Reader,
    to: impl Fn([f32; 3]) -> [f32; 3],
) {
    let Some(view) = reader.applied_camera else {
        return;
    };
    let raise = held(reader);
    let moved = |[x, y, z]: [f32; 3]| {
        let [x, y, z] = to([x, y - raise.height, z]);
        [x, y + raise.height, z]
    };
    if apply_pose(reader, moved(view.eye), moved(view.target)) {
        hold(reader, raise);
    }
}

/// World height that an eye over the active lot keeps to for the roofs below
/// the shown level. The other lots have none: the original takes their ground
/// level.
pub(in crate::saved_native_reader) fn under(reader: &Reader, eye: [f32; 3]) -> Option<f32> {
    let active = crate::display_levels::active()?;
    let package = crate::save_resource_scope::active_package().ok()??;
    let shown = crate::display_levels::with_lot(
        active,
        || super::super::display_level::load(&package, active),
        |levels| levels.current,
    )?;
    if shown <= 0 {
        return None;
    }
    let revision = reader
        .lot_state
        .get(&active)
        .map_or(0, |lot| lot.roofs.revision());
    let key = (Arc::as_ptr(&package) as usize, active, revision);
    let height = lot_queries::with_world(reader, Some(&package), |world| {
        let Some(lot) = world
            .lot_containing(eye[0], eye[2])?
            .filter(|lot| lot.id == active)
        else {
            return Ok(None);
        };
        let mut cache = reader.camera_roofs.borrow_mut();
        if cache.0.as_ref().map(|(of, _)| *of) != Some(key) {
            // A roof that cannot be read does not hold the camera up.
            cache.0 = Some((key, Pieces::read(&package, active, lot).ok()));
        }
        let point = lot.local(eye);
        Ok(cache
            .0
            .as_ref()
            .and_then(|(_, pieces)| pieces.as_ref()?.below([point.x, point.z], shown))
            .map(|height| height + eye[1] - point.y))
    });
    Some(height.ok()?? + ROOF_CLEARANCE)
}

/// How far a view has to go up for the roof under its eye.
fn missing(roof: Option<f32>, t: &[f32], view: &SavedCameraView) -> f32 {
    roof.map_or(0., |roof| {
        // `kMainTargetToPositionHeightRatioLot`
        let y = (view.target[1] * t[89] + view.eye[1] * (1. - t[89])).min(view.eye[1]);
        (roof + t[46] - y).max(0.)
    })
}

/// How far a view of the main camera that contains no such height has to go up
/// for the shown roof under its eye. The map has its own height.
pub(in crate::saved_native_reader) fn needed(reader: &Reader, view: &SavedCameraView) -> f32 {
    reader
        .camera_tuning
        .get(&0)
        .map(|tuning| tuning.values.as_slice())
        .filter(|t| t.len() == 95 && !reader.camera_map)
        .map_or(0., |t| missing(under(reader, view.eye), t, view))
}

/// The spring of the scripts for the height of the main camera.
pub(in crate::saved_native_reader) fn spring(reader: &Reader) -> Option<[f32; 3]> {
    let t = reader.camera_tuning.get(&0)?.values.as_slice();
    (t.len() == 95).then(|| [t[71], t[72], t[90]])
}

/// Goes on to the height that `view`, which contains none, needs.
pub(super) fn go_on(
    reader: &Reader,
    held: CameraRaise,
    view: &SavedCameraView,
    seconds: f32,
) -> CameraRaise {
    spring(reader).map_or(held, |spring| {
        held.toward(needed(reader, view), spring, seconds)
    })
}

/// Lets a move end above the roof that is shown when it starts.
pub(super) fn raise_end(reader: &Reader, t: &[f32], to: &mut SavedCameraView) -> CameraRaise {
    let height = missing(under(reader, to.eye), t, to);
    to.eye[1] += height;
    to.target[1] += height;
    CameraRaise { height, speed: 0. }
}

/// Keeps a camera at rest above the shown roof and lets it down again when the
/// roof is hidden. The view of a player has its own bound.
pub(super) fn step(reader: &mut Reader, seconds: f32) {
    let state = &reader.camera_controls;
    if seconds <= 0.
        || !seconds.is_finite()
        || state.locked
        || state.plop
        || reader.camera_map
        || reader.camera_follow.is_some()
        || reader.camera_travel.is_some()
        || reader.camera_transition.active()
        || reader.camera_visibility.manual_pose().is_some()
    {
        return;
    }
    let Some(view) = reader.applied_camera else {
        return;
    };
    if reader.camera_transition.centre(view) != view.target {
        return;
    }
    let Some(tuning) = reader.camera_tuning.get(&0) else {
        return;
    };
    let t = tuning.values.as_slice();
    if t.len() != 95 {
        return;
    }
    let held = held(reader);
    let mut rest = view;
    rest.eye[1] -= held.height;
    rest.target[1] -= held.height;
    let roof = under(reader, rest.eye);
    let mut raise = held.toward(missing(roof, t, &rest), [t[71], t[72], t[90]], seconds);
    if raise == held {
        return;
    }
    // The eye itself never stays inside the roof.
    if let Some(roof) = roof {
        raise.height = raise.height.max(roof + t[46] - rest.eye[1]);
    }
    if !raise.height.is_finite() {
        return;
    }
    rest.eye[1] += raise.height;
    rest.target[1] += raise.height;
    if transition::separation(rest.eye, rest.target) > 0.
        && apply_pose(reader, rest.eye, rest.target)
    {
        hold(reader, raise);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPRING: [f32; 3] = [30., 10., 0.3];

    #[test]
    fn the_height_goes_to_its_end_without_passing_it() {
        let mut raise = CameraRaise::default();
        let mut frames = 0;
        while raise.height != 10. {
            let next = raise.toward(10., SPRING, 0.02);
            assert!(next.height > raise.height && next.height <= 10.);
            raise = next;
            frames += 1;
            assert!(frames < 500);
        }
        assert!(frames > 20, "{frames}");
        assert_eq!(raise.speed, 0.);
        assert_eq!(raise.toward(0., SPRING, 0.5).height, 0.);
    }

    #[test]
    fn a_roof_that_ends_during_the_rise_does_not_drop_the_height() {
        let mut raise = CameraRaise::default();
        for _ in 0..15 {
            raise = raise.toward(10., SPRING, 0.02);
        }
        assert!(raise.speed > 5.);
        assert_eq!(raise.toward(0., SPRING, 0.), raise);
        while raise != CameraRaise::default() {
            let next = raise.toward(0., SPRING, 0.02);
            assert!(
                (next.height - raise.height).abs() < 0.5,
                "{raise:?} {next:?}"
            );
            raise = next;
        }
    }
}
