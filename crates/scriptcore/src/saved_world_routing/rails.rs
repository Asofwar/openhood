//! Rail sections belong to the mounted world. Timed samples in each
//! section are independent of the train object that requested the pose.
use super::{Package, Tgi};
use oh_world::native_objects::{rotate_vector, slot_rotation};
use std::collections::BTreeMap;
use std::sync::Arc;

type Point = [f32; 3];
#[derive(Clone, Copy)]
struct Sample {
    point: Point,
    time: f32,
    roll: f32,
}

#[derive(Default, Clone)]
pub(crate) struct Rails(Arc<BTreeMap<u32, Vec<Sample>>>);

fn number(s: &str) -> Option<f32> {
    s.trim().parse::<f32>().ok().filter(|n| n.is_finite())
}

fn vector(s: &str) -> Option<Point> {
    let mut xyz = s.trim().strip_prefix('(')?.strip_suffix(')')?.split(',');
    let point = [
        number(xyz.next()?)?,
        number(xyz.next()?)?,
        number(xyz.next()?)?,
    ];
    xyz.next().is_none().then_some(point)
}

fn normalize(v: Point) -> Option<Point> {
    let [x, y, z] = v;
    let squared = z * z + y * y + x * x;
    if squared <= 0. || !squared.is_finite() {
        return None;
    }
    let inverse = crate::estimates::inverse_sqrt(squared, 2);
    Some(v.map(|x| x * inverse))
}

fn choose(n: i32, from: i32, to: i32) -> Option<(u32, bool)> {
    if n <= 0 {
        return None;
    }
    let a = from.clamp(0, n - 1);
    let b = to.clamp(0, n - 1);
    let forward = if (b - a).abs() as f32 > n as f32 * 0.5 {
        b < a
    } else {
        a < b
    };
    let path = if forward { a } else { (a - 1).rem_euclid(n) };
    Some((path as u32, forward))
}

impl Rails {
    pub(super) fn load(
        saved: &Package,
        installed: &Package,
        terrain: &crate::route_search::height::terrain::Terrain,
    ) -> Self {
        let key = Tgi {
            type_id: 0x1f88_6ead,
            group: 0,
            instance: crate::clip_ids::name_hash(b"RailPath"),
        };
        for package in [saved, installed] {
            if let Some(entry) = package.entries().iter().find(|e| e.tgi == key) {
                return package
                    .read(entry)
                    .ok()
                    .map(|data| {
                        let mut paths = Self::parse(&data);
                        for keys in Arc::make_mut(&mut paths.0).values_mut() {
                            for sample in keys {
                                let [x, y, z] = sample.point;
                                let Ok(ground) = terrain.height(x, z) else {
                                    return Self::default();
                                };
                                sample.point[1] = (ground + f64::from(y)) as f32;
                            }
                        }
                        paths
                    })
                    .unwrap_or_default();
            }
        }
        Self::default()
    }

    fn parse(data: &[u8]) -> Self {
        let input = String::from_utf8_lossy(data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data));
        let mut paths = Self::default();
        let mut scalar = 1.;
        for section in input.split('[').skip(1) {
            let Some((title, body)) = section.split_once(']') else {
                continue;
            };
            let mut point = None;
            let mut roll = None;
            let mut tuning = false;
            for line in body.lines() {
                let line = line.split([';', '#']).next().unwrap_or_default();
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                if key.trim().eq_ignore_ascii_case("VelocityScalar") {
                    tuning = true;
                    scalar = number(value).unwrap_or(1.);
                } else if key.trim().eq_ignore_ascii_case("Position") {
                    point = vector(value);
                } else if key.trim().eq_ignore_ascii_case("RollAmount") {
                    roll = number(value);
                }
            }
            if tuning {
                continue;
            }
            let Some((index, t)) = title.trim().split_once('_') else {
                continue;
            };
            if let (Ok(id), Some(time), Some(point), Some(roll)) =
                (index.parse::<u32>(), number(t), point, roll)
            {
                Arc::make_mut(&mut paths.0)
                    .entry(id)
                    .or_default()
                    .push(Sample {
                        point,
                        time,
                        roll: roll.to_radians(),
                    });
            }
        }
        for keys in Arc::make_mut(&mut paths.0).values_mut() {
            keys.sort_by(|a, b| a.time.total_cmp(&b.time));
            if scalar > 0. {
                for key in keys {
                    key.time /= scalar;
                }
            }
        }
        paths
    }

    pub(crate) fn start(&self, from: i32, to: i32) -> Option<[Point; 2]> {
        let (id, forward) = choose(i32::try_from(self.0.len()).ok()?, from, to)?;
        let keys = self.0.get(&id)?;
        let last = keys.len().checked_sub(1)?;
        let (first, next) = if forward {
            (0, 2)
        } else {
            (last, last.checked_sub(2)?)
        };
        let p = keys.get(first)?.point;
        let target = keys.get(next)?.point;
        let dir = normalize(std::array::from_fn(|k| target[k] - p[k]))?;
        let [x, y, z] = dir;
        let right = normalize([z, 0., -x])?;
        let [a, b, c] = right;
        let up = normalize([c * y - b * z, a * z - c * x, b * x - a * y])?;
        let offset = rotate_vector(slot_rotation(right, up, dir), [1.8, 0., 0.]);
        Some([std::array::from_fn(|k| p[k] + offset[k]), dir])
    }
}

