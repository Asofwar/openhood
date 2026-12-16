//! Highest point of a roof piece in the frame of its lot.

use crate::roof_surface::{RoofShape, SurfaceGrid, EAVE_DROP, PAGODA_OVERHANG};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// Very small mansards are built as their untruncated counterparts. For a
/// diamond, the shorter side is the distance between two adjacent tips of
/// the outline after extending each tip by one metre.
pub(in crate::saved_native_reader) fn constructed_kind(shape: RoofShape) -> u32 {
    let [x, z] = [0, 1].map(|i| (shape.end[i] - shape.start[i]).abs());
    match shape.kind {
        4 | 27 if x.min(z) < 7. => {
            if shape.kind == 4 {
                5
            } else {
                21
            }
        }
        17 | 28 if (x - z).abs() * 0.5 + 1. < 7.021_067_6 * std::f32::consts::FRAC_1_SQRT_2 => {
            if shape.kind == 17 {
                13
            } else {
                26
            }
        }
        29 | 30 if x.max(z) < 9. => {
            if shape.kind == 29 {
                22
            } else {
                9
            }
        }
        kind => kind,
    }
}

fn round_peak(shape: RoofShape, base: f32, lot: [f32; 2]) -> f32 {
    let octagon = matches!(shape.kind, 9 | 22);
    let reach = if shape.kind == 22 {
        PAGODA_OVERHANG
    } else {
        0.5
    };
    let mut limit = f32::MAX;
    let [x, z] = [0, 1].map(|axis| {
        let (a, b) = (shape.start[axis], shape.end[axis]);
        let low = (a.min(b) - reach).max(0.);
        let high = (a.max(b) + reach).min(lot[axis]);
        // Only the octagonal outline moves its centre when clipped.
        let centre = if octagon { low + high } else { a + b } * 0.5;
        limit = limit.min(centre).min(lot[axis] - centre);
        f64::from(high - low)
    });
    let radius = (((x * x + z * z).sqrt() * 0.5) as f32).min(limit);
    let rise = if shape.kind == 8 { 1. } else { shape.rise };
    let factor = if octagon { 1.4_f32 } else { 1. };
    (f64::from(base) + f64::from(radius) * f64::from(rise) * f64::from(factor)) as f32
}

pub(in crate::saved_native_reader) fn height(
    mut shape: RoofShape,
    base: f32,
    lot: [f32; 2],
    profiles: Option<&Profiles>,
) -> Option<f32> {
    let kind = constructed_kind(shape);
    shape.kind = match kind {
        7..=9 | 22 => return Some(round_peak(RoofShape { kind, ..shape }, base, lot)),
        29 | 30 => return Some(base + 3.),
        // Pagodas share the linear grids but supply their own rise curves.
        18 => 1,
        19 => 2,
        20 => 3,
        4 | 21 | 27 => 5,
        23 => 10,
        24 => 11,
        25 => 12,
        17 | 26 | 28 => 13,
        _ => kind,
    };
    if matches!(kind, 4 | 17 | 27 | 28) {
        shape.rise = 0.5;
    }
    let grid = if matches!(kind, 18..=21 | 27) {
        SurfaceGrid::rectangular(shape, base, lot, PAGODA_OVERHANG)?
    } else {
        SurfaceGrid::new(shape, base, lot)?
    };
    let [x, z] = grid.cells;
    let centre = [(x + 1) / 2, (z + 1) / 2];
    let half = centre[0].min(centre[1]);
    let steps = match kind {
        3 | 12 => grid.cells[1 - grid.ridge] as f32,
        4 => (half - 1).clamp(1, 7) as f32,
        17 => (half - 2).clamp(1, 8) as f32 * 1.19,
        // A half hip has its ridge cut at one edge. Its peak can lie beyond
        // the centre of the cut footprint.
        6 | 14 => centre[0].max(centre[1]).min(x.min(z)) as f32,
        18 | 19 | 23 | 24 => {
            let n = grid.cells[1 - grid.ridge] + 1;
            let sample = if matches!(kind, 19 | 24) {
                (n / 2) as f32 / ((n + 1) / 2) as f32
            } else {
                1.
            };
            n as f32 * 0.5 * profiles?.sample("PagodaGableCurves", sample)?
        }
        20 | 25 => {
            grid.cells[1 - grid.ridge] as f32 * profiles?.sample("PagodaHalfGableCurves", 1.)?
        }
        21 | 26 => {
            let steps =
                (x.min(z) + 1) as f32 * 0.5 * profiles?.sample("PagodaHippedCenterCurves", 1.)?;
            return Some(grid.elevation(steps, 0.));
        }
        27 | 28 => profiles?.mansard(centre, grid.diagonal)?,
        _ => return Some(grid.height(centre)),
    };
    Some(grid.elevation(steps, EAVE_DROP))
}

/// Only curved pieces need the profiles, shared across every roof on a lot.
pub(in crate::saved_native_reader) struct Profiles(BTreeMap<String, oh_audio::ResponseCurve>);

impl Profiles {
    pub(in crate::saved_native_reader) fn load(ordinal: u32) -> Result<Self> {
        let ini = crate::object_factory::saved_or_catalog(oh_dbpf::Tgi {
            type_id: crate::clouds::SKY_INI_TYPE,
            group: 0,
            instance: crate::clouds::ini_instance("Roofs"),
        })?
        .context("missing roof profiles")?;
        Ok(Self::parse(std::str::from_utf8(&ini)?, ordinal))
    }

    pub(super) fn parse(ini: &str, ordinal: u32) -> Self {
        let mut selected = BTreeMap::new();
        let mut section = "";
        let mut index = 0;
        for line in ini.trim_start_matches('\u{feff}').lines() {
            let line = line.split(';').next().unwrap_or_default().trim();
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = name.trim();
                index = 0;
            } else if let Some((_, value)) = line.split_once('=') {
                // The selected ordinal is clamped to each section's last entry.
                if index <= ordinal {
                    selected.insert(section, value);
                }
                index += 1;
            }
        }
        Self(
            selected
                .into_iter()
                .filter_map(|(section, value)| {
                    let samples = value
                        .split(['(', ')', ',', ' ', '\t'])
                        .filter(|s| !s.is_empty())
                        .map(str::parse)
                        .collect::<Result<Vec<f32>, _>>()
                        .ok()?;
                    Some((
                        section.to_ascii_lowercase(),
                        oh_audio::ResponseCurve::new(&samples)?,
                    ))
                })
                .collect(),
        )
    }

    pub(in crate::saved_native_reader) fn sample(&self, section: &str, t: f32) -> Option<f32> {
        Some(self.0.get(&section.to_ascii_lowercase())?.evaluate(t))
    }

    fn mansard(&self, [x, z]: [i32; 2], diagonal: bool) -> Option<f32> {
        let (limit, scale) = if diagonal {
            (8, (EAVE_DROP + 3.15) * (1. / 3.) * 8.4)
        } else {
            (9, 7.4)
        };
        let i = x.min(z).min(limit);
        let t = i as f32 / limit as f32;
        let span = limit - i;
        let distance = (x - z).abs();
        let centre = self.sample("PagodaMansardCenterCurves", t)? * scale;
        if distance >= span {
            return Some(centre);
        }
        let corner = self.sample("PagodaMansardCornerCurves", t)? * scale;
        let weight = (1. - distance as f32 / span as f32).powi(2);
        Some(centre * (1. - weight) + corner * weight)
    }
}
