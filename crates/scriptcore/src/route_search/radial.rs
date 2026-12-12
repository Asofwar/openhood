//! Candidate generation of a radial range destination (`0x75BE60`).
//!
//! The destination emits rings of points between its minimum and maximum
//! radius (`0x75B610`) and, when the start already lies inside its range,
//! the start itself as a zero-length candidate (`0x75AFA0`). Every world
//! query goes through [`RadialWorld`] and every candidate through the
//! caller's candidate test (`0x759B20`, see `candidate`); the arithmetic
//! below follows the native operation order, with x87 chains evaluated in
//! `f64`.
//!
//! APPROXIMATE: x87 chains assume the 53-bit precision control MSVC sets;
//! `fsin`/`fcos` and the CRT `atan2`/`acos` are taken from Rust `f64`
//! functions, which agree with them after rounding to `f32` except in rare
//! last-bit cases; normalizations start from an exact reciprocal square root
//! instead of the `rsqrtps` estimate (see [`normalize`]).

use crate::route_plan::Unsupported;

use super::{
    candidate::CandidateCheck,
    options::{primary, secondary, RouteOptions},
    point::RoutePoint,
    scoring::{NativeRandom, RadialScore, RadialScoreInput, TWO_PI},
};

/// `0x100412C`, the angle and radius equality tolerance.
const ANGLE_EPSILON: f32 = 1.525_878_9e-5;
/// `0x1010960`, the range tolerance of the zero-length candidate.
const RANGE_EPSILON: f32 = 0.001;
/// `0x10F5B10`, the weight factor of the zero-length candidate.
const DEGENERATE_WEIGHT: f32 = 100.0;
/// `0xFC13C0`, `1 / 2π`.
const INVERSE_TWO_PI: f32 = 0.159_154_94;
/// `0x1004134`.
const PI: f32 = std::f32::consts::PI;

/// A radial range destination as the native object holds it (`+0x2C..+0x70`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RadialDestination {
    /// `+0x2C`: destination weight.
    pub(crate) weight: f32,
    /// `+0x0C..+0x28`: score function weights.
    pub(crate) score_weights: [f32; 7],
    /// `+0x30`.
    pub(crate) cone_vector: [f32; 4],
    /// `+0x40`.
    pub(crate) center: [f32; 4],
    /// `+0x50`: object the center and cone are relative to, or zero.
    pub(crate) target: u64,
    /// `+0x58`: `0` none, `1` face the center, `2` face away.
    pub(crate) facing: u32,
    /// `+0x5C`.
    pub(crate) cone_angle: f32,
    /// `+0x60`.
    pub(crate) min_radius: f32,
    /// `+0x64`.
    pub(crate) max_radius: f32,
    /// `+0x68`, negative for none.
    pub(crate) preferred_radius: f32,
    /// `+0x6C`.
    pub(crate) spacing: f32,
}

/// Lot-local level probe of one ring point (`0xADD7A0`, `0xB015B0`, `0xB01060`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LotProbe {
    /// The level `0xADD7A0` derives for the point.
    pub(crate) level: i32,
    /// `0xB015B0`: the point's tile lies on the lot grid within its levels.
    pub(crate) on_grid: bool,
    /// `0xB01060(.., 1)`: the tile one level up exists.
    pub(crate) level_above: bool,
    /// The lot's `+0x408 == 1 && +0x40C == 0x50` kind.
    pub(crate) special_kind: bool,
}

/// World queries the radial generator makes.
pub(crate) trait RadialWorld {
    /// `0x935770(0x11E9158)`, `0x958EE0`: rotation quaternion (`x, y, z, w`)
    /// and position of an object, `None` without the transform component.
    fn object_transform(&self, object: u64) -> Option<([f32; 4], [f32; 4])>;
    /// `0x939560`: whether the object exists.
    fn object_exists(&self, object: u64) -> bool;
    /// `0x74BF10`: level of an existing object.
    fn object_level(&self, object: u64) -> i32;
    /// `0x74BE50`: level of a world point.
    fn point_level(&self, position: [f32; 4]) -> i32;
    /// `0xC68990`: the lot whose grid contains the point, as an opaque key.
    fn lot_at(&self, x: f32, z: f32) -> Option<u64>;
    /// Level probe of a point on a lot.
    fn lot_probe(&self, lot: u64, position: [f32; 4]) -> LotProbe;
    /// `0x829470`: routing surface height; zero without a routing host.
    fn routing_height(&self, x: f32, z: f32, level: i32, flag_a: bool, flag_b: bool) -> f32;
    /// `0xC61670`: the world water height, `-100` without water.
    fn water_height(&self) -> f32;
}

