//! A coarse spatial index over the query records of the saved world.
//!
//! `Query_GetObjectsInRange` used to evaluate every spatial record on each
//! call. The index only narrows the records a query evaluates: a record is
//! left out when its reach sphere cannot come near the query sphere, which
//! means the exact range test would answer "out of range" for it. The
//! records that remain are evaluated by the same exact tests, in the same
//! order, so the answers do not change.
#![cfg_attr(not(native_stubs), allow(dead_code))]

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::HashMap;

/// Side of a grid cell in metres.
const CELL: f64 = 16.0;
/// Extra distance kept around every reach sphere and query, far larger than
/// the float rounding of the exact tests.
const SLACK: f64 = 1.0;
/// A query that would visit more cells than this evaluates every record.
const MAX_QUERY_CELLS: i64 = 4096;

/// Where a record can answer anything but "out of range".
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reach {
    /// Always out of range: the record never needs evaluating.
    Never,
    /// May answer anything for any query: always evaluated.
    Always,
    /// Out of range whenever the query sphere stays farther than `extra`
    /// from `centre`.
    Sphere { centre: [f32; 3], extra: f32 },
}

/// Uniform grid over the horizontal plane holding record indices.
#[derive(Clone, Debug, Default)]
pub(crate) struct SpatialGrid {
    cells: HashMap<(i64, i64), Vec<u32>>,
    always: Vec<u32>,
}

fn cell_span(low: f64, high: f64) -> Option<(i64, i64)> {
    let first = (low / CELL).floor();
    let last = (high / CELL).floor();
    // Reject a span wider than the entire budget before subtracting i64
    // endpoints. A finite f32 radius can overflow their difference.
    (first >= i64::MIN as f64
        && last < i64::MAX as f64
        && (0.0..MAX_QUERY_CELLS as f64).contains(&(last - first)))
    .then_some((first as i64, last as i64))
}

/// The cells a record is filed under, as inclusive spans.
enum Cells {
    Nowhere,
    /// Evaluated by every query.
    Everywhere,
    Square((i64, i64), (i64, i64)),
}

fn cells(reach: Reach) -> Cells {
    let (centre, extra) = match reach {
        Reach::Never => return Cells::Nowhere,
        Reach::Sphere { centre, extra } if centre[1].is_finite() => (centre, extra),
        // A NaN height makes the full distance test inconclusive,
        // even for records far away in the horizontal plane.
        Reach::Always | Reach::Sphere { .. } => return Cells::Everywhere,
    };
    let reach = f64::from(extra) + SLACK;
    let span = |at: f32| cell_span(f64::from(at) - reach, f64::from(at) + reach);
    match span(centre[0]).zip(span(centre[2])) {
        Some((x, z)) if (x.1 - x.0 + 1).saturating_mul(z.1 - z.0 + 1) <= MAX_QUERY_CELLS => {
            Cells::Square(x, z)
        }
        _ => Cells::Everywhere,
    }
}

impl SpatialGrid {
    /// Indexes `reaches`; record `i` is reported as index `i`.
    pub(crate) fn new(reaches: impl IntoIterator<Item = Reach>) -> Self {
        let mut grid = Self::default();
        for (index, reach) in reaches.into_iter().enumerate() {
            grid.insert(index, reach);
        }
        grid
    }

    /// Adds a record under an index not in use.
    pub(crate) fn insert(&mut self, index: usize, reach: Reach) {
        let index = index as u32;
        match cells(reach) {
            Cells::Nowhere => {}
            Cells::Everywhere => self.always.push(index),
            Cells::Square((x0, x1), (z0, z1)) => {
                for x in x0..=x1 {
                    for z in z0..=z1 {
                        self.cells.entry((x, z)).or_default().push(index);
                    }
                }
            }
        }
    }

    /// Drops the record that was added under `index` with this `reach`.
    pub(crate) fn remove(&mut self, index: usize, reach: Reach) {
        let index = index as u32;
        match cells(reach) {
            Cells::Nowhere => {}
            Cells::Everywhere => self.always.retain(|&kept| kept != index),
            Cells::Square((x0, x1), (z0, z1)) => {
                for x in x0..=x1 {
                    for z in z0..=z1 {
                        let Some(kept) = self.cells.get_mut(&(x, z)) else {
                            continue;
                        };
                        kept.retain(|&kept| kept != index);
                        if kept.is_empty() {
                            self.cells.remove(&(x, z));
                        }
                    }
                }
            }
        }
    }

    /// Indices of the records a query of `radius` around `centre` must
    /// evaluate, ascending; `None` when it must evaluate all of them.
    pub(crate) fn candidates(&self, centre: [f32; 3], radius: f32) -> Option<Vec<u32>> {
        let reach = f64::from(radius) + SLACK;
        let ((x0, x1), (z0, z1)) =
            cell_span(f64::from(centre[0]) - reach, f64::from(centre[0]) + reach).zip(
                cell_span(f64::from(centre[2]) - reach, f64::from(centre[2]) + reach),
            )?;
        let count = (x1 - x0 + 1).saturating_mul(z1 - z0 + 1);
        if count > MAX_QUERY_CELLS {
            return None;
        }
        let mut found = self.always.clone();
        if count as usize > self.cells.len() {
            // More query cells than filled ones: walk the filled cells.
            for (&(x, z), indices) in &self.cells {
                if (x0..=x1).contains(&x) && (z0..=z1).contains(&z) {
                    found.extend_from_slice(indices);
                }
            }
        } else {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if let Some(indices) = self.cells.get(&(x, z)) {
                        found.extend_from_slice(indices);
                    }
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        Some(found)
    }

    /// The records every query evaluates and those of each cell, by the name
    /// of their index.
    #[cfg(test)]
    pub(crate) fn filed(
        &self,
        name: impl Fn(u32) -> u64,
    ) -> BTreeMap<Option<(i64, i64)>, Vec<u64>> {
        let named = |indices: &[u32]| {
            let mut names: Vec<_> = indices.iter().map(|&index| name(index)).collect();
            names.sort_unstable();
            names
        };
        let cells = self.cells.iter();
        let mut filed: BTreeMap<_, _> = cells.map(|(&at, i)| (Some(at), named(i))).collect();
        filed.insert(None, named(&self.always));
        filed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator for the differential tests.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 32) as u32
        }

