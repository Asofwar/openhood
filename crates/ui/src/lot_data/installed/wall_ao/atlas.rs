use std::collections::BTreeMap;

use glam::Vec2;

const WIDTH: usize = 1024;
pub(super) const ROW_HEIGHT: usize = 13;

/// One wall in the directional registration order used by the solver.
#[derive(Clone, Copy, Debug)]
pub(super) struct Run {
    pub(super) cell: [i32; 2],
    pub(super) direction: usize,
    pub(super) steps: u32,
    pub(super) mask: u8,
}

impl Run {
    pub(super) fn width(&self) -> usize {
        self.steps as usize * if self.direction < 4 { 4 } else { 5 } + 1
    }

    /// Face endpoints and its outward normal in lot-local X/Z. LightingWall
    /// offsets the two faces of a real partition off the same grid line.
    pub(super) fn geometry(&self) -> ([[f32; 2]; 2], [f32; 2]) {
        const DIAG: f32 = std::f32::consts::FRAC_1_SQRT_2;
        let (offset, step, normal) = match self.direction {
            0 => ([0., 0.05], [1., 0.], [0., 1.]),
            1 => ([0., 0.95], [1., 0.], [0., -1.]),
            2 => ([0.95, 0.], [0., 1.], [-1., 0.]),
            3 => ([0.05, 0.], [0., 1.], [1., 0.]),
            4 => ([0., 0.9647], [1., -1.], [-DIAG, -DIAG]),
            5 => ([0.0353, 1.], [1., -1.], [DIAG, DIAG]),
            6 => ([0.0353, 0.], [1., 1.], [DIAG, -DIAG]),
            7 => ([0., 0.0353], [1., 1.], [-DIAG, DIAG]),
            _ => unreachable!("invalid wall direction"),
        };
        let start = Vec2::from_array(self.cell.map(|p| p as f32)) + Vec2::from_array(offset);
        let end = start + Vec2::from_array(step) * self.steps as f32;
        ([start.to_array(), end.to_array()], normal)
    }
}

/// Coalesces directional cells whose entire seven-bit wall mask agrees.
pub(super) fn runs(
    mut cells: BTreeMap<(usize, i32, i32), u8>,
    [width,depth]: [u32; 2],
) -> Vec<Run> {
    let mut result = Vec::new();
    for direction in [0, 1, 3, 2, 6, 7, 4, 5] {
        let dx = i32::from(direction != 2 && direction != 3);
        let dz = match direction { 0|1 => 0, 4|5 => -1, _ => 1 };
        for row in 0..depth as i32 {
            let z = if dz > 0 { row } else { depth as i32 - 1 - row };
            for x in 0..width as i32 {
                let Some(mask) = cells.remove(&(direction, x, z)) else { continue; };
                let (mut u, mut v) = (x + dx, z + dz);
                let mut steps = 1;
                while cells.get(&(direction, u, v)) == Some(&mask) {
                    cells.remove(&(direction, u, v));
                    steps += 1;
                    u += dx;
                    v += dz;
                }
                result.push(Run { cell: [x,z], direction, steps, mask });
            }
        }
    }
    result
}

pub(in crate::lot_data) struct WallMap {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<u8>,
    pub(super) strips: Vec<Strip>,
}

pub(super) struct Strip {
    pub(super) run: Run,
    pub(super) origin: [usize; 2],
}

impl WallMap {
    pub(super) fn allocate(runs: &[Run]) -> Option<Self> {
        // Native target sizing includes every exterior LightingWall. The
        // rectangle allocations themselves are restricted to AOMapped walls.
        let area: usize = runs.iter().map(Run::width).sum::<usize>() * ROW_HEIGHT;
        let desired = (area + area / 2) / WIDTH;
        let height = desired.clamp(32,512).next_power_of_two();
        let mut used = vec![0usize; height / ROW_HEIGHT];
        let mut strips = Vec::new();
        for &run in runs {
            if run.mask & 8 == 0 {
                // The native writer also visits nonmapped surfaces, with the
                // default single texel rectangle at the origin.
                return None;
            }
            let w = run.width();
            let row = used.iter().position(|&n| n + w <= WIDTH)?;
            let origin = [used[row], row * ROW_HEIGHT];
            used[row] += w;
            strips.push(Strip { run, origin });
        }
        Some(Self { width: WIDTH as u32, height: height as u32, texels: vec![255; WIDTH*height], strips })
    }

    /// Commits a calculated wall rectangle in atlas row order.
    pub(super) fn write(&mut self, slot: usize, pixels: &[u8]) -> Option<()> {
        let strip = self.strips.get(slot)?;
        let [x,y] = strip.origin;
        let w = strip.run.width();
        if pixels.len() != w * ROW_HEIGHT { return None; }
        for (row, src) in pixels.chunks_exact(w).enumerate() {
            let dst = (y + row)*WIDTH + x;
            self.texels[dst..dst+w].copy_from_slice(src);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_directed_runs_into_precleared_thirteen_texel_rows() {
        let cells = BTreeMap::from([((0,0,2),15),((0,1,2),15),((0,2,2),11),((6,0,0),15)]);
        let runs = runs(cells, [3,3]);
        assert_eq!(runs.iter().map(Run::width).collect::<Vec<_>>(), [9,5,6]);
        let mut map = WallMap::allocate(&runs).unwrap();
        assert_eq!([map.width, map.height], [1024,32]);
        assert_eq!(map.strips[2].origin,[14,0]);
        let pixels = vec![127;6*ROW_HEIGHT];
        map.write(2,&pixels).unwrap();
        assert_eq!(map.texels[14..20], [127;6]);
        assert_eq!(map.texels[12*WIDTH+20],255);
        assert_eq!(map.texels.iter().filter(|v| **v==127).count(),6*ROW_HEIGHT);
    }
}
