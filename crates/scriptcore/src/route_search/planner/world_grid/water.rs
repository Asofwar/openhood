//! Water coverage, boat clearances and connected water regions.

use oh_formats::{world_bounds::WorldBounds, world_heightmap::WorldHeightmap};

use super::{axis, WorldGrid, SHORE};
use crate::route_plan::Unsupported;

const UNLABELLED: u8 = 128;
const HOUSEBOATS: u8 = 4 | 8 | 16;

pub(super) struct WaterMap<'a> {
    pub(super) extents: [f32; 4],
    pub(super) sea: f32,
    pub(super) bounds: &'a WorldBounds,
    pub(super) heights: &'a WorldHeightmap,
}

impl WaterMap<'_> {
    pub(super) fn covers(&self, [x, z]: [f32; 2]) -> bool {
        let [x0, z0, x1, z1] = self.extents;
        x >= x0 && z >= z0 && x < x1 && z < z1 + self.heights.spacing()
    }

    pub(super) fn wading(
        &self,
        point: [f32; 2],
        world_type: i32,
        on_lot: bool,
        terrain_normal: impl FnOnce() -> Result<f32, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if !self.covers(point) {
            // The default up vector passes the slope test, but a type-four
            // world also requires the point to be inside the world.
            return Ok(world_type != 4);
        }
        // Both lot normals (level and inclined) have Y greater than 0.7.
        // The lot also takes priority over a restrictive boundary mask.
        if on_lot {
            return Ok(true);
        }
        let normal = terrain_normal()?;
        let [x, z] = point;
        let excluded = world_type == 4
            && x >= 0.
            && z >= 0.
            && self
                .bounds
                .value([x.floor() as usize, z.floor() as usize])
                .is_some_and(|value| value >= 128);
        Ok(normal > 0.7 && !excluded)
    }

    /// Accumulate restrictions at metre centres. A single dry or forbidden
    /// sample closes the whole cell but does not erase flags from other samples.
    pub(super) fn scan(
        &self,
        on_lot: impl Fn([f32; 2]) -> bool,
        in_pond: impl Fn([f32; 2]) -> Result<bool, Unsupported>,
        low_bridge: impl Fn([f32; 2]) -> Result<bool, Unsupported>,
    ) -> Result<WorldGrid, Unsupported> {
        let [x0, z0, x1, z1] = self.extents;
        let [columns, rows] = self.bounds.dimensions();
        if !self.extents.into_iter().all(f32::is_finite)
            || !self.sea.is_finite()
            || self.heights.spacing() != 1.
            || self.heights.dimensions() != [columns + 1, rows + 1]
            || x1 != (f64::from(x0) + columns as f64) as f32
            || z1 != (f64::from(z0) + rows as f64) as f32
        {
            return Err(Unsupported);
        }
        let width = axis(f64::from(x1) - f64::from(x0)) + 1;
        let height = axis(f64::from(z1) - f64::from(z0));
        let count = width.checked_mul(height).ok_or(Unsupported)?;
        if width <= 1
            || height == 0
            || width as usize != columns / 4 + 1
            || height as usize != rows / 4
        {
            return Err(Unsupported);
        }
        let mut cells = vec![[UNLABELLED, 0]; count as usize];
        for row in cells.chunks_exact_mut(width as usize) {
            row[width as usize - 1] = [0, 0];
        }
        for column in 0..columns {
            let x = x0 + column as f32 + 0.5;
            let ix = axis(f64::from(x));
            for row in 0..rows {
                let z = z0 + row as f32 + 0.5;
                // Construction uses absolute metres. Position queries subtract
                // the world origin before computing the same flat index.
                let index = axis(f64::from(z)).wrapping_mul(width).wrapping_add(ix);
                let Some([region, flags]) = cells.get_mut(index as usize) else {
                    continue;
                };
                let lot = on_lot([x, z]);
                if !lot
                    && x >= 0.
                    && z >= 0.
                    && self.bounds.value([x.floor() as usize, z.floor() as usize]) == Some(255)
                {
                    *region = 0;
                    continue;
                }
                let ground = self.heights.routing_height(x, z).unwrap_or(-100.);
                if ground > self.sea {
                    if !in_pond([x, z])? {
                        *region = 0;
                    }
                } else {
                    let depth = self.sea - ground;
                    if depth < 0.75 {
                        *flags |= 2;
                    }
                    if depth < 1.5 || low_bridge([x, z])? {
                        *flags |= HOUSEBOATS;
                    }
                }
                *flags |= u8::from(lot);
            }
        }
        Ok(WorldGrid {
            origin: [x0, z0],
            width,
            height,
            cells,
            ..Default::default()
        })
    }
}

/// The hash of the name of Egypt.
const EGYPT: i32 = 0x0859_db48;
/// Outlines in Egypt that the original closes for boats and swimmers. They are
/// part of the game itself, no resource of the world has them.
const EGYPT_PLACES: [[[f32; 2]; 4]; 3] = [
    [[666., 1014.], [667., 1010.], [679., 1025.], [679., 1029.]],
    [
        [1827., 1171.],
        [1879., 1156.],
        [1907., 1207.],
        [1861., 1215.],
    ],
    [
        [1898., 1167.],
        [1912., 1150.],
        [1920., 1160.],
        [1909., 1176.],
    ],
];

impl WorldGrid {
    /// Remove the water of places that the game closes in the world of the name.
    pub(super) fn exclude_places(&mut self, world: i32, extents: [f32; 4]) {
        if world == EGYPT {
            for outline in &EGYPT_PLACES {
                self.exclude(extents, outline);
            }
        }
    }

