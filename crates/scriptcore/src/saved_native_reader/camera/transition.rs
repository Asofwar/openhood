//! Zoom and pitch interpolation for the main camera's map transitions.
use super::{CameraTuning, SavedCameraView};

#[cfg(test)]
mod tests;

/// Missing distance and pitch arguments are independent in the script ABI.
const UNSET: f32 = -100.;

#[derive(Clone, Copy, Debug)]
struct Angles {
    down: f32,
    up: f32,
    horizon: f32,
}

impl Angles {
    fn constrain(self, pitch: f32) -> f32 {
        pitch.max(self.down).min(self.up)
    }
}

#[derive(Clone, Copy, Debug)]
struct Limits {
    zoom: [f32; 4],
    angles: [Angles; 4],
    look_at_sky: bool,
}

impl Limits {
    fn read(tuning: &CameraTuning) -> Option<Self> {
        let values: &[f32; 95] = tuning.values.as_slice().try_into().ok()?;
        let zoom: [f32; 4] = values[49..53].try_into().ok()?;
        if zoom[0] <= 0.
            || zoom.windows(2).any(|w| w[0] >= w[1])
            || !values[49..65].iter().all(|v| v.is_finite())
        {
            return None;
        }
        let angles = std::array::from_fn(|i| Angles {
            horizon: values[53 + i].to_radians(),
            up: values[57 + i].to_radians(),
            down: values[61 + i].to_radians(),
        });
        Some(Self {
            zoom,
            angles,
            look_at_sky: tuning.flag,
        })
    }