/// A journey follows a circular list of sections. The first and last
/// samples are spline controls. Only the two inner end points are stations.
#[derive(Clone)]
pub(crate) struct Journey {
    paths: Rails,
    section: u32,
    destination: u32,
    forward: bool,
    elapsed: f32,
    center: Point,
    pub(crate) velocity: Point,
    pub(crate) distance: f32,
}

pub(crate) struct Pose {
    pub(crate) position: Point,
    pub(crate) rotation: [f32; 4],
}

impl Rails {
    pub(crate) fn journey(&self, stations: [u8; 2], resume: Option<(u8, f32)>) -> Option<Journey> {
        let count = u32::try_from(self.0.len()).ok()?;
        let [a, b] = stations.map(i32::from);
        let (mut section, forward) = choose(count.try_into().ok()?, a, b)?;
        let target = (b as u32).min(count - 1);
        let destination = if forward {
            (target + count - 1) % count
        } else {
            target
        };
        let mut elapsed = 0.;
        if let Some((saved, clock)) = resume {
            section = u32::from(saved);
            elapsed = clock;
        }
        let keys = self.0.get(&section)?;
        let first = if forward { keys.first()? } else { keys.last()? };
        if keys.len() < 4 || !elapsed.is_finite() {
            return None;
        }
        let center = if resume.is_some() {
            interpolate(keys, forward, elapsed)?.0
        } else {
            first.point
        };
        Some(Journey {
            paths: self.clone(),
            section,
            destination,
            forward,
            elapsed,
            center,
            velocity: [0.; 3],
            distance: 0.,
        })
    }
}

fn curve(values: [f32; 4], t: f32) -> f32 {
    let [a, b, c, d] = values;
    let sq = t * t;
    let cube = sq * t;
    let weights = [
        (2. * sq - cube) - t,
        (3. * cube - 5. * sq) + 2.,
        (4. * sq - 3. * cube) + t,
        cube - sq,
    ];
    (weights[0] * a + weights[1] * b + weights[2] * c + weights[3] * d) * 0.5
}

fn interpolate(keys: &[Sample], forward: bool, elapsed: f32) -> Option<(Point, f32)> {
    let last = keys.len().checked_sub(1)?;
    if last < 3 {
        return None;
    }
    // Reverse uses the forward time table paired with reversed positions.
    let order = |i: usize| if forward { i } else { last - i };
    let (i, t) = if let Some(i) = (2..last).find(|&i| elapsed <= keys[i].time) {
        let start = keys[i - 1].time;
        let t = (elapsed - start) / (keys[i].time - start);
        if !t.is_finite() {
            return None;
        }
        (i - 2, t)
    } else {
        (last - 3, 1.)
    };
    let points = [0, 1, 2, 3].map(|j| keys[order(i + j)]);
    let center = std::array::from_fn(|axis| curve(points.map(|p| p.point[axis]), t));
    let roll = curve(points.map(|p| p.roll), t);
    Some((center, if forward { roll } else { -roll }))
}

impl Journey {
    pub(crate) fn clock(&self) -> (u8, f32) {
        (self.section as u8, self.elapsed)
    }

