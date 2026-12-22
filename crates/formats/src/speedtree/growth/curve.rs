//! Curves of a branch level, prepared for many reads.

use super::{ratio, Random};
use crate::speedtree::recipe::{ControlPoint, Curve, Level};

/// Heights that a curve is reduced to.
const SAMPLES: usize = 500;

/// Curves of one level that take part in the shape.
pub(super) struct Curves {
    pub(super) disturbance: Sampled,
    pub(super) gravity: Sampled,
    pub(super) flexibility: Sampled,
    pub(super) flexibility_profile: Sampled,
    pub(super) length: Sampled,
    pub(super) radius: Sampled,
    pub(super) radius_profile: Sampled,
    pub(super) start_angle: Sampled,
    pub(super) gravity_profile: Sampled,
    pub(super) twist: Sampled,
    pub(super) sides_profile: Sampled,
    pub(super) bumps: Sampled,
    pub(super) density: Sampled,
}

impl Curves {
    pub(super) fn new(level: &Level) -> Self {
        Self {
            disturbance: Sampled::new(&level.disturbance),
            gravity: Sampled::new(&level.gravity),
            flexibility: Sampled::new(&level.flexibility),
            flexibility_profile: Sampled::new(&level.flexibility_profile),
            length: Sampled::new(&level.length),
            radius: Sampled::new(&level.radius),
            radius_profile: Sampled::new(&level.radius_profile),
            start_angle: Sampled::new(&level.start_angle),
            gravity_profile: Sampled::new(&level.gravity_profile),
            twist: Sampled::new(&level.twist.1),
            sides_profile: Sampled::new(&level.sides_profile),
            bumps: Sampled::new(&level.bumps.profile),
            density: Sampled::new(&level.density),
        }
    }
}

/// Curve as evenly spaced heights.
pub(super) struct Sampled {
    pub(super) range: [f32; 2],
    variance: f32,
    heights: Vec<f32>,
}

impl Sampled {
    pub(super) fn new(curve: &Curve) -> Self {
        Self {
            range: curve.range,
            variance: curve.variance,
            heights: heights(&curve.points),
        }
    }

    fn height(&self, at: f32) -> f32 {
        const LAST: f32 = (SAMPLES - 1) as f32;
        let at = at.clamp(0., 1.);
        let index = (at * LAST) as usize;
        let from = self.heights[index];
        match self.heights.get(index + 1) {
            Some(to) => from + (to - from) * ((at - index as f32 * LAST.recip()) * LAST),
            None => from,
        }
    }

    fn scale(&self, height: f32) -> f32 {
        (self.range[1] - self.range[0]) * height + self.range[0]
    }

    pub(super) fn at(&self, at: f32) -> f32 {
        self.scale(self.height(at))
    }

    /// Value with a random deviation.
    pub(super) fn varied(&self, at: f32, random: &mut Random) -> f32 {
        self.varied_part(at, 1., random)
    }

    /// The same value times `whole`. Only the product is rounded.
    pub(super) fn varied_part(&self, at: f32, whole: f32, random: &mut Random) -> f32 {
        let deviation = random.between_exact(-self.variance, self.variance);
        ((f64::from(self.at(at)) + deviation) * f64::from(whole)) as f32
    }

    /// Value with a random deviation that follows the curve.
    pub(super) fn scaled(&self, at: f32, random: &mut Random) -> f32 {
        let height = self.height(at);
        self.scale(height) + random.between(-self.variance, self.variance) * height
    }

    /// Random number whose limit follows the curve.
    pub(super) fn disturbed(&self, at: f32, random: &mut Random) -> f32 {
        let index = (at.clamp(0., 1.) * (SAMPLES - 1) as f32 + 0.5) as usize;
        let limit = self.variance * self.heights[index];
        random.between(-limit, limit)
    }
}

/// Reduces a spline to evenly spaced heights.
fn heights(points: &[ControlPoint]) -> Vec<f32> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return vec![0.; SAMPLES];
    };
    let step = (points.len() - 1) as f32 / (SAMPLES - 1) as f32;
    let mut line = Vec::with_capacity(SAMPLES);
    let mut part = 0.;
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let (out, back) = (handle(from), handle(to));
        let corners = [
            from.at,
            [from.at[0] + out[0], from.at[1] + out[1]],
            [to.at[0] - back[0], to.at[1] - back[1]],
            to.at,
        ];
        while part < 1. && line.len() < SAMPLES {
            line.push(bezier(corners, part));
            part += step;
        }
        part -= 1.;
    }
    line.resize(SAMPLES, last.at);

    let mut heights = Vec::with_capacity(SAMPLES);
    heights.push(first.at[1]);
    let mut from = 0;
    for index in 1..SAMPLES - 1 {
        let x = index as f32 / SAMPLES as f32;
        let found = (from..SAMPLES - 1).find(|&at| line[at][0] <= x && x < line[at + 1][0]);
        from = found.unwrap_or(from);
        let at = found.unwrap_or(SAMPLES - 2);
        let ([x0, y0], [x1, y1]) = (line[at], line[at + 1]);
        heights.push(y0 + (y1 - y0) * ratio(x - x0, x1 - x0, 0.));
    }
    heights.push(last.at[1]);
    heights
}

/// Offset from a control point to its handle.
fn handle(point: ControlPoint) -> [f32; 2] {
    let [x, y] = point.tangent;
    let per_length = ratio(1., (x * x + y * y).sqrt(), 0.);
    [x, y].map(|side| side * per_length * point.reach)
}

/// Repeated interpolation keeps a flat curve exactly flat. Some rules compare a
/// value with 1, so a rounded one would change the plant.
fn bezier([a, b, c, d]: [[f32; 2]; 4], at: f32) -> [f32; 2] {
    let mix = |from: [f32; 2], to: [f32; 2]| {
        [
            from[0] + (to[0] - from[0]) * at,
            from[1] + (to[1] - from[1]) * at,
        ]
    };
    let (ab, bc, cd) = (mix(a, b), mix(b, c), mix(c, d));
    mix(mix(ab, bc), mix(bc, cd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(ends: [f32; 2], tangent: [f32; 2]) -> Sampled {
        let point = |x: usize| ControlPoint {
            at: [x as f32, ends[x]],
            tangent,
            reach: 0.1,
        };
        Sampled::new(&Curve {
            range: [10., 30.],
            variance: 0.,
            points: vec![point(0), point(1)],
        })
    }

    #[test]
    fn a_flat_curve_stays_exactly_flat() {
        let flat = curve([1., 1.], [1., 0.]);
        assert!(flat.heights.iter().all(|height| *height == 1.));
        assert_eq!(flat.at(0.3), 30.);
    }

    #[test]
    fn a_straight_curve_covers_its_range() {
        let straight = curve([0., 1.], [1., 1.]);
        assert_eq!((straight.at(0.), straight.at(1.)), (10., 30.));
        assert!((straight.at(0.5) - 20.).abs() < 0.05);
        assert_eq!(straight.at(7.), 30.);
    }
}
