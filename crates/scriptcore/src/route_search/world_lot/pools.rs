//! Queries at curved pool edges in the local coordinates of one lot.

use std::collections::HashSet;

use oh_dbpf::Package;
use oh_formats::lot::pools::{self, Curve};

use super::{LotPoint, LotView, Unsupported};

#[derive(Default)]
pub(super) struct Curves(Vec<Boundary>);

struct Boundary {
    level: i32,
    min: [f32; 2],
    max: [f32; 2],
    centre: [f32; 2],
    weight: [f32; 2],
    interior: bool,
}

impl From<Curve> for Boundary {
    fn from(curve: Curve) -> Self {
        let [x, z] = curve.anchor;
        let [width, depth] = curve.size.map(|n| n as f32);
        let (min, max) = match curve.direction {
            0 => ([x, z], [x + width, z + depth]),
            2 => ([x, z - width], [x + depth, z]),
            4 => ([x - width, z - depth], [x, z]),
            6 => ([x - depth, z], [x, z + width]),
            _ => unreachable!("parser accepts only cardinal pool directions"),
        };
        let centre = if curve.interior {
            curve.anchor
        } else {
            // Bounds are axis aligned, but the opposite corner comes through
            // the placement rotation. Keep its single-precision angle.
            let angle = curve.direction as f32 * f32::from_bits(0x3f49_0fda);
            let (sin, cos) = f64::from(angle).sin_cos();
            let (sin, cos) = (sin as f32, cos as f32);
            [
                (x + width * cos) + depth * sin,
                (z - width * sin) + depth * cos,
            ]
        };
        let weight = std::array::from_fn(|axis| {
            let radius = max[axis] - min[axis];
            1. / (radius * radius)
        });
        Self {
            level: curve.base_level,
            min,
            max,
            centre,
            weight,
            interior: curve.interior,
        }
    }
}

impl Boundary {
    fn key(&self) -> i32 {
        let middle = |i: usize, factor: f32| {
            ((self.min[i] + self.max[i]) * 0.5 * factor).round_ties_even() as i32
        };
        self.level
            .wrapping_add(10)
            .wrapping_mul(1_000_000)
            .wrapping_add(middle(0, 10_000.))
            .wrapping_add(middle(1, 10.))
    }

    fn encloses(&self, [x, z]: [f32; 2]) -> bool {
        self.min[0] <= x && self.min[1] <= z && x <= self.max[0] && z <= self.max[1]
    }

    fn contains(&self, point: [f32; 2]) -> bool {
        if !self.encloses(point) {
            return false;
        }
        let dx = point[0] - self.centre[0];
        let dz = point[1] - self.centre[1];
        let d = dx * dx * self.weight[0] + dz * dz * self.weight[1];
        (d - 1.).abs() <= 1. / 65_536. || if self.interior { d < 1. } else { d > 1. }
    }
}

impl Curves {
    pub(super) fn read(package: &Package, id: u64, version: u16) -> Result<Self, Unsupported> {
        if version < 42 {
            return Ok(Self::default());
        }
        let Some(bytes) = super::read_resource(package, pools::resource_key(id))? else {
            return Ok(Self::default());
        };
        Ok(Self::new(pools::parse(&bytes).map_err(|_| Unsupported)?))
    }

    fn new(records: impl IntoIterator<Item = Curve>) -> Self {
        let mut seen = HashSet::new();
        Self(
            records
                .into_iter()
                .map(Boundary::from)
                .filter(|edge| seen.insert(edge.key()))
                .collect(),
        )
    }

    fn point(&self, point: [f32; 2], level: i32) -> bool {
        self.0
            .iter()
            .any(|edge| edge.level == level && edge.contains(point))
    }

    /// Whether an outline with these bounds reaches the water of a curved
    /// edge on any storey: with a vertex, or with a corner of the rectangle
    /// it shares with the record.
    #[cfg(any(native_stubs, test))]
    fn meets(&self, outline: &[[f32; 2]], [left, top, right, bottom]: [f32; 4]) -> bool {
        self.0.iter().any(|edge| {
            let ([x0, z0], [x1, z1]) = (edge.min, edge.max);
            if !(left < x1 && x0 < right && top < z1 && z0 < bottom) {
                return false;
            }
            let [x0, z0] = [x0.max(left), z0.max(top)];
            let [x1, z1] = [x1.min(right), z1.min(bottom)];
            outline
                .iter()
                .chain(&[[x0, z0], [x0, z1], [x1, z0], [x1, z1]])
                .any(|&point| edge.contains(point))
        })
    }