/// The candidate test `0x759B20` as the generator calls it: the reference
/// point (the destination center with the destination level and weight
/// one) and the candidate.
pub(crate) type CandidateTest<'a> =
    dyn FnMut(&RoutePoint, &RoutePoint) -> Result<CandidateCheck, Unsupported> + 'a;

/// Candidates of one destination.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Candidates {
    pub(crate) accepted: Vec<RoutePoint>,
    pub(crate) rejected: Vec<RoutePoint>,
}

/// Rotation of `vector` by the unit quaternion `q` in the lane order of
/// `0x75BE60`: `v + 2 q×(q×v + w v)`.
fn rotate(q: [f32; 4], v: [f32; 4]) -> [f32; 4] {
    let cross = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        // `a.zxyx * b.yzxx - a.yzxx * b.zxyx`, as the shuffles 0x12 and 9 pair them.
        let a12 = [a[2], a[0], a[1], a[0]];
        let a9 = [a[1], a[2], a[0], a[0]];
        let b12 = [b[2], b[0], b[1], b[0]];
        let b9 = [b[1], b[2], b[0], b[0]];
        std::array::from_fn(|lane| a12[lane] * b9[lane] - a9[lane] * b12[lane])
    };
    let first = cross(v, q);
    let t: [f32; 4] = std::array::from_fn(|lane| first[lane] + q[3] * v[lane]);
    let second = cross(t, q);
    std::array::from_fn(|lane| second[lane] * 2.0 + v[lane])
}

/// Horizontal vector normalized the way the generator does it: two Newton
/// steps from the reciprocal square root estimate.
///
/// APPROXIMATE: `rsqrtps` is a hardware estimate whose low bits differ
/// between CPUs, so TS3W itself is CPU-dependent in the last bit here.
/// OpenHood starts from the correctly rounded reciprocal square root.
fn normalize(vector: [f32; 4]) -> [f32; 4] {
    let length_squared = vector[2] * vector[2] + vector[1] * vector[1] + vector[0] * vector[0];
    let mut estimate = 1.0 / length_squared.sqrt();
    for _ in 0..2 {
        estimate = (1.0 - estimate * estimate * length_squared) * (estimate * 0.5) + estimate;
    }
    vector.map(|lane| estimate * lane)
}

fn horizontal(vector: [f32; 4]) -> [f32; 4] {
    [vector[0], 0.0, vector[2], vector[3]]
}

fn squared_length(vector: [f32; 4]) -> f32 {
    vector[2] * vector[2] + vector[1] * vector[1] + vector[0] * vector[0]
}

fn sub(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|lane| a[lane] - b[lane])
}

/// `fistp` with truncation of an x87 value, as `u32`.
fn truncate(value: f64) -> u32 {
    value.trunc() as i64 as u32
}

/// `fild` of a 32-bit count with the unsigned correction.
fn unsigned(value: u32) -> f64 {
    f64::from(value)
}

struct Generator<'a, 'b, W: RadialWorld> {
    destination: &'a RadialDestination,
    check: &'a mut CandidateTest<'b>,
    options: RouteOptions,
    world: &'a W,
    random: &'a mut NativeRandom,
    score: RadialScore,
    positive_weights: u32,
    out: Candidates,
}

