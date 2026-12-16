//! Photograph controller. The lens narrows independently of the stationary
//! photographer's eye. The head offset is sampled on attachment.
use super::{apply_pose, controller, inverted, transition, Reader, SavedCameraView, READERS};

#[derive(Clone, Copy)]
pub(super) struct Photo {
    owner: Option<u64>,
    head: [f32; 3],
    range: [f32; 2],
    quality: u32,
    fov: f32,
    speed: f32,
}

impl Photo {
    fn new(owner: Option<u64>, head: [f32; 3], range: [f32; 2], quality: u32) -> Self {
        Self {
            owner,
            head,
            range: if range.contains(&-1.) {
                [15., 120.]
            } else {
                range
            },
            quality: quality.min(3),
            fov: 45.,
            speed: 0.,
        }
    }

    fn zoom(&mut self, step: f32, seconds: f32) {
        let [min, max] = self.range;
        if step != 0. {
            self.speed = step;
        } else if self.quality == 3 && self.speed.abs() > 0.1 {
            self.speed *= 0.01f32.powf(seconds);
        } else {
            self.speed = 0.
        }
        self.fov = (self.fov + self.speed * seconds).max(min).min(max);
    }
}

fn head(r: &Reader, id: u64) -> [f32; 3] {
    let hash = b"b__head__".iter().fold(0x811c9dc5u32, |h, b| {
        h.wrapping_mul(0x01000193) ^ u32::from(*b)
    });
    let joint = super::super::look_target::sim_joint(r, id, hash)
        .ok()
        .flatten()
        .flatten()
        .or_else(|| {
            let key = r.animation_rigs.get(&id)?.0;
            super::super::look_target::object_joint(r, id, key, hash)
                .ok()
                .flatten()
        });
    joint.map_or([0.; 3], |matrix| matrix.map(|row| row[3]))
}

pub(crate) fn activate(id: u64, enable: bool, range: [f32; 2], quality: u32) {
    if !enable {
        controller::select(super::MAIN_CONTROLLER);
        return;
    }
    controller::select(5);
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(r) = readers
        .active
        .as_mut()
        .filter(|r| r.camera_controller_type == 5)
    else {
        return;
    };
    let owner = r.world.handle_for_guid(id).map(|_| id);
    r.camera_controls.photo = Some(Photo::new(
        owner,
        owner.map_or([0.; 3], |id| head(r, id)),
        range,
        quality,
    ));
}

pub(super) fn lens(r: &Reader) -> Option<f32> {
    let degrees = match r.camera_controller_type {
        super::cas::CONTROLLER => return r.camera_controls.cas.lens(),
        5 => r.camera_controls.photo?.fov,
        6 => r.camera_controls.flight.fov?,
        _ => return None,
    };
    (degrees > 0. && degrees < 180.).then(|| degrees.to_radians())
}

pub(super) fn advance(r: &mut Reader, dt: f32, [x, y]: [f32; 2]) {
    if dt <= 0. || !dt.is_finite() {
        return;
    }
    let Some(view) = r.applied_camera else { return };
    let Some([pitch, yaw]) = transition::orientation(view, view.target) else {
        return;
    };
    let flags = r.camera_controls.motion.flags;
    let axis =
        |a: u32, b: u32| f32::from(u8::from(flags & a != 0)) - f32::from(u8::from(flags & b != 0));
    let photo = r
        .camera_controls
        .photo
        .get_or_insert_with(|| Photo::new(None, [0.; 3], [-1.; 2], 3));
    let eye = photo
        .owner
        .and_then(|id| r.world.world_pose(id))
        .map_or(view.eye, |pose| {
            std::array::from_fn(|i| pose.position[i] + photo.head[i])
        });
    let flip = |key| if inverted(key) == 0 { 1. } else { -1. };
    let pitch = (pitch.to_radians()
        + (axis(16, 32) * dt * 0.3 - y * 0.003) * flip("InvertVerticalRotation"))
    .clamp(-85f32.to_radians(), 85f32.to_radians());
    let yaw =
        yaw.to_radians() + (axis(8, 4) * dt * 0.3 + x * 0.003) * flip("InvertHorizontalRotation");
    photo.zoom(axis(2, 1) * 30., dt);
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let dir = [sy * cp, sp, -cy * cp];
    let next = SavedCameraView {
        eye,
        target: std::array::from_fn(|i| eye[i] + dir[i]),
    };
    apply_pose(r, next.eye, next.target);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_zoom_pair_resets_both_limits_and_quality_controls_coasting() {
        let mut automatic = Photo::new(None, [0.; 3], [-1., 90.], 8);
        assert_eq!(automatic.range, [15., 120.]);
        automatic.zoom(30., 1.);
        automatic.zoom(0., 0.1);
        assert!(automatic.fov > 75.);
        let mut manual = Photo::new(Some(7), [0.; 3], [20., 55.], 1);
        manual.zoom(-30., 0.2);
        manual.zoom(0., 0.2);
        assert_eq!(manual.fov, 39.);
        manual.zoom(30., 1.);
        assert_eq!(manual.fov, 55.);
    }
}