    fn sector(&self, tile: [i32; 2], level: i32, mask: u8) -> bool {
        self.covers_sector(tile, level, mask, false)
    }

    fn covers_sector(&self, tile: [i32; 2], level: i32, mask: u8, whole: bool) -> bool {
        let [x, z] = tile.map(|v| v as i8 as f32);
        let centre = [x + 0.5, z + 0.5];
        let level = i32::from(level.wrapping_add(1) as i8) - 1;
        if !self
            .0
            .iter()
            .any(|edge| edge.level == level && edge.encloses(centre))
        {
            return true;
        }
        // A multi-sector mask still chooses one side: the highest set bit.
        let side = if mask & 8 != 0 {
            [[x, z + 1.], [x, z]]
        } else if mask & 4 != 0 {
            [[x + 1., z + 1.], [x, z + 1.]]
        } else if mask & 2 != 0 {
            [[x + 1., z], [x + 1., z + 1.]]
        } else if mask & 1 != 0 {
            [[x, z], [x + 1., z]]
        } else {
            return false;
        };
        let points = [side[0], side[1], centre];
        if whole {
            self.0.iter().any(|edge| {
                edge.level == level && points.into_iter().all(|point| edge.contains(point))
            })
        } else {
            points.into_iter().any(|point| self.point(point, level))
        }
    }
}

impl LotView {
    /// Room area discounts water only when the whole triangle is submerged.
    #[cfg(native_stubs)]
    pub(crate) fn pool_covers_sector(
        &self,
        tile: [i32; 2],
        level: i32,
        mask: u8,
    ) -> Result<bool, Unsupported> {
        let base = level.wrapping_sub(1);
        Ok(matches!(self.foundation_kind(tile, base)?, Some(3 | 6))
            && self
                .curved_pools
                .as_ref()
                .map_err(|_| Unsupported)?
                .covers_sector(tile, base, mask, true))
    }

    /// Whether an outline with these bounds reaches a curved pool edge.
    #[cfg(native_stubs)]
    pub(crate) fn meets_curved_pool(
        &self,
        outline: &[[f32; 2]],
        limits: [f32; 4],
    ) -> Result<bool, Unsupported> {
        let curves = self.curved_pools.as_ref().map_err(|_| Unsupported)?;
        Ok(curves.meets(outline, limits))
    }

    pub(crate) fn curved_pool(&self, point: LotPoint, above: i32) -> Result<bool, Unsupported> {
        let base = above.wrapping_sub(1);
        let tile = [point.x, point.z].map(|v| i32::from(v.floor() as i32 as i8));
        if self.layer(base).is_none()
            || !(0..self.width as i32).contains(&tile[0])
            || !(0..self.depth as i32).contains(&tile[1])
        {
            return Ok(false);
        }
        let curves = self.curved_pools.as_ref().map_err(|_| Unsupported)?;
        Ok(curves.point([point.x, point.z], base)
            && matches!(self.foundation_kind(tile, base)?, Some(3 | 6)))
    }