    /// Catmull-Rom uses the local parameter of the current zoom interval.
    /// The two outside controls are a repeat at the near end and a linear
    /// extrapolation at the far end.
    fn at(&self, distance: f32) -> Angles {
        let i = self.zoom[1..]
            .iter()
            .position(|&end| distance <= end)
            .unwrap_or(2);
        let t = ((distance - self.zoom[i]) / (self.zoom[i + 1] - self.zoom[i])).min(1.);
        let square = t * t;
        let cube = square * t;
        let interpolate = |get: fn(Angles) -> f32| {
            let a = get(self.angles[i.saturating_sub(1)]);
            let b = get(self.angles[i]);
            let c = get(self.angles[i + 1]);
            let d = self.angles.get(i + 2).map_or(2. * c - b, |&last| get(last));
            0.5 * ((2. * square - cube - t) * a
                + (4. * square - 3. * cube + t) * c
                + (3. * cube - 5. * square + 2.) * b
                + (cube - square) * d)
        };
        Angles {
            down: interpolate(|a| a.down),
            up: interpolate(|a| a.up),
            horizon: interpolate(|a| a.horizon),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Orbit {
    distance: f32,
    pitch: f32,
    yaw: f32,
}

fn separation(eye: [f32; 3], point: [f32; 3]) -> f32 {
    let [x, y, z]: [f32; 3] = std::array::from_fn(|i| point[i] - eye[i]);
    (z * z + y * y + x * x).sqrt()
}

impl Orbit {
    fn from_view(view: SavedCameraView, centre: [f32; 3]) -> Option<Self> {
        let [x, y, z]: [f32; 3] = std::array::from_fn(|i| view.target[i] - view.eye[i]);
        let sight = separation(view.eye, view.target);
        let distance = if centre == view.target {
            sight
        } else {
            separation(view.eye, centre)
        };
        if !sight.is_finite() || sight == 0. || !distance.is_finite() || distance == 0. {
            return None;
        }
        let pitch = (y / sight).clamp(-1., 1.).asin();
        let yaw = x.atan2(-z).rem_euclid(std::f32::consts::TAU);
        Some(Self {
            distance,
            pitch,
            yaw,
        })
    }

    fn offset(self, pitch: f32) -> [f32; 3] {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = pitch.sin_cos();
        [sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch].map(|v| v * self.distance)
    }
}

#[derive(Clone, Copy, Debug)]
struct Curve {
    limits: Limits,
    start: Orbit,
    end_distance: f32,
    end_pitch: f32,
    entering: bool,
    elapsed: f32,
    duration: f32,
}

impl Curve {
    fn sample(&mut self, current: Orbit, seconds: f32) -> Option<Orbit> {
        let near = self.limits.zoom[0];
        // A curve that completed on the previous tick is no longer sampled.
        if self.elapsed + f32::EPSILON >= self.duration {
            return None;
        }
        self.elapsed += seconds;
        let fraction = (self.elapsed / self.duration).min(1.);
        let remaining = (1. - f64::from(fraction)).powi(3);
        let amount = 1. - remaining;
        let distance = (remaining * f64::from(self.start.distance)
            + amount * f64::from(self.end_distance)) as f32;
        let pitch = self.start.pitch + (self.end_pitch - self.start.pitch) * amount as f32;
        let distance = if self.entering {
            distance
        } else {
            // On exit the ordinary zoom velocity can only accelerate inward.
            distance.min(current.distance)
        };
        Some(Orbit {
            distance: distance.max(near),
            pitch,
            yaw: self.start.yaw,
        })
    }

    fn settled(&self, current: Orbit) -> Orbit {
        let [near, _, regular, map] = self.limits.zoom;
        let distance = if self.entering {
            map
        } else {
            current.distance.clamp(near, regular)
        };
        Orbit {
            distance,
            ..current
        }
    }
}

/// The sky projection changes the visual target but leaves the orbit centre
/// fixed. Keep both points to preserve zoom even with large world coordinates.
#[derive(Clone, Copy, Debug)]
struct SkyView {
    centre: [f32; 3],
    target: [f32; 3],
}

/// Orbit interpolation for a single main camera. The map-mode flag and event
/// dispatch belong to the caller, outside the reader's critical section.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::saved_native_reader) struct Transition {
    return_distance: Option<f32>,
    return_pitch: Option<f32>,
    curve: Option<Curve>,
    sky: Option<SkyView>,
}

impl Transition {
    fn centre(&self, view: SavedCameraView) -> [f32; 3] {
        match self.sky {
            None => view.target,
            Some(sky) => std::array::from_fn(|i| sky.centre[i] + (view.target[i] - sky.target[i])),
        }
    }

    pub(super) fn zoom(&self, view: SavedCameraView) -> f32 {
        separation(view.eye, self.centre(view))
    }

    pub(super) fn enable(
        &mut self,
        view: SavedCameraView,
        tuning: &CameraTuning,
        seconds: f32,
    ) -> bool {
        self.begin(view, tuning, seconds, None)
    }

    pub(super) fn disable(
        &mut self,
        view: SavedCameraView,
        tuning: &CameraTuning,
        distance: f32,
        pitch_degrees: f32,
        seconds: f32,
    ) -> bool {
        self.begin(view, tuning, seconds, Some((distance, pitch_degrees)))
    }

    fn begin(
        &mut self,
        view: SavedCameraView,
        tuning: &CameraTuning,
        duration: f32,
        exit: Option<(f32, f32)>,
    ) -> bool {
        let (Some(start), Some(limits)) = (
            Orbit::from_view(view, self.centre(view)),
            Limits::read(tuning),
        ) else {
            return false;
        };
        if !duration.is_finite() {
            return false;
        }
        let [near, _, regular, map] = limits.zoom;
        let (end_distance, pitch) = match exit {
            None => {
                if start.distance <= regular {
                    self.return_distance = Some(start.distance);
                }
                self.return_pitch = Some(start.pitch);
                (map, limits.angles[3].constrain(start.pitch))
            }
            Some((distance, degrees)) => {
                let distance = self.return_distance.unwrap_or(if distance == UNSET {
                    regular
                } else {
                    distance
                });
                let pitch = self.return_pitch.unwrap_or(if degrees == UNSET {
                    start.pitch
                } else {
                    degrees.to_radians()
                });
                if !distance.is_finite() || !pitch.is_finite() {
                    return false;
                }
                (distance.clamp(near, map), limits.angles[2].constrain(pitch))
            }
        };
        self.curve = Some(Curve {
            limits,
            start,
            end_distance,
            // The map controller hands its angles to the common zoom API in degrees.
            end_pitch: pitch.to_degrees().to_radians(),
            // A requested exit can cross back into the map range. The common
            // zoom limiter compares the requested distance plus two units.
            entering: end_distance + 2. > map,
            elapsed: 0.,
            duration,
        });
        true
    }

    pub(super) fn active(&self) -> bool {
        self.curve.is_some()
    }

    /// Effective mode during the pending transition, after the zoom limiter.
    pub(super) fn effective_map(&self) -> bool {
        self.curve.is_some_and(|curve| curve.entering)
    }

    /// Sample the moving orbit centre from the current frame so that object
    /// following can move independently of the zoom. The first tick after the
    /// last interpolation sample releases the transition.
    pub(super) fn advance(
        &mut self,
        view: SavedCameraView,
        seconds: f32,
    ) -> Option<SavedCameraView> {
        if !seconds.is_finite() || seconds < 0. {
            return None;
        }
        let mut curve = self.curve?;
        let centre = self.centre(view);
        let current = Orbit::from_view(view, centre)?;
        let sample = curve.sample(current, seconds);
        let orbit = sample.unwrap_or_else(|| curve.settled(current));
        let limits = curve.limits.at(orbit.distance);
        let pitch = limits.constrain(orbit.pitch);
        let sky = curve.limits.look_at_sky && pitch - limits.horizon > 0.001;
        let physical = if sky || !curve.limits.look_at_sky {
            pitch.min(limits.horizon)
        } else {
            pitch
        };
        let offset = orbit.offset(physical);
        let eye: [f32; 3] = std::array::from_fn(|i| centre[i] - offset[i]);
        // Above the horizon the eye still orbits the original centre, while
        // the sight line points at a separate, projected target.
        let target = if sky {
            let forward = orbit.offset(pitch);
            std::array::from_fn(|i| eye[i] + forward[i])
        } else {
            centre
        };
        let result = SavedCameraView { eye, target };
        let sight = separation(eye, target);
        if !sight.is_finite() || sight == 0. {
            return None;
        }
        self.sky = sky.then_some(SkyView { centre, target });
        self.curve = sample.map(|_| curve);
        Some(result)
    }
}
