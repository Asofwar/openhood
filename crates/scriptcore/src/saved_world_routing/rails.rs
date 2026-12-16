//! Rail sections belong to the mounted world. Timed samples in each
//! section are independent of the train object that requested the pose.
use super::{Package, Tgi};
use oh_world::native_objects::{rotate_vector, slot_rotation};
use std::collections::BTreeMap;

type Point = [f32; 3];
#[derive(Clone, Copy)]
struct Sample {
    point: Point,
    time: f32,
    _roll: f32,
}

#[derive(Default)]
pub(crate) struct Rails(BTreeMap<u32, Vec<Sample>>);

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
    pub(super) fn load(saved: &Package, installed: &Package) -> Self {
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
                    .map(|data| Self::parse(&data))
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
                paths.0.entry(id).or_default().push(Sample {
                    point,
                    time,
                    _roll: roll.to_radians(),
                });
            }
        }
        for keys in paths.0.values_mut() {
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

#[cfg(test)]
mod tests {
    use super::*;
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
