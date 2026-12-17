//! One-agent steering prediction for a single, unlinked path.
//! See docs/scriptcore/RoutePrediction.md.

use super::{segments, squared, Animation, Cursor, RoutingPath, Unsupported};
use std::array::from_fn;

#[cfg(test)]
mod tests;

type Point = [f32; 3];

const HORIZON: f32 = 1.;
const NEAR: f32 = 0.01;
const TRANSITION: u32 = 0x443F_45CE;

/// The history is persistent. The forecast itself is replaced before each
/// body update, even when the route options disable sampling it.
#[derive(Clone, Debug)]
pub(super) struct Prediction {
    bypass: bool,
    front: f32,
    scale: f32,
    radius: f32,
    aquatic: bool,
    track: bool,
    history_limit: usize,
    history: Vec<Point>,
    points: Vec<Point>,
    first: usize,
}

impl Prediction {
    pub(super) fn new(animation: &Animation, options: u64) -> Self {
        let [front, radius] = animation.prediction_dimensions().unwrap_or([0., 0.15]);
        Self::with_dimensions(front, radius, options)
    }

    pub(super) fn with_dimensions(front: f32, radius: f32, options: u64) -> Self {
        Self {
            bypass: options & (1 << 53) != 0,
            front,
            radius,
            aquatic: false,
            scale: 1.,
            track: false,
            history_limit: 10,
            history: Vec::new(),
            points: Vec::new(),
            first: usize::MAX,
        }
    }

    pub(super) fn range(&mut self, scale: f32) {
        self.scale = scale;
    }

    pub(super) fn radius(&self) -> f32 {
        self.radius
    }

    pub(super) fn active(&self) -> &[Point] {
        self.points.get(self.first..).unwrap_or_default()
    }

    pub(super) fn points(&self) -> &[Point] {
        &self.points
    }

    pub(super) fn bounds(&self) -> Option<(Point, f32)> {
        let first = *self.points.first()?;
        let mut min = first;
        let mut max = first;
        for p in &self.points[1..] {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        let center = from_fn(|i| (max[i] + min[i]) * 0.5);
        let half = from_fn(|i| (max[i] - min[i]) * 0.5);
        Some((center, squared(half).sqrt() + self.scale * self.radius))
    }

    pub(super) fn update_dimensions(&mut self, animation: &Animation) {
        if let Some([front, radius]) = animation.prediction_dimensions() {
            self.front = front;
            self.radius = radius;
        }
    }

    pub(super) fn set_species(&mut self, flags: u32) {
        let species = flags & 0xcf00;
        self.track = !matches!(species, 0 | 0x100 | 0x800..=0xb00);
        self.aquatic = matches!(species, 0xc00..=0xf00 | 0x4500 | 0x4600);
    }

    /// Read after script callbacks so that an activity change reaches
    /// the very next projection, including a retained animated controller.
    pub(super) fn clearance(&mut self, shape: oh_world::native_objects::vehicle::Clearance) {
        self.front = shape.offsets[0];
        self.radius = shape.radius;
        self.track = shape.extended;
        self.history_limit = shape.history as usize;
        let keep = if self.track { self.history_limit } else { 0 };
        let retired = self.history.len().saturating_sub(keep);
        self.history.drain(..retired);
    }

    fn remember(&mut self, center: Point) {
        if !self.track || self.history_limit == 0 {
            self.history.clear();
            return;
        }
        if self
            .history
            .last()
            .is_some_and(|&last| length(last, center) < self.radius)
        {
            return;
        }
        if self.history.len() >= self.history_limit {
            self.history.remove(0);
        }
        self.history.push(center);
    }

    fn behind(&self, mut at: Point, distance: f32) -> Point {
        let mut accumulated = 0.;
        let mut previous = at;
        for &past in self.history.iter().rev() {
            let span = length(at, past);
            if span > f32::EPSILON {
                let end = accumulated + span;
                if end > distance {
                    return advance(at, delta(at, past), (distance - accumulated) / span);
                }
                accumulated = end;
            }
            previous = at;
            at = past;
        }
        if close(previous, at, f32::EPSILON) {
            at
        } else {
            advance(at, unit(previous, at), distance - accumulated)
        }
    }

    fn push(&mut self, point: Point, active: bool) {
        if active && self.first == usize::MAX {
            self.first = self.points.len();
        }
        self.points.push(point);
    }

    pub(super) fn rebuild(
        &mut self,
        cursor: &mut Cursor,
        path: &RoutingPath,
        travelled: f32,
        reference: Point,
        center: Point,
    ) -> Result<(), Unsupported> {
        self.remember(center);
        self.points.clear();
        self.first = usize::MAX;
        let horizon = ((self.scale - 1.) * 0.5 + 1.) * HORIZON;
        let radius = self.scale * self.radius;
        let offset = self.front - travelled;
        let total = self.front + horizon - offset.max(0.);
        let mut previous = if self.front <= 0. {
            reference
        } else if offset < 0. && self.history.len() > 1 {
            self.behind(reference, self.front)
        } else {
            cursor.pose_at(path, (-offset).max(0.))?.position
        };
        let projection = cursor.distance_at(path, previous)?;
        let start = projection.max((-offset).max(0.));
        self.push(previous, close(previous, reference, NEAR));
        let stride = if self.aquatic {
            (radius * 2.) / (radius / 0.75)
        } else {
            radius * 2.
        };
        let mut left = total;
        // The controller increments its iteration counter before each pass
        // and repeats while the completed count is at most one hundred.
        for _ in 0..101 {
            let at = total - left + stride + start;
            if path.hash == TRANSITION || at >= path.length {
                let end = path.end_point().ok_or(Unsupported)?;
                let active = if path.hash == TRANSITION {
                    left - length(previous, end) <= horizon
                } else {
                    let projected = cursor.distance_at(path, previous)?;
                    f64::from(left) - (f64::from(path.length) - f64::from(projected))
                        <= f64::from(horizon)
                };
                let tolerance = if path.hash == TRANSITION {
                    f32::EPSILON
                } else {
                    NEAR
                };
                if !close(previous, end, tolerance) {
                    if active && self.first == usize::MAX {
                        self.push(reference, true);
                    }
                    self.push(end, active);
                }
                break;
            }
            let sample = cursor.pose_at(path, at)?.position;
            left -= stride;
            let next = if left > horizon && self.history.len() > 1 {
                self.behind(reference, left - horizon)
            } else {
                advance(previous, unit(previous, sample), stride)
            };
            if !close(next, previous, NEAR) {
                if left <= horizon && self.first == usize::MAX {
                    left = horizon;
                    previous = reference;
                } else {
                    previous = next;
                }
                self.push(previous, left <= horizon);
            }
            if left <= NEAR {
                break;
            }
        }
        Ok(())
    }

    /// Root motion consumes complete spans and the first enclosing endpoint.
    /// Falling off the forecast returns control to the original path.
    pub(super) fn travel(&self, mut left: f32) -> Option<(Point, Point)> {
        if self.bypass {
            return None;
        }
        for pair in self.points.get(self.first..)?.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let span = length(from, to);
            if span <= f32::EPSILON {
                continue;
            }
            left -= span;
            if left <= 0. {
                let t = (-left / span).clamp(0., 1.);
                return Some((advance(to, delta(to, from), t), unit(from, to)));
            }
        }
        None
    }

