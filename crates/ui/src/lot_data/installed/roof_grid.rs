//! Saved roof construction geometry shared by the roof passes.

use anyhow::{ensure, Result};
use oh_formats::lot;

/// The native half-metre roof elevation grid in lot-local coordinates.
pub(super) struct RoofSurfaceGrid {
    pub min: [usize; 2],
    pub max: [usize; 2],
    profile: Profile,
    base: f32,
    pitch: f32,
}

enum Profile {
    Hipped,
    Gable { span_axis: usize },
    HalfHipped { cut_axis: usize, increasing: bool },
}

impl RoofSurfaceGrid {
    pub(super) fn new(
        lot: [u32; 2],
        p: &lot::RoofPiece,
        kind: u32,
        base: f32,
    ) -> Result<Option<Self>> {
        ensure!(
            base.is_finite() && p.height.is_finite(),
            "invalid roof height"
        );
        let raw_span: [f32; 2] = std::array::from_fn(|a| (p.end[a] - p.start[a]).abs());
        let short = usize::from(raw_span[0] > raw_span[1]);
        let profile = match kind {
            5 => Profile::Hipped,
            1 if raw_span[0] != raw_span[1] => Profile::Gable { span_axis: short },
            6 if raw_span[0] != raw_span[1] => Profile::HalfHipped {
                cut_axis: short,
                increasing: p.end[short] >= p.start[short],
            },
            // Square directional roofs get their orientation from the roof manager.
            _ => return Ok(None),
        };
        let size = lot.map(|n| n as usize * 2);
        let mut min = [0; 2];
        let mut max = [0; 2];
        for a in 0..2 {
            let first = p.start[a].min(p.end[a]) * 2.;
            let last = p.start[a].max(p.end[a]) * 2.;
            if first.fract() != 0.
                || last.fract() != 0.
                || first < 0.
                || last > size[a] as f32
                || last <= first
            {
                return Ok(None);
            }
            let cut = kind == 6 && a == short;
            let increasing = p.end[a] >= p.start[a];
            // The half-hipped grid is sliced from a doubled *unclipped*
            // hipped grid. Edge-clipped or fractional spans need its full
            // copy offset, which only integral unclipped pieces establish.
            if kind == 6 && (raw_span[a].fract() != 0. || first == 0. || last == size[a] as f32) {
                return Ok(None);
            }
            min[a] = (first as usize).saturating_sub(usize::from(!cut || increasing));
            max[a] = (last as usize + usize::from(!cut || !increasing)).min(size[a]);
        }
        Ok(Some(Self {
            min,
            max,
            base,
            pitch: p.height,
            profile,
        }))
    }

    /// Local indices are inclusive on the high corner, as in the original grid.
    pub(super) fn vertex(&self, x: usize, z: usize) -> [f32; 3] {
        let span: [usize; 2] = std::array::from_fn(|a| self.max[a] - self.min[a]);
        let coords = [x, z];
        let mut edge: [usize; 2] = std::array::from_fn(|a| coords[a].min(span[a] - coords[a]));
        let height = match self.profile {
            Profile::Hipped => edge[0].min(edge[1]),
            Profile::Gable { span_axis } => edge[span_axis],
            Profile::HalfHipped {
                cut_axis: a,
                increasing,
            } => {
                edge[a] = if increasing {
                    coords[a]
                } else {
                    span[a] - coords[a]
                };
                edge[0].min(edge[1])
            }
        };
        let correction = if self.pitch < 0.499 {
            0.5 - self.pitch
        } else {
            0.
        };
        [
            (self.min[0] + x) as f32 * 0.5,
            self.base + (height as f32 * self.pitch - 0.42) + correction,
            (self.min[1] + z) as f32 * 0.5,
        ]
    }

    /// The alternating diagonal used by the native roof surface query.
    /// The first triangle starts and ends on that diagonal.
    pub(super) fn cell_triangles(&self, x: usize, z: usize) -> [[[usize; 2]; 3]; 2] {
        let [a, b, c, d] = [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]];
        if (x + z) & 1 == 0 {
            [[a, b, c], [a, c, d]]
        } else {
            [[d, a, b], [b, c, d]]
        }
    }
}