        fn float(&mut self, low: f32, high: f32) -> f32 {
            low + (high - low) * (self.next() as f32 / u32::MAX as f32)
        }
    }

    fn may_reach(reach: Reach, centre: [f32; 3], radius: f32) -> bool {
        match reach {
            Reach::Never => false,
            Reach::Always => true,
            Reach::Sphere { centre: c, extra } => {
                let d = (0..3)
                    .map(|axis| (f64::from(c[axis]) - f64::from(centre[axis])).powi(2))
                    .sum::<f64>()
                    .sqrt();
                // The exact tests answer "out of range" only past this.
                d.is_nan() || d <= f64::from(radius) + f64::from(extra) + 1e-3
            }
        }
    }

    fn random_reaches(rng: &mut Lcg, count: usize) -> Vec<Reach> {
        (0..count)
            .map(|_| match rng.next() % 10 {
                0 => Reach::Never,
                1 => Reach::Always,
                2 => Reach::Sphere {
                    centre: [f32::NAN, 0.0, 10.0],
                    extra: 0.0,
                },
                3 => Reach::Sphere {
                    centre: [rng.float(0.0, 4096.0), 0.0, rng.float(0.0, 4096.0)],
                    extra: 50.0,
                },
                _ => Reach::Sphere {
                    centre: [
                        rng.float(-100.0, 4200.0),
                        rng.float(-10.0, 60.0),
                        rng.float(-100.0, 4200.0),
                    ],
                    extra: if rng.next() % 2 == 0 { 0.0 } else { 0.9 },
                },
            })
            .collect()
    }

    #[test]
    fn a_grid_edited_in_place_equals_one_built_afresh() {
        let mut rng = Lcg(11);
        let mut reaches = random_reaches(&mut rng, 300);
        let mut grid = SpatialGrid::new(reaches.iter().copied());
        for new in random_reaches(&mut rng, 300) {
            let index = rng.next() as usize % reaches.len();
            grid.remove(index, reaches[index]);
            grid.insert(index, new);
            reaches[index] = new;
        }
        let fresh = SpatialGrid::new(reaches);
        let filed = |grid: &SpatialGrid| grid.filed(u64::from);
        assert_eq!(filed(&grid), filed(&fresh));
    }

    #[test]
    fn grids_keep_every_record_a_query_may_reach_in_order() {
        let mut rng = Lcg(7);
        let reaches = random_reaches(&mut rng, 3000);
        let grid = SpatialGrid::new(reaches.iter().copied());
        for _ in 0..500 {
            let centre = [
                rng.float(-200.0, 4300.0),
                rng.float(-10.0, 60.0),
                rng.float(-200.0, 4300.0),
            ];
            let radius = match rng.next() % 4 {
                0 => 0.0,
                1 => rng.float(0.0, 8.0),
                2 => rng.float(0.0, 100.0),
                _ => rng.float(0.0, 5000.0),
            };
            let narrowed = grid.candidates(centre, radius);
            let all = narrowed.is_none();
            let found = narrowed.unwrap_or_else(|| (0..reaches.len() as u32).collect());
            assert!(found.windows(2).all(|pair| pair[0] < pair[1]));
            for (index, &reach) in reaches.iter().enumerate() {
                if may_reach(reach, centre, radius) {
                    assert!(
                        found.binary_search(&(index as u32)).is_ok(),
                        "record {index} {reach:?} missing for {centre:?} r {radius}"
                    );
                }
                if reach == Reach::Never && !all {
                    assert!(found.binary_search(&(index as u32)).is_err());
                }
            }
        }
    }

    #[test]
    fn huge_queries_evaluate_everything() {
        let grid = SpatialGrid::new([Reach::Sphere {
            centre: [1.0, 0.0, 1.0],
            extra: 0.0,
        }]);
        assert_eq!(grid.candidates([0.0; 3], 1e9), None);
        assert_eq!(grid.candidates([f32::NAN, 0.0, 0.0], 1.0), None);
    }

    #[test]
    fn an_extreme_finite_span_falls_back_without_wrapping() {
        let large = 2.0_f32.powi(66);
        let grid = SpatialGrid::new([Reach::Always]);
        assert_eq!(grid.candidates([0.0; 3], large), None);
        let unbounded = SpatialGrid::new([Reach::Sphere {
            centre: [0.0; 3],
            extra: large,
        }]);
        assert_eq!(unbounded.candidates([0.0; 3], 0.0), Some(vec![0]));
    }

    #[test]
    fn a_non_finite_height_cannot_be_pruned_by_horizontal_distance() {
        let grid = SpatialGrid::new([Reach::Sphere {
            centre: [800.0, f32::NAN, 800.0],
            extra: 0.0,
        }]);
        assert_eq!(grid.candidates([0.0; 3], 1.0), Some(vec![0]));
    }
}
