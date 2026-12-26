//! A placement uses separate origins for cell and vertex coordinates.
//! Terrain scores count the corners in both edge traversals.
use oh_formats::lot::{floors::HeightGrid, Description};

#[derive(Clone, Copy, Debug)]
pub(super) struct Fit {
    pub turn: u16,
    pub source: [u32; 2],
    pub target: [u32; 2],
    offset: [u32; 2],
    pub rise: f32,
}

impl Fit {
    pub fn new(source: [u32; 2], target: [u32; 2], turn: u16, position: u16) -> Option<Self> {
        if position > 8 || turn > 3 {
            return None;
        }
        let [w, d] = source;
        let [x, z] = if turn % 2 == 0 { [w, d] } else { [d, w] };
        let align = |space: u32, index: u16| match index {
            0 => 0,
            1 => space / 2,
            _ => space,
        };
        let offset = [
            align(target[0].checked_sub(x)?, position % 3),
            align(target[1].checked_sub(z)?, 2 - position / 3),
        ];
        Some(Self {
            turn,
            source,
            target,
            offset,
            rise: 0.0,
        })
    }

    pub fn grid(&self, [x, z]: [u32; 2], scale: u32, vertex: bool) -> [u32; 2] {
        let [w, d] = self.source.map(|n| n * scale - u32::from(!vertex));
        let [u, v] = match self.turn {
            0 => [x, z],
            1 => [z, w - x],
            2 => [w - x, d - z],
            _ => [d - z, x],
        };
        [u + self.offset[0] * scale, v + self.offset[1] * scale]
    }

    pub fn point(&self, [x, z]: [f32; 2]) -> [f32; 2] {
        let [a, b] = self.grid([0, 0], 1, true);
        let [u, v] = match self.turn {
            0 => [x, z],
            1 => [z, -x],
            2 => [-x, -z],
            _ => [-z, x],
        };
        [a as f32 + u, b as f32 + v]
    }

    fn score(
        &mut self,
        old: &HeightGrid<'_>,
        new: &HeightGrid<'_>,
        levels: [u32; 2],
    ) -> Option<f32> {
        let [w, d] = self.source;
        let sample = |p| new.vertex(self.grid(p, 1, true), levels[1]);
        let mut candidates = [0.0; 9];
        for (v, p) in candidates.iter_mut().zip([
            [0, 0],
            [w, 0],
            [w / 2, 0],
            [w, d],
            [w, d / 2],
            [w / 2, d],
            [0, d],
            [0, d / 2],
        ]) {
            *v = sample(p)?;
        }
        let mut errors = [0.0f32; 9];
        for p in (0..=d)
            .flat_map(|z| [[0, z], [w, z]])
            .chain((0..=w).flat_map(|x| [[x, 0], [x, d]]))
        {
            let source = old.vertex(p, levels[0])?;
            let target = sample(p)?;
            for (error, rise) in errors.iter_mut().zip(candidates) {
                let delta = rise + source - target;
                *error += delta * delta;
            }
        }
        let (index, error) = errors
            .into_iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        self.rise = candidates[index];
        Some(error)
    }

    pub fn choose(
        from: &Description<'_>,
        to: &Description<'_>,
        a: &[u8],
        b: &[u8],
        turn: u16,
        position: u16,
    ) -> Option<Self> {
        let old = HeightGrid::parse(a).ok()?;
        let new = HeightGrid::parse(b).ok()?;
        for (grid, desc) in [(&old, from), (&new, to)] {
            let [x, z, _] = grid.dimensions();
            if [x - 1, z - 1] != desc.dimensions {
                return None;
            }
        }
        let ground = |d: &Description<'_>| u32::try_from(d.level_range[0].checked_neg()?).ok();
        let levels = [ground(from)?, ground(to)?];
        let mut best = None;
        let mut score = f32::MAX;
        for angle in 0..4 {
            if turn != 4 && turn != angle {
                continue;
            }
            let Some(mut fit) = Self::new(from.dimensions, to.dimensions, angle, position) else {
                continue;
            };
            let error = fit.score(&old, &new, levels)?;
            if error < score {
                best = Some(fit);
                score = error;
                if error < 0.01 {
                    break;
                }
            }
        }
        let mut fit = best?;
        let water = |d: &Description<'_>| {
            if d.version < 60 {
                return None;
            }
            let h = f32::from_le_bytes(d.tail.get(10..14)?.try_into().ok()?);
            (h.is_finite() && h > -1000.0).then_some(h)
        };
        let coastal =
            |d: &Description<'_>| d.version >= 58 && d.tail.get(9).is_some_and(|v| *v != 0);
        let harbor = to.class == 1 && to.subtype == Some(0x50);
        let sea = crate::saved_native_reader::inventory::sea_level().map(|h| h - to.origin[1]);
        if let Some(level) = water(from) {
            let dest = if coastal(from) && !harbor {
                sea
            } else {
                water(to)
            };
            if let Some(desired) = dest {
                let correction = desired - (level + fit.rise);
                if correction.abs() > 0.1 {
                    fit.rise += correction;
                }
            }
        } else if coastal(to) && !coastal(from) && !harbor {
            if let Some(sea) = sea {
                let min = a
                    .get(16..)?
                    .chunks_exact(4)
                    .map(|p| f32::from_le_bytes([p[0], p[1], p[2], p[3]]))
                    .reduce(f32::min)?;
                fit.rise = fit.rise.max(sea + 1.0 - min);
            }
        }
        fit.rise.is_finite().then_some(fit)
    }

    /// Takes the pose of an object from the frame of the source lot, in which
    /// the content has it, to the target. The matrices of plants are in the
    /// frame of the world that the source lot stood in.
    pub fn transform(
        self,
        from: &Description<'_>,
        to: &Description<'_>,
        state: &mut crate::saved_native_reader::inventory::State,
    ) {
        let placed = to.heading + f32::from(self.turn) * std::f32::consts::FRAC_PI_2;
        let (ds, dc) = to.heading.sin_cos();
        let [u, v] = self.point([0.0, 0.0]);
        let origin = [
            to.origin[0] + dc * u + ds * v,
            to.origin[1] + self.rise,
            to.origin[2] + dc * v - ds * u,
        ];
        if let Some(pose) = state.pose.as_mut().filter(|pose| pose.parent.is_none()) {
            let point = rotate(placed, pose.position);
            pose.position = std::array::from_fn(|i| point[i] + origin[i]);
            pose.rotation = turn(placed, pose.rotation);
        }
        let yaw = placed - from.heading;
        for (matrix, _) in &mut state.extra.plants {
            for (i, column) in matrix.iter_mut().enumerate() {
                let point = [column[0], column[1], column[2]];
                let result = if i == 3 {
                    let point = rotate(yaw, std::array::from_fn(|i| point[i] - from.origin[i]));
                    std::array::from_fn(|i| point[i] + origin[i])
                } else {
                    rotate(yaw, point)
                };
                column[..3].copy_from_slice(&result);
            }
        }
    }
}

