//! Score radial destinations and supply random values for the seventh score
//! function.

/// Number of score function weights a destination carries (`Destination+0x0C..+0x28`).
pub(crate) const SCORE_FUNCTIONS: usize = 7;

/// One complete turn in radians.
pub(crate) const TWO_PI: f32 = 6.283_185_5;

/// Squared 3D distance in the lane order of the native dot product
/// (`z + y`, then `+ x`).
pub(crate) fn distance_squared(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let sq = [d[0] * d[0], d[1] * d[1], d[2] * d[2]];
    sq[2] + sq[1] + sq[0]
}

/// The branch-free select the score functions use: `if_negative` when the
/// sign bit of `test` is set (including `-0.0`), otherwise `otherwise`.
fn select(test: f32, if_negative: f32, otherwise: f32) -> f32 {
    if test.to_bits() >> 31 != 0 {
        if_negative
    } else {
        otherwise
    }
}

/// Apply `clamp(value, 0, 1)` for distance and radius scores.
fn unit_clamp(value: f32) -> f32 {
    let low = select(-0.0 - value, value, 0.0);
    select(1.0 - low, 1.0, low)
}

/// Shared distance parameters for the `near` and `far` scores.
#[derive(Clone, Copy, Debug)]
struct Falloff {
    center: [f32; 3],
    radius_squared: f32,
}

impl Falloff {
    /// Score one at the center, falling to zero at the radius.
    fn near(&self, point: [f32; 3]) -> f64 {
        let squared = distance_squared(point, self.center);
        if 0.0 >= self.radius_squared {
            return f64::from(squared);
        }
        1.0 - f64::from(unit_clamp(squared / self.radius_squared))
    }

    /// Complement the proximity score with `1 - near`.
    fn far(&self, point: [f32; 3]) -> f64 {
        1.0 - self.near(point)
    }
}

/// Inner and outer falloff around the preferred radius.
#[derive(Clone, Copy, Debug)]
struct Band {
    center: [f32; 3],
    preferred_squared: f32,
    inner_span: f32,
    outer_span: f32,
}

impl Band {
    fn new(center: [f32; 3], preferred: f32, min_radius: f32, max_radius: f32) -> Self {
        let preferred_squared = preferred * preferred;
        let outer_squared = max_radius * max_radius;
        let inner_squared = min_radius * min_radius;
        let capped = select(
            preferred_squared - outer_squared,
            preferred_squared,
            outer_squared,
        );
        let preferred_squared = select(capped - inner_squared, inner_squared, capped);
        Self {
            center,
            preferred_squared,
            inner_span: preferred_squared - inner_squared,
            outer_span: outer_squared - preferred_squared,
        }
    }

    fn score(&self, point: [f32; 3]) -> f64 {
        let squared = distance_squared(point, self.center);
        if squared == self.preferred_squared {
            return 1.0;
        }
        let difference = squared - self.preferred_squared;
        let span = if 0.0 > difference {
            self.inner_span
        } else {
            self.outer_span
        };
        f64::from(unit_clamp(1.0 - difference.abs() / span))
    }
}

/// The radial destination fields the score functions read.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RadialScoreInput {
    pub(crate) center: [f32; 3],
    pub(crate) min_radius: f32,
    pub(crate) max_radius: f32,
    pub(crate) preferred_radius: f32,
    pub(crate) weights: [f32; SCORE_FUNCTIONS],
}

/// Scoring state prepared once before a radial destination emits candidates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RadialScore {
    weights: [f32; SCORE_FUNCTIONS],
    min_radius: f32,
    max_radius: f32,
    near_start: Falloff,
    near_center: Falloff,
    band: Band,
}