    pub(crate) fn pool_shape_at(
        &self,
        tile: [i32; 2],
        level: i32,
        mask: u8,
    ) -> Result<bool, Unsupported> {
        let curves = self.curved_pools.as_ref().map_err(|_| Unsupported)?;
        Ok(curves.sector(tile, level, mask))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    fn edge(interior: bool) -> Curve {
        Curve {
            anchor: [0., 0.],
            base_level: -1,
            size: [3, 3],
            direction: 0,
            key_index: 0,
            interior,
        }
    }

    #[test]
    fn the_turn_rotates_both_extents_around_the_saved_anchor() {
        let ends = [[7., 8.], [8., 3.], [3., 2.], [2., 7.]];
        for (direction, end) in [0, 2, 4, 6].into_iter().zip(ends) {
            let curve = Curve {
                anchor: [5., 5.],
                size: [2, 3],
                direction,
                ..edge(true)
            };
            let inner = Boundary::from(curve);
            let outer = Boundary::from(Curve {
                interior: false,
                ..curve
            });
            assert!(inner.contains(curve.anchor));
            assert!(inner.encloses(end));
            assert!(!inner.contains(end));
            assert!(outer.contains(curve.anchor));
            assert!(!outer.contains(end));
            assert!(outer.contains([curve.anchor[0], end[1]]));
            assert!(inner.contains([curve.anchor[0], end[1]]));
        }
    }

    #[test]
    fn both_sides_include_the_ellipse_with_a_small_squared_distance_margin() {
        let inner = Boundary::from(edge(true));
        let outer = Boundary::from(edge(false));
        assert!(inner.contains([1.8, 2.40001]));
        assert!(!inner.contains([1.8, 2.4001]));
        assert!(outer.contains([1.2, 0.60001]));
        assert!(!outer.contains([1.2, 0.6001]));
        assert!(!inner.contains([-0.000001, 0.]));
        assert!(!outer.contains([0., 3.000001]));
    }

    #[test]
    fn an_outline_meets_the_water_with_a_vertex_or_a_shared_corner() {
        // Water within three metres of the origin, in the positive quarter.
        let curves = Curves::new([edge(true)]);
        let meets = |[left, top, right, bottom]: [f32; 4]| {
            let outline = [[left, top], [right, top], [right, bottom], [left, bottom]];
            curves.meets(&outline, [left, top, right, bottom])
        };
        assert!(meets([1., 1., 2., 2.]));
        assert!(!meets([2.4, 2.4, 2.8, 2.8]));
        // No vertex lies on the record, a shared corner does.
        assert!(meets([-1., -1., 4., 4.]));
        assert!(meets([1., -1., 2., 4.]));
        // Contact of the bounds alone is no overlap.
        assert!(!meets([-1., 0., 0., 1.]));
        assert!(!meets([3., 0., 4., 1.]));
    }

    #[test]
    fn a_sector_uses_both_endpoints_and_the_centre_on_the_matching_level() {
        let curves = Curves::new([edge(true)]);
        let test = |mask| curves.sector([2, 2], -1, mask);
        // Only the corner (2, 2) lies inside the quarter circle.
        assert!(test(1));
        assert!(!test(2));
        assert!(!test(4));
        assert!(test(8));
        assert!(!test(5));
        assert!(test(10));
        assert!(curves.sector([2, 2], 0, 4));
        assert!(curves.sector([3, 2], -1, 4));
        // The centre of (1, 2) is inside even though neither far corner is.
        assert!(curves.sector([1, 2], -1, 4));
    }

    #[test]
    fn room_area_excludes_only_whole_sectors_under_a_curved_pool() {
        let curves = Curves::new([edge(true)]);
        assert!(curves.sector([2, 2], -1, 1));
        assert!(!curves.covers_sector([2, 2], -1, 1, true));
        assert!(curves.covers_sector([1, 2], -1, 1, true));
        assert!(!curves.covers_sector([1, 2], -1, 4, true));
        assert!(curves.covers_sector([3, 2], -1, 4, true));
    }

    #[test]
    fn equal_centre_keys_keep_the_first_record_and_separate_floors() {
        let curves = Curves::new([
            edge(true),
            edge(false),
            Curve {
                base_level: 0,
                ..edge(false)
            },
        ]);
        assert_eq!(curves.0.len(), 2);
        assert!(curves.point([2., 2.], -1));
        assert!(!curves.point([2., 2.], 0));
        assert!(!curves.point([2., 2.], 1));
    }

    fn view(records: &[u8]) -> LotView {
        let mut writer = PackageWriter::new();
        let base = super::super::tests::lot_package(0., [0, 0]);
        for entry in base.entries() {
            writer
                .add(entry.tgi, &base.read(entry).unwrap(), false)
                .unwrap();
        }
        writer
            .add(pools::resource_key(0x77), records, false)
            .unwrap();
        let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
        LotView::read(&package, 0x77).unwrap()
    }

    #[test]
    fn corrupt_tables_do_not_change_queries_that_skip_the_floor_test() {
        let lot = view(&[1, 0, 0, 0]);
        let point = lot.local([0.5, 8., 0.5]);
        assert_eq!(lot.floor_level_checked(point, false), Ok(1));
        assert_eq!(lot.floor_level_checked(point, true), Err(Unsupported));
        assert_eq!(lot.pool_shape_at([0, 0], 0, 1), Err(Unsupported));

        let plain = view(&[1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(plain.floor_level_checked(point, true), Ok(1));
        assert_eq!(plain.pool_shape_at([0, 0], 0, 1), Ok(true));
    }
}
