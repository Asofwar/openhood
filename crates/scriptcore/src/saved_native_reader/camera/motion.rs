//! Input channels are additive. Key flags describe rates, pointer travel
//! describes a displacement since the previous sample.
use super::{apply_pose, inverted, Reader, READERS};

#[derive(Default)]
pub(super) struct Motion {
    pub(super) flags: u32,
    rate: [f32; 3],
    braking: Option<f32>,
    /// A travel left the view outside the regular distances.
    outside: bool,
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
    #[cfg(test)]
    pub(super) fn running(&self) -> [f32; 3] {
        self.rate
    }

    fn axis(&self, positive: u32, negative: u32) -> f32 {
        f32::from(u8::from(self.flags & positive != 0))
            - f32::from(u8::from(self.flags & negative != 0))
    }

    /// Whether the player turns and zooms now. A view that only rolls on after
    /// an input does not count.
    fn fresh(&self, delta: [f32; 2]) -> [bool; 2] {
        let turns = self.axis(16, 32) != 0. || self.axis(8, 4) != 0. || delta != [0.; 2];
        [turns, self.axis(1, 2) != 0.]
    }

    fn input(&mut self, t: &[f32], dt: f32, [x, y]: [f32; 2], flips: [bool; 2]) -> [f32; 3] {
        let mut pitch = self.axis(16, 32) * t[30] - y * t[26] / dt;
        let mut yaw = self.axis(8, 4) * t[38] + x * t[34] / dt;
        if flips[0] {
            pitch = -pitch;
        }
        if flips[1] {
            yaw = -yaw;
        }
        let zoom = self.axis(1, 2);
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

    fn zoom(&mut self, t: &[f32], current: f32, [near, far]: [f32; 2], speed: f32) -> f32 {
        let normalized = (current - t[49]) / (t[52] - t[49]);
        let velocity = ((t[44] - 1.) * normalized + 1.) * speed;
        let (distance, band, minimum) = if speed < 0. {
            (current - near, t[75], -0.1)
        } else {
            (far - current, t[76], 0.1)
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

/// Whether the player's input keeps a view at this distance at the one of the
/// map. The window may look at a Sim from nearby while the map mode is on, and
/// lots are placed in the town from any distance.
fn held_at_map(reader: &Reader, distance: f32, map: f32) -> bool {
    reader.camera_map
        && !reader.camera_controls.plop
        && (reader.camera_transition.active() || distance + 2. > map)
}

/// The nearest and farthest distance the player's input reaches from a view at
/// `distance`. No zoom leaves the map.
pub(in crate::saved_native_reader) fn distances(
    reader: &Reader,
    t: &[f32],
    distance: f32,
) -> Option<[f32; 2]> {
    let &[near, _, far, map] = t.get(49..=52)? else {
        return None;
    };
    let bounds = if held_at_map(reader, distance, map) {
        [map, map]
    } else if reader.camera_controls.plop {
        [near, map]
    } else {
        [near, far]
    };
    (near > 0. && near < bounds[1] && bounds[1].is_finite()).then_some(bounds)
}

/// What one click of the wheel does to the distance: the way in and out at the
/// nearest distance, and the growth of both for each metre beyond it.
///
/// A click is an eighth of a second at the speed of the mouse. The camera then
/// rolls on from that speed and stops below a tenth.
pub(in crate::saved_native_reader) fn wheel(t: &[f32]) -> Option<[f32; 3]> {
    if t.len() != 95 || !(t[42] > 0. && t[42] < 1.) || t[49] <= 0. || t[52] <= t[49] {
        return None;
    }
    let way = |speed: f32| 0.125 * speed + (speed - 0.1).max(0.) / -t[42].ln();
    let wheel = [way(t[10]), way(t[18]), (t[44] - 1.) / (t[52] - t[49])];
    wheel
        .iter()
        .all(|v| v.is_finite() && *v > 0.)
        .then_some(wheel)
}

/// How the player walks a view at `distance`, see `CameraBoundsV5::walk` and
/// `CameraBoundsV5::edge`. The keys and the edge of the screen have speeds of
/// their own. Unusable ones of the keys give way to ours, those of the edge
/// turn only the edge off.
pub(in crate::saved_native_reader) fn walk(
    t: &[f32],
    distance: f32,
) -> Option<([f32; 4], [f32; 2])> {
    if t.len() != 95 || t[49] <= 0. || t[52] <= t[49] {
        return None;
    }
    let growth = 1. + (t[43] - 1.) / (t[52] - t[49]) * (distance - t[49]);
    if !(growth.is_finite() && growth > 0.) {
        return None;
    }
    let usable = |speeds: &[f32; 2]| speeds.iter().all(|v| v.is_finite() && *v >= 0.);
    let [alone, shift] = Some([t[0], t[1]]).filter(usable).unwrap_or([6., 16.]);
    let edge = Some([t[6], t[7]]).filter(usable).unwrap_or_default();
    // A speed that would never fade stops at once instead.
    let left = Some(t[40]).filter(|v| (0.0..1.).contains(v)).unwrap_or(0.);
    Some(([alone, shift, growth, left], edge))
}

/// Returns whether the player has left the followed object, and an arrival at
/// the limit of the regular distance or a departure from it.
pub(super) fn advance(reader: &mut Reader, dt: f32, delta: [f32; 2]) -> (bool, Option<bool>) {
    let state = &reader.camera_controls;
    let motion = &state.motion;
    let idle = motion.flags & 63 == 0 && motion.rate == [0.; 3] && delta == [0.; 2];
    if state.locked || dt <= 0. || !dt.is_finite() || idle {
        return (false, None);
    }
    // The way to or from the map does not give way to the player. An input would
    // end its curve and leave the eye at the height where it is. What the player
    // does on the way does not roll on after it either.
    if reader.camera_transition.changes_mode() {
        reader.camera_controls.motion.rate = [0.; 3];
        return (false, None);
    }
    let fresh = motion.fresh(delta);
    let left = super::take_player_view(reader);
    let travels = reader.camera_travel.is_some();
    if travels && fresh != [false; 2] {
        super::take_player_orbit(reader);
    }
    let taken = travels.then_some(fresh);
    (left, turn(reader, dt, delta, taken))
}

/// `taken` tells during a travel whether the player turns and zooms now.
fn turn(reader: &mut Reader, dt: f32, delta: [f32; 2], taken: Option<[bool; 2]>) -> Option<bool> {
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
    let current = reader.camera_transition.zoom(view);
    let held = held_at_map(reader, current, t[52]);
    let state = &mut reader.camera_controls;
    let motion = &mut state.motion;
    let flips = [
        inverted("InvertVerticalRotation") != 0,
        inverted("InvertHorizontalRotation") != 0,
    ];
    let [pitch, yaw, speed] = motion.input(t, dt, delta, flips);
    let limit = if reader.camera_map || state.plop {
        t[52]
    } else {
        t[51]
    };
    // A travel can have the eye far outside the regular distances. As with the
    // wheel, that view does not jump into them, also after the travel.
    motion.outside = (taken.is_some() || motion.outside) && !(t[49]..=limit).contains(&current);
    let [near, far] = if motion.outside {
        [t[49].min(current), limit.max(current)]
    } else {
        [t[49], limit]
    };
    let speed = motion.zoom(t, current, [near, far], speed);
    let zoom = if held {
        limit
    } else {
        (current + speed * dt).clamp(near, far)
    };
    let at_limit = |d: f32| (d - t[51]).abs() <= 0.01;
    let changed = (at_limit(zoom) != at_limit(current)).then_some(at_limit(zoom));
    let mut next = reader.camera_transition;
    let pose = next.input(view, tuning, zoom, [pitch * dt, yaw * dt], taken)?;
    if apply_pose(reader, pose.eye, pose.target) {
        reader.camera_transition = next;
        // A view that rolls on does not take the eye from the scripts.
        if let Some((travel, _)) = reader
            .camera_travel
            .as_mut()
            .zip(taken)
            .filter(|(travel, fresh)| !travel.carries_eye() || *fresh != [false; 2])
        {
            travel.keep_orbit(pose, next.centre(pose));
        }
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

    /// Runs the camera itself: the click is one frame long, then it rolls on.
    #[test]
    fn a_click_of_the_wheel_goes_as_far_as_the_camera_rolls() {
        let mut t = [0.; 95];
        (t[10], t[18], t[14], t[22]) = (0.6, 0.8, 1.5, 1.5);
        (t[41], t[42], t[44]) = (0.01, 0.05, 900.);
        (t[49], t[51], t[52]) = (3., 110., 750.);
        let [near, out, growth] = wheel(&t).unwrap();
        const DT: f32 = 1e-3;
        for (way, sign, speed) in [(near, -1., t[10]), (out, 1., t[18])] {
            for from in [10_f32, 40.] {
                let mut distance = from;
                let mut motion = Motion::default();
                motion.rate[2] = sign * 0.125 * speed / DT;
                distance += motion.zoom(&t, distance, [t[49], t[51]], motion.rate[2]) * DT;
                while motion.rate[2].abs() > 0.1 {
                    let [_, _, speed] = motion.input(&t, DT, [0.; 2], [false; 2]);
                    distance += motion.zoom(&t, distance, [t[49], t[51]], speed) * DT;
                }
                let base = from - t[49] + 1. / growth;
                let expected = from + base * ((sign * growth * way).exp() - 1.);
                assert!(
                    (distance - expected).abs() < 0.02 * (from - expected).abs(),
                    "{from}: {distance} is not {expected}"
                );
            }
        }
        t[42] = 1.;
        assert!(wheel(&t).is_none());
    }

    /// The tuning of the installed game.
    #[test]
    fn a_walk_moves_a_far_view_faster() {
        let mut t = [0.; 95];
        (t[0], t[1], t[40]) = (3.5, 10., 0.015);
        (t[6], t[7]) = (2.5, 5.);
        (t[43], t[49], t[52]) = (50., 3.125, 750.);
        for (distance, slow) in [
            (3.125, 3.5),
            (10., 5.08),
            (30., 9.67),
            (110., 28.04),
            (750., 175.),
        ] {
            let ([alone, shift, growth, left], edge) = walk(&t, distance).unwrap();
            assert!((alone * growth - slow).abs() < 0.01, "{distance}: {growth}");
            assert_eq!((alone, shift, left), (3.5, 10., 0.015));
            assert_eq!(edge, [2.5, 5.]);
        }
        assert!(walk(&t, f32::NAN).is_none());
        let with = |index: usize, value: f32| {
            let mut t = t;
            t[index] = value;
            walk(&t, 3.125)
        };
        assert!(with(52, t[49]).is_none());
        // No rest of the speed changes the speeds themselves.
        for left in [0., 1., 2., -1., f32::NAN] {
            let stops = ([3.5, 10., 1., 0.], [2.5, 5.]);
            assert_eq!(with(40, left), Some(stops), "{left}");
        }
        // Nor do the speeds of the keys and of the edge change each other.
        assert_eq!(with(0, 0.), Some(([0., 10., 1., 0.015], [2.5, 5.])));
        assert_eq!(with(0, -1.), Some(([6., 16., 1., 0.015], [2.5, 5.])));
        assert_eq!(with(6, -1.), Some(([3.5, 10., 1., 0.015], [0.; 2])));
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