impl RadialScore {
    /// Derive the scoring functions from the start and destination and count
    /// positive weights.
    pub(crate) fn prepare(start: [f32; 3], input: &RadialScoreInput) -> (Self, u32) {
        let distance = distance_squared(input.center, start).sqrt();
        // `comiss max, min; jb`: an unordered pair also keeps the minimum.
        let outer = if input.max_radius >= input.min_radius {
            input.max_radius
        } else {
            input.min_radius
        };
        let mut middle = (input.min_radius + input.max_radius) * 0.5;
        if input.preferred_radius >= 0.0 {
            middle = input.preferred_radius;
        }
        let reach = distance + outer;
        let score = Self {
            weights: input.weights,
            min_radius: input.min_radius,
            max_radius: input.max_radius,
            near_start: Falloff {
                center: start,
                radius_squared: reach * reach,
            },
            near_center: Falloff {
                center: input.center,
                radius_squared: outer * outer,
            },
            band: Band::new(input.center, middle, input.min_radius, outer),
        };
        let positive = input.weights.iter().filter(|&&weight| weight > 0.0).count() as u32;
        (score, positive)
    }

    /// Sum the seven weighted scores. Functions 0–3 compare distances to the
    /// start and center. Function 4 contributes nothing, 5 favors the preferred
    /// radius and 6 draws a random value. If the maximum radius is negative or
    /// equals the minimum, each positive weight gets a score of one.
    pub(crate) fn evaluate(&self, point: [f32; 3], random: &mut NativeRandom) -> f64 {
        let mut total = 0.0_f32;
        for (index, &weight) in self.weights.iter().enumerate() {
            if weight.is_nan() || weight <= 0.0 || index == 4 {
                continue;
            }
            if index < 4 && (0.0 > self.max_radius || self.max_radius == self.min_radius) {
                total += weight;
                continue;
            }
            let value = match index {
                0 => self.near_start.near(point),
                1 => self.near_start.far(point),
                2 => self.near_center.near(point),
                3 => self.near_center.far(point),
                5 => self.band.score(point),
                _ => random.unit(),
            };
            total = (value * f64::from(weight) + f64::from(total)) as f32;
        }
        if total == -1.0 {
            1.0
        } else {
            f64::from(total)
        }
    }
}

/// Mersenne Twister for score function 6.
///
/// The original generator treats `-1` as a request to seed once from
/// `rdtsc | 1` on the first draw, so candidate order varies between runs.
/// OpenHood takes an explicit seed.
#[derive(Clone, Debug)]
pub(crate) struct NativeRandom {
    state: [u32; 624],
    next: usize,
    left: i32,
}

impl NativeRandom {
    /// Fill the state with Knuth's 69069 multiplier, then reload it.
    pub(crate) fn new(seed: u32) -> Self {
        let mut state = [0_u32; 624];
        let mut x = seed | 1;
        for word in &mut state {
            let product = x.wrapping_mul(69069);
            *word = (x & 0xffff_0000) | (product >> 16);
            x = product.wrapping_mul(69069).wrapping_add(69070);
        }
        let mut random = Self {
            state,
            next: 0,
            left: 0,
        };
        random.reload();
        random
    }

    /// Twist the state and reset the output cursor.
    fn reload(&mut self) {
        const N: usize = 624;
        const M: usize = 397;
        let mix = |upper: u32, lower: u32| -> u32 {
            let mixed = (((lower ^ upper) & 0x7fff_fffe) ^ upper) >> 1;
            mixed ^ if lower & 1 != 0 { 0x9908_b0df } else { 0 }
        };
        for index in 0..N {
            let lower = self.state[(index + 1) % N];
            self.state[index] = mix(self.state[index], lower) ^ self.state[(index + M) % N];
        }
        self.next = 0;
        self.left = N as i32;
    }

    /// Temper the next word, reloading the state as needed.
    pub(crate) fn next_u32(&mut self) -> u32 {
        self.left -= 1;
        if self.left < 0 {
            self.reload();
            self.left -= 1;
        }
        let mut value = self.state[self.next];
        self.next += 1;
        value ^= value >> 11;
        value ^= (value & 0xff3a_58ad) << 7;
        value ^= (value & 0xffff_df8c) << 15;
        value ^ (value >> 18)
    }