    /// Distances before the current reference do not participate in motion.
    pub(super) fn target(&self, distance: f32) -> Option<Point> {
        let active = self.points.get(self.first..)?;
        if self.bypass || active.len() < 2 {
            return None;
        }
        if distance < 0. {
            return self.points.first().copied();
        }
        let mut accumulated = 0.;
        for pair in active.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let span = length(a, b);
            if span <= f32::EPSILON {
                continue;
            }
            let end = accumulated + span;
            if end > distance {
                return Some(advance(a, delta(a, b), (distance - accumulated) / span));
            }
            accumulated = end;
        }
        // At and beyond the last point the extension uses the distance
        // accumulated by the scan, including an exact endpoint hit.
        let [.., penultimate, last] = self.points.as_slice() else {
            return None;
        };
        let mut from = *penultimate;
        if let [.., prior, _, _] = self.points.as_slice() {
            let [x, y, z] = delta(*prior, from);
            let [dx, dy, dz] = delta(from, *last);
            if z * dz + y * dy + x * dx < 0.
                && self.radius * 0.5 > length(from, *last)
                && !close(*prior, *last, f32::EPSILON)
            {
                from = *prior;
            }
        }
        if close(from, *last, f32::EPSILON) {
            Some(*last)
        } else {
            Some(advance(*last, unit(from, *last), accumulated))
        }
    }
}

fn close(a: Point, b: Point, tolerance: f32) -> bool {
    delta(a, b).into_iter().all(|v| v.abs() <= tolerance)
}

fn delta(from: Point, to: Point) -> Point {
    from_fn(|i| to[i] - from[i])
}

fn length(from: Point, to: Point) -> f32 {
    squared(delta(from, to)).sqrt()
}

fn unit(from: Point, to: Point) -> Point {
    let [x, y, z] = delta(from, to);
    let ([x, y, z, _], _) = segments::normalize([x, y, z, 0.]);
    [x, y, z]
}

fn advance(at: Point, direction: Point, amount: f32) -> Point {
    from_fn(|i| at[i] + direction[i] * amount)
}