    /// The transition tick starts a new section at its own clock origin.
    /// At a terminal station the previous pose survives the completion notice.
    pub(crate) fn advance(&mut self, seconds: f32, rotation: [f32; 4]) -> Option<Option<Pose>> {
        let sections = &self.paths.0;
        let current = sections.get(&self.section)?;
        let end = current.get(current.len().checked_sub(2)?)?.time;
        let left = end - self.elapsed;
        let near_station = self.elapsed < 0.3 || left < 0.5;
        if self.elapsed > end || self.elapsed < 0. {
            self.elapsed = 0.;
            if self.section == self.destination {
                self.velocity = [0.; 3];
                return Some(None);
            }
            let n = sections.len() as u32;
            self.section = if self.forward {
                (self.section + 1) % n
            } else {
                (self.section + n - 1) % n
            };
        }
        self.elapsed += seconds;
        let (center, roll) = interpolate(sections.get(&self.section)?, self.forward, self.elapsed)?;
        let delta = std::array::from_fn(|i| center[i] - self.center[i]);
        let direction = normalize(delta).unwrap_or_else(|| rotate_vector(rotation, [0., 0., 1.]));
        let [x, y, z] = direction;
        let right = normalize([z, 0., -x])?;
        let [a, b, c] = right;
        let up = normalize([c * y - b * z, a * z - c * x, b * x - a * y])?;
        let base = slot_rotation(right, up, direction);
        let offset = rotate_vector(base, [1.8, 0., 0.]);
        let rotation = if near_station || roll == 0. {
            base
        } else {
            let (s, c) = roll.sin_cos();
            let bank_x = std::array::from_fn(|i| c * right[i] + s * up[i]);
            let bank_y = std::array::from_fn(|i| c * up[i] - s * right[i]);
            slot_rotation(bank_x, bank_y, direction)
        };
        self.velocity = if seconds > 0. {
            delta.map(|d| d / seconds)
        } else {
            [0.; 3]
        };
        self.center = center;
        Some(Some(Pose {
            position: std::array::from_fn(|i| center[i] + offset[i]),
            rotation,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_motion_mirrors_the_samples_but_preserves_the_clock() {
        let samples = [0., 1., 3., 6.].map(|time| Sample {
            time,
            roll: time,
            point: [0., 0., time],
        });
        let (forward, bank) = interpolate(&samples, true, 1.).unwrap();
        let (back, opposite) = interpolate(&samples, false, 1.).unwrap();
        assert_eq!(forward[2], 1.);
        assert_eq!(bank, 1.);
        assert_eq!(back[2], 3.);
        assert_eq!(opposite, -3.);
        assert_eq!(interpolate(&samples, true, 8.).unwrap().0[2], 3.);
    }

    #[test]
    fn the_last_section_runs_through_before_the_arrival_tick() {
        let keys = vec![
            Sample {
                time: -1.,
                point: [0., 0., -1.],
                roll: 0.,
            },
            Sample {
                time: 0.,
                point: [0.; 3],
                roll: 0.,
            },
            Sample {
                time: 1.,
                point: [0., 0., 1.],
                roll: 0.,
            },
            Sample {
                time: 2.,
                point: [0., 0., 2.],
                roll: 0.,
            },
        ];
        let paths = Rails(Arc::new([(0, keys)].into()));
        let mut ride = paths.journey([0, 0], None).unwrap();
        let identity = [0., 0., 0., 1.];
        let first = ride.advance(0.5, identity).unwrap().unwrap();
        assert!((first.position[2] - 0.5).abs() < 1e-5);
        assert!(ride.advance(0.6, first.rotation).unwrap().is_some());
        assert!(ride.advance(0.1, first.rotation).unwrap().is_none());
    }
    #[test]
    fn shortest_direction_clamps_and_breaks_a_tie_by_index() {
        assert_eq!(choose(4, 0, 3), Some((3, false)));
        assert_eq!(choose(4, 0, 2), Some((0, true)));
        assert_eq!(choose(4, 2, 0), Some((1, false)));
        assert_eq!(choose(4, 9, -8), Some((3, true)));
        assert_eq!(choose(4, 0, 0), Some((3, false)));
        assert_eq!(choose(0, 0, 0), None);
    }
    #[test]
    fn pose_uses_the_third_point_in_travel_order() {
        let map=Rails::parse(b"[0_2]\nPosition=(0,0,4)\nRollAmount=0\n[0_1]\nPosition=(7,0,1)\nRollAmount=0\n[0_0]\nPosition=(0,0,0)\nRollAmount=0");
        let [p, d] = map.start(0, 0).unwrap();
        assert!((d[2] + 1.).abs() < 1e-5);
        assert!((p[0] + 1.8).abs() < 1e-5);
        assert_eq!(p[2], 4.);
    }
}