    /// Map the signed word to `signed * 2^-32 + 0.5` and fold `1.0` to `0.0`.
    pub(crate) fn unit(&mut self) -> f64 {
        let value = f64::from(self.next_u32() as i32) * 2.328_306_436_538_696_3e-10 + 0.5;
        if value >= 1.0 {
            0.0
        } else {
            value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(weights: [f32; SCORE_FUNCTIONS]) -> RadialScoreInput {
        RadialScoreInput {
            center: [10.0, 0.0, 0.0],
            min_radius: 1.0,
            max_radius: 3.0,
            preferred_radius: -1.0,
            weights,
        }
    }

    #[test]
    fn prepares_falloffs_and_counts_positive_weights() {
        let (score, positive) =
            RadialScore::prepare([0.0; 3], &input([0.0, 0.0, 0.3, 0.0, 2.0, -1.0, 0.7]));
        assert_eq!(positive, 3);
        assert_eq!(score.near_start.radius_squared, 169.0);
        assert_eq!(score.near_center.radius_squared, 9.0);
        // The band prefers the middle radius 2 between 1 and 3.
        assert_eq!(score.band.preferred_squared, 4.0);
        assert_eq!(score.band.inner_span, 3.0);
        assert_eq!(score.band.outer_span, 5.0);
    }

    #[test]
    fn evaluates_the_weighted_functions() {
        let mut random = NativeRandom::new(1);
        let (score, _) =
            RadialScore::prepare([0.0; 3], &input([0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]));
        // Two metres from the center of a 3 m destination: 1 - 4/9.
        let value = score.evaluate([12.0, 0.0, 0.0], &mut random);
        assert_eq!(value as f32, 1.0 - 4.0_f32 / 9.0);
        let (score, _) =
            RadialScore::prepare([0.0; 3], &input([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]));
        assert_eq!(score.evaluate([10.0, 0.0, 0.0], &mut random), 0.0);
        let (score, _) =
            RadialScore::prepare([0.0; 3], &input([0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]));
        assert_eq!(score.evaluate([12.0, 0.0, 0.0], &mut random), 1.0);
        assert_eq!(score.evaluate([10.0, 0.0, 0.0], &mut random), 0.0);
    }

    #[test]
    fn degenerate_ranges_score_each_weight_as_one() {
        let mut random = NativeRandom::new(1);
        let mut degenerate = input([0.5, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0]);
        degenerate.max_radius = -1.0;
        let (score, _) = RadialScore::prepare([0.0; 3], &degenerate);
        assert_eq!(score.evaluate([50.0, 0.0, 0.0], &mut random), 0.75);
    }

    #[test]
    fn random_matches_the_reference_twister_after_seeding() {
        // The 69069 fill differs from init_genrand, but the reload and the
        // tempering are MT19937; check them against a direct reference.
        let mut random = NativeRandom::new(4357);
        let mut reference = random_reference(4357);
        for _ in 0..1300 {
            assert_eq!(random.next_u32(), reference());
        }
        let value = NativeRandom::new(7).unit();
        assert!((0.0..1.0).contains(&value));
    }

    fn random_reference(seed: u32) -> impl FnMut() -> u32 {
        let mut mt = [0_u32; 624];
        let mut x = seed | 1;
        for word in &mut mt {
            let product = x.wrapping_mul(69069);
            *word = (x & 0xffff_0000) | (product >> 16);
            x = product.wrapping_mul(69069).wrapping_add(69070);
        }
        let mut index = 624;
        move || {
            if index >= 624 {
                for i in 0..624 {
                    let y = (mt[i] & 0x8000_0000) | (mt[(i + 1) % 624] & 0x7fff_ffff);
                    mt[i] =
                        mt[(i + 397) % 624] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908_b0df } else { 0 };
                }
                index = 0;
            }
            let mut y = mt[index];
            index += 1;
            y ^= y >> 11;
            y ^= (y << 7) & 0x9d2c_5680;
            y ^= (y << 15) & 0xefc6_0000;
            y ^ (y >> 18)
        }
    }
}