fn rotate(yaw: f32, [x, y, z]: [f32; 3]) -> [f32; 3] {
    let (s, c) = yaw.sin_cos();
    [c * x + s * z, y, c * z - s * x]
}

fn turn(yaw: f32, [x, y, z, w]: [f32; 4]) -> [f32; 4] {
    let (a, b) = (yaw * 0.5).sin_cos();
    [b * x + a * z, b * y + a * w, b * z - a * x, b * w - a * y]
}

/// Takes the pose of an object on `lot` to the frame of the lot, in which the
/// content keeps it.
pub(super) fn to_lot(
    lot: &Description<'_>,
    state: &mut crate::saved_native_reader::inventory::State,
) {
    if let Some(pose) = state.pose.as_mut().filter(|pose| pose.parent.is_none()) {
        let point = std::array::from_fn(|i| pose.position[i] - lot.origin[i]);
        pose.position = rotate(-lot.heading, point);
        pose.rotation = turn(-lot.heading, pose.rotation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::floors;

    #[test]
    fn turning_rectangles_keeps_tiles_inside_vertex_boundary() {
        for t in 0..4 {
            for pos in 0..9 {
                let fit = Fit::new([5, 3], [8, 8], t, pos).unwrap();
                for x in 0..5 {
                    for z in 0..3 {
                        let cell = fit.grid([x, z], 1, false);
                        assert!(cell.iter().all(|&v| v < 8));
                        assert_eq!(
                            fit.point([x as f32 + 0.5, z as f32 + 0.5]),
                            cell.map(|v| v as f32 + 0.5)
                        );
                    }
                }
            }
        }
        assert!(Fit::new([5, 3], [3, 6], 0, 0).is_none());
        assert_eq!(
            Fit::new([5, 3], [3, 6], 1, 0).unwrap().point([0.0, 0.0]),
            [0.0, 6.0]
        );
    }

    #[test]
    fn perimeter_selects_datum_and_keeps_zero_candidate() {
        let bytes = |level: f32| {
            [1u32, 3, 3, 1]
                .into_iter()
                .chain([level.to_bits(); 9])
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let a = bytes(0.0);
        let b = bytes(2.0);
        let mut fit = Fit::new([2, 2], [2, 2], 0, 4).unwrap();
        let high = HeightGrid::parse(&b).unwrap();
        assert_eq!(
            fit.score(&HeightGrid::parse(&a).unwrap(), &high, [0, 0]),
            Some(0.0)
        );
        assert_eq!(fit.rise, 2.0);
        assert_eq!(fit.score(&high, &high, [0, 0]), Some(0.0));
        assert_eq!(fit.rise, 0.0);
    }

    #[test]
    fn the_lot_beside_a_smaller_building_is_bare_ground() {
        let fit = Fit::new([1, 1], [2, 1], 0, 0).unwrap();
        let grid = |size: [u32; 2], cells: &[u8]| {
            let mut bytes = [1, size[0], size[1], 2].map(u32::to_le_bytes).concat();
            bytes.extend(cells);
            bytes
        };
        let layer = |key, bytes: Vec<u8>| {
            let placed = fit.layer(key, &bytes, None, [-1, -1]).unwrap();
            placed[16..].to_vec()
        };
        // The basement, then the ground.
        let mask = layer(floors::floor_mask_key(5), grid([1, 1], &[0x13, 0x25]));
        assert_eq!(mask, [0x13, 0x0f, 0x25, 0xff]);
        // Two by two corners in the building, three by two on the lot.
        let patterns = layer(floors::floor_pattern_key(5), grid([2, 2], &[7; 64]));
        for level in patterns.chunks_exact(48) {
            assert_eq!(level[..32], [7; 32]);
            assert_eq!(level[32..], [0; 16]);
        }
    }
}