/// `0x75BE60`: candidates of a radial range destination for `start`.
pub(crate) fn generate<W: RadialWorld>(
    destination: &RadialDestination,
    options: RouteOptions,
    start: &RoutePoint,
    world: &W,
    random: &mut NativeRandom,
    check: &mut CandidateTest<'_>,
) -> Result<Candidates, Unsupported> {
    let mut center = destination.center;
    let mut cone = destination.cone_vector;
    // A missing object falls back to the level under the stored center; an
    // object without a transform keeps the center unrotated.
    let level = if destination.target != 0 && world.object_exists(destination.target) {
        if let Some((rotation, position)) = world.object_transform(destination.target) {
            let rotated = rotate(rotation, center);
            center = std::array::from_fn(|lane| rotated[lane] + position[lane]);
            cone = rotate(rotation, cone);
        }
        world.object_level(destination.target)
    } else {
        world.point_level(destination.center)
    };
    let (score, positive_weights) = RadialScore::prepare(
        start.xyz(),
        &RadialScoreInput {
            center: [center[0], center[1], center[2]],
            min_radius: destination.min_radius,
            max_radius: destination.max_radius,
            preferred_radius: destination.preferred_radius,
            weights: destination.score_weights,
        },
    );
    let mut generator = Generator {
        destination,
        check,
        options,
        world,
        random,
        score,
        positive_weights,
        out: Candidates::default(),
    };
    if (start.position[1] - center[1]).abs() < 1.0 {
        generator.degenerate(start, center, cone, level)?;
    }

    let min_radius = destination.min_radius;
    let target_radius = if destination.preferred_radius >= 0.0 {
        destination.preferred_radius
    } else {
        min_radius
    };
    let mut rings = 1_u32;
    let mut step = 0.0_f32;
    if destination.max_radius > min_radius {
        let range = f64::from(destination.max_radius) - f64::from(min_radius);
        let count = truncate(range / f64::from(destination.spacing) + 0.5);
        rings = if count > 2 { count } else { 2 };
        step = (range / unsigned(rings)) as f32;
    }
    let start_angle = (f64::from(cone[2]).atan2(f64::from(cone[0]))
        - f64::from(destination.cone_angle) * 0.5) as f32;
    let end_angle = destination.cone_angle + start_angle;
    let mut hit_target = false;
    for ring in 0..=rings {
        let radius = (unsigned(ring) * f64::from(step) + f64::from(min_radius)) as f32;
        if (target_radius - radius).abs() < ANGLE_EPSILON {
            hit_target = true;
        }
        generator.ring(center, radius, level, start_angle, end_angle)?;
    }
    if !hit_target {
        generator.ring(center, target_radius, level, start_angle, end_angle)?;
    }
    Ok(generator.out)
}

impl<W: RadialWorld> Generator<'_, '_, W> {
    /// `0x75B610`: the points of one ring arc.
    fn ring(
        &mut self,
        center: [f32; 4],
        radius: f32,
        level: i32,
        start: f32,
        end: f32,
    ) -> Result<(), Unsupported> {
        let destination = self.destination;
        let arc = f64::from(end) - f64::from(start);
        let count = truncate(
            f64::from(INVERSE_TWO_PI) * arc * f64::from(radius) * f64::from(TWO_PI)
                / f64::from(destination.spacing)
                + 0.5,
        );
        let points = if count > 1 { count } else { 1 };
        let step = if points > 1 {
            (arc / unsigned(points - 1)) as f32
        } else {
            0.0
        };
        for index in 0..points {
            let angle = unsigned(index) * f64::from(step) + f64::from(start);
            let (sin, cos) = (angle.sin() as f32, angle.cos() as f32);
            let offset = [cos + sin * 0.0, 0.0 * cos + 0.0 * sin, cos * 0.0 + sin, 0.0];
            let mut position: [f32; 4] =
                std::array::from_fn(|lane| offset[lane] * radius + center[lane]);
            let (height, point_level) = self.resolve_height(position, center, level);
            position[1] = height;
            let facing = self.facing(position, center);
            let candidate = RoutePoint {
                position,
                facing,
                weight: 1.0,
                level: point_level,
                ..RoutePoint::default()
            };
            self.finish(candidate, center, level, false)?;
        }
        Ok(())
    }

    /// Height and level of a ring point (`0x75B8A4`..`0x75BBC6`).
    fn resolve_height(&self, position: [f32; 4], center: [f32; 4], level: i32) -> (f32, i32) {
        let world = self.world;
        let [x, _, z, _] = position;
        if let Some(lot) = world.lot_at(x, z) {
            let probe = world.lot_probe(lot, position);
            let mut point_level = probe.level;
            let below = point_level < 0 && probe.on_grid;
            if point_level < 0 && !below && !probe.level_above {
                point_level = 0;
            }
            let flag = !(probe.special_kind && point_level == 0) && !(below && !probe.level_above);
            return (
                world.routing_height(x, z, point_level, true, flag),
                point_level,
            );
        }
        let _ = level;
        let deep_water = self
            .options
            .secondary(secondary::DESTINATION_MUST_BE_IN_DEEP_WATER);
        let mut height = world.routing_height(x, z, 0, !deep_water, true);
        if !deep_water
            && height > center[1] + 3.0
            && center[1] > (f64::from(world.water_height()) - 1.0) as f32
        {
            height = world.routing_height(x, z, 0, false, true);
        }
        (height, 0)
    }

