//! Input channels are additive. Key flags describe rates, pointer travel
//! describes a displacement since the previous sample.
use super::{apply_pose, inverted, Reader, READERS};

#[derive(Default)]
pub(super) struct Motion {
    pub(super) flags: u32,
    rate: [f32; 3],
    braking: Option<f32>,
}

pub(crate) fn set(mask: u32, enabled: i8) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            let flags = &mut reader.camera_controls.motion.flags;
            if enabled != 0 {
                *flags |= mask;
            } else {
                *flags &= !mask;
            }
        }
    }
}

pub(crate) fn rotate(enabled: i8) {
    crate::windows::rotate_camera(enabled != 0);
}

impl Motion {
    fn input(&mut self, t: &[f32], dt: f32, [x, y]: [f32; 2], flips: [bool; 2]) -> [f32; 3] {
        let axis = |positive: u32, negative: u32| {
            f32::from(u8::from(self.flags & positive != 0))
                - f32::from(u8::from(self.flags & negative != 0))
        };
        let mut pitch = axis(16, 32) * t[30] - y * t[26] / dt;
        let mut yaw = axis(8, 4) * t[38] + x * t[34] / dt;
        if flips[0] {
            pitch = -pitch;
        }
        if flips[1] {
            yaw = -yaw;
        }
        let zoom = axis(1, 2);
        if pitch == 0.
            && yaw == 0.
            && self.rate[0] * self.rate[0] + self.rate[1] * self.rate[1] > 0.01
        {
            let falloff = t[41].powf(dt);
            pitch = self.rate[0] * falloff;
            yaw = self.rate[1] * falloff;
        }
        let mut speed = zoom * t[if zoom > 0. { 14 } else { 22 }];
        let previous = self.rate[2];
        if zoom == 0. && previous.abs() > 0.1 {
            let cap = t[if previous < 0. { 10 } else { 18 }];
            speed = if previous.abs() > cap {
                cap.copysign(previous)
            } else {
                previous * t[42].powf(dt)
            };
        }
        self.rate = [pitch, yaw, speed];
        self.rate
    }

    fn zoom(&mut self, t: &[f32], current: f32, limit: f32, speed: f32) -> f32 {
        let normalized = (current - t[49]) / (t[52] - t[49]);
        let velocity = ((t[44] - 1.) * normalized + 1.) * speed;
        let (distance, band, minimum) = if speed < 0. {
            (current - t[49], t[75], -0.1)
        } else {
            (limit - current, t[76], 0.1)
        };
        if speed != 0. && band > 0. && distance < band {
            let start = *self.braking.get_or_insert(velocity);
            minimum + (start - minimum) * (distance / band)
        } else {
            self.braking = None;
            velocity
        }
    }
}

pub(super) fn advance(reader: &mut Reader, dt: f32, delta: [f32; 2]) -> Option<bool> {
    if reader.camera_controls.locked || dt <= 0. || !dt.is_finite() {
        return None;
    }
    let state = &mut reader.camera_controls;
    let motion = &mut state.motion;
    if motion.flags & 63 == 0 && motion.rate == [0.; 3] && delta == [0.; 2] {
        return None;
    }
    let tuning = reader.camera_tuning.get(&0)?;
    let t = tuning.values.as_slice();
    if t.len() != 95
        || t[52] <= t[49]
        || t[51] <= t[49]
        || !t[49..=52].iter().all(|v| v.is_finite())
    {
        return None;
    }
    let view = reader.applied_camera?;
    let flips = [
        inverted("InvertVerticalRotation") != 0,
        inverted("InvertHorizontalRotation") != 0,
    ];
    let [pitch, yaw, speed] = motion.input(t, dt, delta, flips);
    let current = reader.camera_transition.zoom(view);
    let limit = if reader.camera_map || state.plop {
        t[52]
    } else {
        t[51]
    };
    let speed = motion.zoom(t, current, limit, speed);
    let zoom = if reader.camera_map && !state.plop {
        limit
    } else {
        (current + speed * dt).clamp(t[49], limit)
    };
    let at_limit = |d: f32| (d - t[51]).abs() <= 0.01;
    let changed = (at_limit(zoom) != at_limit(current)).then_some(at_limit(zoom));
    let mut next = reader.camera_transition;
    let pose = next.input(view, tuning, zoom, [pitch * dt, yaw * dt])?;
    if apply_pose(reader, pose.eye, pose.target) {
        reader.camera_transition = next;
        changed
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opposing_bits_cancel_and_releasing_only_one_reveals_the_other() {
        let mut motion = Motion {
            flags: 16 | 32 | 4,
            ..Motion::default()
        };
        let mut t = [1.; 95];
        t[30] = 2.;
        t[38] = 3.;
        assert_eq!(motion.input(&t, 1., [0.; 2], [false; 2]), [0., -3., 0.]);
        motion.flags &= !32;
        assert_eq!(motion.input(&t, 1., [0.; 2], [true, true]), [-2., 3., 0.]);
    }

    #[test]
    fn mouse_is_a_displacement_and_keys_are_rates() {
        let mut motion = Motion {
            flags: 16,
            ..Motion::default()
        };
        let t = [1.; 95];
        assert_eq!(motion.input(&t, 0.5, [2., -1.], [false; 2]), [3., 4., 0.]);
    }
}
