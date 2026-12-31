//! The main camera stays above the shown roof of the active lot.

use std::sync::Arc;

use super::{apply_pose, transition, Reader, SavedCameraView};
use crate::saved_native_reader::{lot_queries, roofs::points::Pieces};

/// What the original adds to the height of a roof under the eye.
const ROOF_CLEARANCE: f32 = 1.5;
/// After a longer frame the original does not smooth the height.
const LONGEST_SPRING_STEP: f32 = 0.1;

/// The roof pieces of the last lot asked about. The key is the package, the lot
/// and the revision of its roof.
#[derive(Default)]
pub(in crate::saved_native_reader) struct Cache(Option<((usize, u64, u64), Option<Pieces>)>);

/// How far a view was moved up for a roof. It holds for the target it left.
#[derive(Clone, Copy, Default)]
pub(in crate::saved_native_reader) struct Raise {
    target: [f32; 3],
    height: f32,
    speed: f32,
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

/// Lets a move end above the roof that is shown when it starts.
pub(super) fn raise_end(reader: &Reader, t: &[f32], to: &mut SavedCameraView) -> Raise {
    let height = missing(under(reader, to.eye), t, to);
    to.eye[1] += height;
    to.target[1] += height;
    Raise {
        target: to.target,
        height,
        speed: 0.,
    }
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
    let held = Some(reader.camera_raise)
        .filter(|raise| raise.target == view.target)
        .unwrap_or_default();
    let mut rest = view;
    rest.eye[1] -= held.height;
    rest.target[1] -= held.height;
    let roof = under(reader, rest.eye);
    let needed = missing(roof, t, &rest);
    // The sums round anew at each step.
    if held.speed == 0. && (needed - held.height).abs() <= 0.001 {
        return;
    }
    let mut raise = spring(held, needed, [t[71], t[72], t[90]], seconds);
    // The eye itself never stays inside the roof.
    if let Some(roof) = roof {
        raise.height = raise.height.max(roof + t[46] - rest.eye[1]);
    }
    if !raise.height.is_finite() {
        return;
    }
    rest.eye[1] += raise.height;
    rest.target[1] += raise.height;
    raise.target = rest.target;
    if transition::separation(rest.eye, rest.target) > 0.
        && apply_pose(reader, rest.eye, rest.target)
    {
        reader.camera_raise = raise;
    }
}

/// `kMainHeightSpringConstant`, `kMainHeightDampingConstant` and
/// `kMainHeightSpringMinClamp` of the scripts move the height to its end.
fn spring(held: Raise, end: f32, [pull, damping, slowest]: [f32; 3], seconds: f32) -> Raise {
    let left = end - held.height;
    let there = Raise {
        height: end,
        speed: 0.,
        ..held
    };
    if seconds >= LONGEST_SPRING_STEP {
        return there;
    }
    let force = left * pull - held.speed * damping;
    let mut speed = held.speed + force * seconds;
    if speed.abs() < slowest && force * left > 0. && speed * left >= 0. {
        speed = slowest.copysign(left);
    }
    let way = speed * seconds;
    if (way >= 0. && way >= left) || (way < 0. && way <= left) {
        return there;
    }
    Raise {
        height: held.height + way,
        speed,
        ..held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_height_goes_to_its_end_without_passing_it() {
        let mut raise = Raise::default();
        let mut frames = 0;
        while raise.height != 10. {
            let next = spring(raise, 10., [30., 10., 0.3], 0.02);
            assert!(next.height > raise.height && next.height <= 10.);
            raise = next;
            frames += 1;
            assert!(frames < 500);
        }
        assert!(frames > 20, "{frames}");
        assert_eq!(raise.speed, 0.);
        assert_eq!(spring(raise, 0., [30., 10., 0.3], 0.5).height, 0.);
    }
}