    /// Facing preference of a candidate (`0x75BBCB`).
    fn facing(&self, position: [f32; 4], center: [f32; 4]) -> [f32; 4] {
        let direction = match self.destination.facing {
            1 => horizontal(sub(center, position)),
            2 => horizontal(sub(position, center)),
            _ => return [0.0; 4],
        };
        if squared_length(direction) > 0.0 {
            normalize(direction)
        } else {
            [0.0; 4]
        }
    }

    /// The shared tail: candidate test, weight and list (`0x75BD53`).
    fn finish(
        &mut self,
        mut candidate: RoutePoint,
        center: [f32; 4],
        level: i32,
        degenerate: bool,
    ) -> Result<(), Unsupported> {
        let reference = RoutePoint {
            position: center,
            weight: 1.0,
            level,
            ..RoutePoint::default()
        };
        let check = (self.check)(&reference, &candidate)?;
        if check.rejected {
            self.out.rejected.push(candidate);
            return Ok(());
        }
        let weight = self.destination.weight;
        candidate.weight = if degenerate {
            candidate.weight * check.score
        } else if self.positive_weights > 0 {
            let value = self.score.evaluate(candidate.xyz(), self.random);
            (value * f64::from(weight) * f64::from(check.score)) as f32
        } else {
            weight * check.score
        };
        self.out.accepted.push(candidate);
        Ok(())
    }

    /// `0x75AFA0`: the start itself when it already satisfies the range and cone.
    fn degenerate(
        &mut self,
        start: &RoutePoint,
        center: [f32; 4],
        cone: [f32; 4],
        level: i32,
    ) -> Result<(), Unsupported> {
        let destination = self.destination;
        if self
            .options
            .primary(primary::DO_NOT_EMIT_DEGENERATE_ROUTES_FOR_RADIAL_RANGE_GOALS)
            || start.level != level
        {
            return Ok(());
        }
        let toward = horizontal(sub(center, start.position));
        let away = horizontal(sub(start.position, center));
        let distance = squared_length(toward).sqrt();
        let lower = destination.min_radius - RANGE_EPSILON;
        if distance < if lower > 0.0 { lower } else { 0.0 } {
            return Ok(());
        }
        let outer = if destination.min_radius > destination.max_radius {
            destination.min_radius
        } else {
            destination.max_radius
        };
        if outer + RANGE_EPSILON < distance {
            return Ok(());
        }
        let mut directions = None;
        if distance > 0.0 {
            let toward = normalize(toward);
            let away = normalize(away);
            directions = Some((toward, away));
            let cone = horizontal(cone);
            if destination.cone_angle < TWO_PI && squared_length(cone) > 0.0 {
                let axis = normalize(normalize(cone));
                let side = normalize(away);
                if !within_cone(axis, side, destination.cone_angle) {
                    return Ok(());
                }
            }
        }
        let facing = match (directions, destination.facing) {
            (Some((toward, _)), 1) => toward,
            (Some((_, away)), 2) => away,
            _ => [0.0; 4],
        };
        let candidate = RoutePoint {
            position: start.position,
            facing,
            weight: destination.weight * DEGENERATE_WEIGHT,
            level: start.level,
            slot_hash: start.slot_hash,
            tag: start.tag,
            reason: start.reason,
        };
        self.finish(candidate, center, level, true)
    }
}