    /// Remove water under a world object before numbering the remaining regions.
    pub(super) fn exclude(&mut self, extents: [f32; 4], polygon: &[[f32; 2]]) {
        let Some([x0, z0, x1, z1]) = super::bounds(polygon) else {
            return;
        };
        if (x1 - x0).max(z1 - z0) > 100.
            || x1 <= extents[0]
            || x0 >= extents[2]
            || z1 <= extents[1]
            || z0 >= extents[3]
        {
            return;
        }
        let clipped = [
            x0.max(extents[0]),
            z0.max(extents[1]),
            x1.min(extents[2]),
            z1.min(extents[3]),
        ];
        // The first square starts at a quarter of the clipped minimum.
        // Skip non-overlapping squares while preserving the rounded step.
        let starts = |min: f32, max: f32| {
            std::iter::successors(Some(min * 0.25), |&v| (v + 4. > v).then_some(v + 4.))
                .take_while(move |&v| v < max)
                .skip_while(move |&v| v + 4. <= min)
        };
        let rows: Vec<_> = starts(clipped[1], clipped[3]).collect();
        for x in starts(clipped[0], clipped[2]) {
            let ix = axis(f64::from(x + 2.));
            for &z in &rows {
                let cell = axis(f64::from(z + 2.))
                    .wrapping_mul(self.width)
                    .wrapping_add(ix);
                let square = [[x, z], [x, z + 4.], [x + 4., z + 4.], [x + 4., z]];
                if self.region(cell) == UNLABELLED
                    && super::overlap(polygon, clipped, &square, [x, z, x + 4., z + 4.])
                {
                    self.cells[cell as usize][0] = 0;
                }
            }
        }
    }

    /// Expand both clearances from the same input. Offsets address the flat
    /// grid, including the separator, and the end index reads as region zero.
    pub(super) fn widen(&mut self) {
        let w = self.width as i32;
        let adjacent = [-w, -1, 1, w, -w - 1, -w + 1, w - 1, w + 1];
        let outer = [
            -2 * w,
            -2 * w - 1,
            -2 * w + 1,
            -w - 2,
            -w + 2,
            -2,
            2,
            w - 2,
            w + 2,
            2 * w,
            2 * w - 1,
            2 * w + 1,
        ];
        let mut pending = Vec::new();
        for (i, &[region, flags]) in self.cells.iter().enumerate() {
            if matches!(region, 0 | SHORE) || flags & 4 != 0 {
                continue;
            }
            let blocked = |offset: i32, mask| {
                let j = (i as u32).wrapping_add_signed(offset) as usize;
                j == self.cells.len()
                    || self
                        .cells
                        .get(j)
                        .is_some_and(|&[other, f]| other != region || f & mask != 0)
            };
            if adjacent.iter().any(|&offset| blocked(offset, 4)) {
                pending.push((i, HOUSEBOATS));
            } else if outer.iter().any(|&offset| blocked(offset, 16)) {
                pending.push((i, 16));
            }
        }
        for (index, bits) in pending {
            self.cells[index][1] |= bits;
        }
    }

    /// Keep up to 126 numbered regions. The first smallest one loses its
    /// number when a new region would occupy the shoreline marker.
    pub(super) fn label_regions(&mut self) {
        self.sizes = vec![0; usize::from(SHORE) + 1];
        let mut regions = Vec::<Vec<usize>>::new();
        let mut runs = Vec::new();
        let mut seed = 0;
        while seed < self.cells.len() {
            if self.cells[seed][0] != UNLABELLED {
                seed += 2;
                continue;
            }
            runs.push(seed);
            while self
                .cells
                .get(seed)
                .is_some_and(|cell| cell[0] == UNLABELLED)
            {
                seed += 1;
            }
            seed += 2;

            let id = regions.len() as u8 + 1;
            let mut members = Vec::new();
            while let Some(first) = runs.pop() {
                self.fill_run(first, id, &mut members, &mut runs);
            }
            self.sizes[usize::from(id)] = members.len() as u32;
            regions.push(members);
            if id == SHORE {
                let smallest = regions
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, cells)| cells.len())
                    .unwrap()
                    .0;
                for cell in regions.swap_remove(smallest) {
                    self.cells[cell][0] = 0;
                }
                if let Some(kept) = regions.get(smallest) {
                    self.sizes[smallest + 1] = kept.len() as u32;
                    for &cell in kept {
                        self.cells[cell][0] = smallest as u8 + 1;
                    }
                }
            }
        }
    }

    fn fill_run(&mut self, first: usize, id: u8, members: &mut Vec<usize>, runs: &mut Vec<usize>) {
        let width = self.width as usize;
        let mut i = first;
        while self.cells.get(i).is_some_and(|cell| cell[0] == UNLABELLED) {
            self.cells[i][0] = id;
            members.push(i);
            for mut j in [i.checked_sub(width).filter(|&j| j != 0), Some(i + width)]
                .into_iter()
                .flatten()
            {
                if !self.cells.get(j).is_some_and(|cell| cell[0] == UNLABELLED) {
                    continue;
                }
                if i == first {
                    while j > 0 && self.cells[j - 1][0] != 0 {
                        j -= 1;
                    }
                } else if j > 0 && self.cells[j - 1][0] != 0 {
                    continue;
                }
                runs.push(j);
            }
            i += 1;
        }
    }
}
