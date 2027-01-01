//! Main camera orbit shared by scripted views and map mode transitions.
use super::{CameraTuning, SavedCameraView};

#[cfg(test)]
mod tests;

/// Each missing component is independent in the script ABI.
pub(super) const UNSET: f32 = -100.;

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

/// The lowest and highest slope of a view at its distance, and the slope at
/// which the eye stops and only the view goes up.
pub(super) fn pitch_limits(tuning: &CameraTuning, view: &SavedCameraView) -> Option<[f32; 3]> {
    let limits = Limits::read(tuning)?;
    let Angles { down, up, horizon } = limits.at(separation(view.eye, view.target));
    let up = if limits.look_at_sky {
        up
    } else {
        up.min(horizon)
    };
    Some([down, up, horizon])
}

pub(super) fn separation(eye: [f32; 3], point: [f32; 3]) -> f32 {
    let [x, y, z]: [f32; 3] = std::array::from_fn(|i| point[i] - eye[i]);
    (z * z + y * y + x * x).sqrt()
}

pub(super) fn orientation(view: SavedCameraView, centre: [f32; 3]) -> Option<[f32; 2]> {
    let orbit = Orbit::from_view(view, centre)?;
    Some([orbit.pitch.to_degrees(), orbit.yaw.to_degrees()])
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

    /// A half turn is not shortened. Its sign follows the caller's choice.
    fn unwrapped_yaw(self, degrees: f32) -> f32 {
        let end = degrees.to_radians();
        let delta = end - self.yaw;
        if delta > std::f32::consts::PI {
            end - std::f32::consts::TAU
        } else if delta < -std::f32::consts::PI {
            end + std::f32::consts::TAU
        } else {
            end
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Regular,
    Entering,
    Map,
    Leaving,
}

impl Mode {
    fn map(self) -> bool {
        matches!(self, Self::Map | Self::Entering)
    }
}

#[derive(Clone, Copy, Debug)]
struct Curve {
    limits: Limits,
    start: Orbit,
    end: Orbit,
    mode: Mode,
    zoom: bool,
    rotate: bool,
    source: &'static str,
    elapsed: f32,
    duration: f32,
}

impl Curve {
    fn sample(&mut self, current: Orbit, seconds: f32) -> Option<Orbit> {
        let [near, _, regular, map] = self.limits.zoom;
        // A curve that completed on the previous tick is no longer sampled.
        if self.elapsed + f32::EPSILON >= self.duration {
            return None;
        }
        self.elapsed += seconds;
        let fraction = (self.elapsed / self.duration).min(1.);
        let remaining = (1. - f64::from(fraction)).powi(3);
        let amount = 1. - remaining;
        let distance = if self.zoom {
            (remaining * f64::from(self.start.distance) + amount * f64::from(self.end.distance))
                as f32
        } else {
            current.distance
        };
        let distance = match self.mode {
            Mode::Regular => distance.min(regular),
            Mode::Map => map,
            Mode::Entering => distance,
            // Only a return from the map can use the ordinary inward velocity.
            Mode::Leaving => distance.min(current.distance),
        };
        let (pitch, yaw) = if self.rotate {
            let lerp = |from: f32, to: f32| from + (to - from) * amount as f32;
            (
                lerp(self.start.pitch, self.end.pitch),
                lerp(self.start.yaw, self.end.yaw).rem_euclid(std::f32::consts::TAU),
            )
        } else {
            (current.pitch, current.yaw)
        };
        Some(Orbit {
            distance: distance.max(near),
            pitch,
            yaw,
        })
    }

    fn settled(&self, current: Orbit) -> Orbit {
        let [near, _, regular, map] = self.limits.zoom;
        let distance = if self.mode.map() {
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
    pub(super) fn clear_sky(&mut self) {
        self.sky = None;
    }

    /// Goes on from a view that the player chose. It has the distance to the
    /// orbit centre, but above the horizon its target is not that centre.
    pub(super) fn see(&mut self, view: SavedCameraView, tuning: Option<&CameraTuning>) {
        let orbit = Orbit::from_view(view, view.target);
        self.sky = orbit
            .zip(tuning.and_then(Limits::read))
            .and_then(|(orbit, limits)| {
                let horizon = limits.at(orbit.distance).horizon;
                if !limits.look_at_sky || orbit.pitch - horizon <= 0.001 {
                    return None;
                }
                let offset = orbit.offset(horizon);
                Some(SkyView {
                    centre: std::array::from_fn(|i| view.eye[i] + offset[i]),
                    target: view.target,
                })
            });
    }

    pub(super) fn finish(&mut self) {
        if let Some(curve) = self.curve.as_mut() {
            if curve.duration > 0. {
                curve.elapsed = curve.duration - 0.001;
            }
        }
    }

    pub(super) fn centre(&self, view: SavedCameraView) -> [f32; 3] {
        match self.sky {
            None => view.target,
            Some(sky) => std::array::from_fn(|i| sky.centre[i] + (view.target[i] - sky.target[i])),
        }
    }

    pub(super) fn zoom(&self, view: SavedCameraView) -> f32 {
        separation(view.eye, self.centre(view))
    }

    pub(super) fn source(&self) -> Option<&'static str> {
        self.curve.map(|c| c.source)
    }

    /// A script may change any subset of the three components. A new
    /// request replaces the old endpoints, preserving the active channels.
    pub(super) fn lerp(
        &mut self,
        view: SavedCameraView,
        tuning: &CameraTuning,
        map: bool,
        [zoom, pitch, yaw, duration]: [f32; 4],
    ) -> bool {
        let (Some(start), Some(limits)) = (
            Orbit::from_view(view, self.centre(view)),
            Limits::read(tuning),
        ) else {
            return false;
        };
        if ![zoom, pitch, yaw, duration].into_iter().all(f32::is_finite) {
            return false;
        }
        let mut end = start;
        if zoom != UNSET {
            end.distance = zoom.clamp(limits.zoom[0], limits.zoom[3]);
        }
        if pitch != UNSET {
            end.pitch = pitch.to_radians();
        }
        if yaw != UNSET {
            end.yaw = start.unwrapped_yaw(yaw);
        }

        // Test the distance of the projected endpoint. At large world
        // coordinates the subtraction can round across the map threshold.
        let centre = self.centre(view);
        let offset = end.offset(end.pitch);
        let eye = std::array::from_fn(|i| centre[i] - offset[i]);
        let desired = separation(eye, centre) + 2. > limits.zoom[3];
        let mode = match (map, desired) {
            (false, true) => Mode::Entering,
            (true, false) => Mode::Leaving,
            _ => self
                .curve
                .map_or(if map { Mode::Map } else { Mode::Regular }, |c| c.mode),
        };
        let rotate = pitch != UNSET || yaw != UNSET || self.curve.is_some_and(|c| c.rotate);
        let zoom = zoom != UNSET || self.curve.is_some_and(|c| c.zoom);
        self.curve = Some(Curve {
            limits,
            start,
            end,
            mode,
            zoom,
            rotate,
            source: super::map::LERP,
            elapsed: 0.,
            duration,
        });
        true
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
                // World coordinates round the distance of a view at the limit.
                if start.distance <= regular + super::map::AT_LIMIT {
                    self.return_distance = Some(start.distance.min(regular));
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
            end: Orbit {
                distance: end_distance,
                // The map controller hands its angles to the common zoom API in degrees.
                pitch: pitch.to_degrees().to_radians(),
                yaw: start.yaw,
            },
            // A requested exit can cross back into the map range. The common
            // zoom limiter compares the requested distance plus two units.
            mode: if end_distance + 2. > map {
                Mode::Entering
            } else {
                Mode::Leaving
            },
            zoom: true,
            rotate: true,
            source: super::map::entry(exit.is_none()),
            elapsed: 0.,
            duration,
        });
        true
    }

    pub(super) fn cancel(&mut self) {
        self.curve = None;
    }

    pub(super) fn active(&self) -> bool {
        self.curve.is_some()
    }

    /// Whether the camera is on its way to or from the map.
    pub(super) fn changes_mode(&self) -> bool {
        self.curve
            .is_some_and(|curve| matches!(curve.mode, Mode::Entering | Mode::Leaving))
    }

    /// Effective mode during the pending transition, after the zoom limiter.
    pub(super) fn effective_map(&self) -> bool {
        self.curve.is_some_and(|curve| curve.mode.map())
    }

    /// Eye of the view the pending request leads to, without its curve.
    pub(super) fn take_end(&mut self, centre: [f32; 3]) -> Option<[f32; 3]> {
        let end = self.curve.take()?.end;
        let offset = end.offset(end.pitch);
        Some(std::array::from_fn(|i| centre[i] - offset[i]))
    }

    /// Distance and pitch in degrees at the end of the pending request.
    pub(super) fn end(&self) -> Option<[f32; 2]> {
        self.curve
            .map(|c| [c.end.distance, c.end.pitch.to_degrees()])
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
        let result = self.project(centre, orbit, curve.limits)?;
        self.curve = sample.map(|_| curve);
        Some(result)
    }

    /// `taken` tells during a travel whether the player turns and zooms now. The
    /// scripts then finish the other part. Without it any input ends the curve.
    pub(super) fn input(
        &mut self,
        view: SavedCameraView,
        tuning: &CameraTuning,
        distance: f32,
        [pitch, yaw]: [f32; 2],
        taken: Option<[bool; 2]>,
    ) -> Option<SavedCameraView> {
        let centre = self.centre(view);
        let mut orbit = Orbit::from_view(view, centre)?;
        orbit.distance = distance;
        orbit.pitch += pitch;
        orbit.yaw = (orbit.yaw + yaw).rem_euclid(std::f32::consts::TAU);
        let pose = self.project(centre, orbit, Limits::read(tuning)?)?;
        self.curve = self.curve.zip(taken).and_then(|(mut curve, taken)| {
            let [turned, zoomed] = taken;
            curve.rotate &= !turned;
            curve.zoom &= !zoomed;
            (curve.rotate || curve.zoom).then_some(curve)
        });
        Some(pose)
    }

    fn project(
        &mut self,
        centre: [f32; 3],
        orbit: Orbit,
        config: Limits,
    ) -> Option<SavedCameraView> {
        let limits = config.at(orbit.distance);
        let pitch = limits.constrain(orbit.pitch);
        let sky = config.look_at_sky && pitch - limits.horizon > 0.001;
        let physical = if sky || !config.look_at_sky {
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
        Some(result)
    }
}