/// The cone test of `0x75B222`..`0x75B485`.
fn within_cone(axis: [f32; 4], side: [f32; 4], cone_angle: f32) -> bool {
    let dot = axis[2] * side[2] + axis[1] * side[1] + axis[0] * side[0];
    // `maxps`/`minps`: a NaN product becomes -1, which `clamp` would not do.
    #[allow(clippy::manual_clamp)]
    let cosine = dot.max(-1.0).min(1.0);
    let mut angle = f64::from(cosine).acos() as f32;
    // y of `axis × side`; a negative turn measures the angle the other way.
    let turn = axis[2] * side[0] - axis[0] * side[2];
    if 0.0 > turn {
        angle = TWO_PI - angle;
    }
    // `fst` keeps an `f32` copy of the turns, `floor` gets the full value;
    // the half-turn test reads the unrounded difference.
    let turns = f64::from(angle) * f64::from(INVERSE_TWO_PI);
    let difference = f64::from(turns as f32) - turns.floor();
    let mut fraction = difference as f32;
    if difference > 0.5 {
        fraction -= 1.0;
    }
    let mut wrapped = fraction * TWO_PI;
    if wrapped > PI {
        wrapped -= TWO_PI;
    }
    if -PI > wrapped {
        wrapped += TWO_PI;
    }
    cone_angle * 0.5 >= wrapped.abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat world without lots: height 5, no objects.
    struct Flat {
        reject_beyond: Option<f32>,
    }

    impl RadialWorld for Flat {
        fn object_transform(&self, _: u64) -> Option<([f32; 4], [f32; 4])> {
            None
        }
        fn object_exists(&self, _: u64) -> bool {
            false
        }
        fn object_level(&self, _: u64) -> i32 {
            0
        }
        fn point_level(&self, _: [f32; 4]) -> i32 {
            0
        }
        fn lot_at(&self, _: f32, _: f32) -> Option<u64> {
            None
        }
        fn lot_probe(&self, _: u64, _: [f32; 4]) -> LotProbe {
            LotProbe::default()
        }
        fn routing_height(&self, _: f32, _: f32, _: i32, _: bool, _: bool) -> f32 {
            5.0
        }
        fn water_height(&self) -> f32 {
            -100.0
        }
    }

    fn circle(min_radius: f32, max_radius: f32, spacing: f32) -> RadialDestination {
        RadialDestination {
            weight: 1.0,
            score_weights: [0.0; 7],
            cone_vector: [0.0, 0.0, 1.0, 0.0],
            center: [100.0, 5.0, 200.0, 0.0],
            target: 0,
            facing: 0,
            cone_angle: TWO_PI,
            min_radius,
            max_radius,
            preferred_radius: -1.0,
            spacing,
        }
    }

    fn run(destination: &RadialDestination, start: [f32; 3], world: &Flat) -> Candidates {
        let mut check = |reference: &RoutePoint, candidate: &RoutePoint| {
            // The reference is the center with the destination level.
            assert_eq!(reference.position, destination.center);
            assert_eq!((reference.weight, reference.level), (1.0, 0));
            Ok(CandidateCheck {
                rejected: world
                    .reject_beyond
                    .is_some_and(|limit| candidate.position[0] > limit),
                score: 1.0,
            })
        };
        generate(
            destination,
            RouteOptions::default(),
            &RoutePoint::at(start, 0),
            world,
            &mut NativeRandom::new(1),
            &mut check,
        )
        .unwrap()
    }

    #[test]
    fn rings_cover_the_range_and_repeat_the_closing_point() {
        // Range 1..3 at spacing 0.5: four steps of 0.5 m, five rings.
        let destination = circle(1.0, 3.0, 0.5);
        let out = run(
            &destination,
            [0.0, 50.0, 0.0],
            &Flat {
                reject_beyond: None,
            },
        );
        let radii: Vec<f32> = out
            .accepted
            .iter()
            .map(|point| {
                ((point.position[0] - 100.0).hypot(point.position[2] - 200.0) * 100.0).round()
                    / 100.0
            })
            .collect();
        let mut rings = radii.clone();
        rings.dedup();
        assert_eq!(rings, [1.0, 1.5, 2.0, 2.5, 3.0]);
        // A full circle of radius 1 at 0.5 m spacing has round(2π/0.5) = 13
        // points from the start angle through the closing angle.
        assert_eq!(radii.iter().filter(|&&r| r == 1.0).count(), 13);
        let first = out.accepted[0].position;
        let last = out.accepted[12].position;
        assert!((first[0] - last[0]).abs() < 1e-4 && (first[2] - last[2]).abs() < 1e-4);
        // The cone vector (0, 0, 1) starts the arc at atan2(1, 0) - π = -π/2.
        assert!((first[0] - 100.0).abs() < 1e-4 && (first[2] - 199.0).abs() < 1e-4);
        assert!(out.accepted.iter().all(|point| point.position[1] == 5.0));
        assert!(out.rejected.is_empty());
    }

    #[test]
    fn a_collapsed_range_repeats_the_minimum_ring() {
        // max < min: one step of zero, so rings 0 and 1 both sit at min.
        let destination = circle(2.0, -1.0, 0.75);
        let out = run(
            &destination,
            [0.0, 50.0, 0.0],
            &Flat {
                reject_beyond: None,
            },
        );
        // round(2π · 2 / 0.75) = 17 points per ring.
        assert_eq!(out.accepted.len(), 34);
        assert_eq!(out.accepted[..17], out.accepted[17..]);
    }

    #[test]
    fn a_zero_radius_ring_is_the_center() {
        let destination = circle(0.0, 1.6, 1.6);
        let out = run(
            &destination,
            [0.0, 50.0, 0.0],
            &Flat {
                reject_beyond: None,
            },
        );
        // Two steps (the minimum ring count): radii 0, 0.8 and 1.6.
        assert_eq!(out.accepted[0].position[0], 100.0);
        assert_eq!(out.accepted[0].position[2], 200.0);
        // round(2π · r / 1.6): 1 point at the center, 3 at 0.8, 6 at 1.6.
        assert_eq!(out.accepted.len(), 1 + 3 + 6);
    }

    #[test]
    fn the_start_inside_the_range_is_a_heavy_candidate() {
        let destination = circle(1.0, 3.0, 0.5);
        let out = run(
            &destination,
            [102.0, 5.0, 200.0],
            &Flat {
                reject_beyond: None,
            },
        );
        let first = out.accepted[0];
        assert_eq!(first.position, [102.0, 5.0, 200.0, 0.0]);
        assert_eq!(first.weight, 100.0);
        let options = RouteOptions {
            primary: primary::DO_NOT_EMIT_DEGENERATE_ROUTES_FOR_RADIAL_RANGE_GOALS,
            secondary: 0,
        };
        let out = generate(
            &destination,
            options,
            &RoutePoint::at([102.0, 5.0, 200.0], 0),
            &Flat {
                reject_beyond: None,
            },
            &mut NativeRandom::new(1),
            &mut |_, _| {
                Ok(CandidateCheck {
                    rejected: false,
                    score: 1.0,
                })
            },
        )
        .unwrap();
        assert!(out.accepted.iter().all(|point| point.weight == 1.0));
    }

    #[test]
    fn cones_limit_the_arc_and_the_zero_length_candidate() {
        let mut destination = circle(2.0, 2.0, 0.5);
        destination.cone_angle = std::f32::consts::FRAC_PI_2;
        destination.cone_vector = [1.0, 0.0, 0.0, 0.0];
        destination.facing = 1;
        let world = Flat {
            reject_beyond: None,
        };
        let out = run(&destination, [0.0, 50.0, 0.0], &world);
        // An arc of π/2 at radius 2: round(π / 0.5) = 6 points, all on the +x side.
        assert_eq!(out.accepted.len(), 12);
        assert!(out.accepted.iter().all(|point| point.position[0] > 101.0));
        // Facing the center from (102, 200) is −x.
        let middle = out
            .accepted
            .iter()
            .find(|point| (point.position[2] - 200.0).abs() < 0.35)
            .unwrap();
        assert!(middle.facing[0] < -0.98 && middle.facing[1] == 0.0);
        // The start on the +x side lies inside the cone, on −x it does not.
        let inside = run(&destination, [102.0, 5.0, 200.0], &world);
        assert_eq!(inside.accepted[0].weight, 100.0);
        let outside = run(&destination, [98.0, 5.0, 200.0], &world);
        assert!(outside.accepted.iter().all(|point| point.weight == 1.0));
    }

    #[test]
    fn rejected_candidates_are_kept_apart() {
        let destination = circle(1.0, 1.0, 0.5);
        let out = run(
            &destination,
            [0.0, 50.0, 0.0],
            &Flat {
                reject_beyond: Some(100.0),
            },
        );
        assert!(!out.accepted.is_empty() && !out.rejected.is_empty());
        assert!(out.rejected.iter().all(|point| point.position[0] > 100.0));
    }

    #[test]
    fn rotation_matches_the_quaternion_formula() {
        // 90 degrees about +y maps +x to −z.
        let half = std::f32::consts::FRAC_PI_4;
        let q = [0.0, half.sin(), 0.0, half.cos()];
        let rotated = rotate(q, [1.0, 0.0, 0.0, 0.0]);
        assert!(rotated[0].abs() < 1e-6 && (rotated[2] + 1.0).abs() < 1e-6);
    }
}
