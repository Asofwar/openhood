//! Catalog curves are selected independently for each part of a pagoda.

use super::grid::EAVE_DROP;
use oh_dbpf::Tgi;
use std::{collections::BTreeMap, sync::Arc};

const SECTIONS: [&str; 10] = [
    "PagodaGableCurves",
    "PagodaHalfGableCurves",
    "PagodaHippedCenterCurves",
    "PagodaHippedCornerCurves",
    "PagodaMansardCenterCurves",
    "PagodaMansardCornerCurves",
    "PagodaOctagonalCenterCurves",
    "PagodaOctagonalCornerCurves",
    "PagodaOctagonalMansardCenterCurves",
    "PagodaOctagonalMansardCornerCurves",
];

#[derive(Debug)]
struct Curve(Vec<[f32; 2]>);

impl Curve {
    fn parse(value: &str) -> Option<Self> {
        let mut numbers = value
            .split(['(', ')', ',', ' ', '\t'])
            .filter(|token| !token.is_empty())
            .map(|token| token.parse::<f32>().ok().filter(|v| v.is_finite()));
        let mut pairs = Vec::new();
        while let Some(x) = numbers.next() {
            let x = x?;
            let y = numbers.next()??;
            if pairs.last().is_some_and(|[previous, _]| *previous > x) {
                return None;
            }
            pairs.push([x, y]);
        }
        (pairs.len() >= 2).then_some(Self(pairs))
    }

    fn sample(&self, t: f32) -> f32 {
        let index = self.0.partition_point(|p| p[0] <= t);
        let Some(&[right, high]) = self.0.get(index) else {
            return self.0[self.0.len() - 1][1];
        };
        if index == 0 {
            return high;
        }
        let [left, low] = self.0[index - 1];
        low + (t - left) * (high - low) / (right - left)
    }
}

/// Parsed roof profiles. Clones share all authored curves so changes can
/// be projected against the initial mesh without another catalog read.
#[derive(Clone, Debug)]
pub struct Profiles {
    ordinal: u32,
    curves: Arc<BTreeMap<&'static str, Vec<Option<Curve>>>>,
}

impl Profiles {
    /// Installation resource named Roofs, in the main INI group.
    pub fn key() -> Tgi {
        let instance = b"roofs"
            .iter()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(*byte)
            });
        Tgi {
            type_id: 0x1f88_6ead,
            group: 0,
            instance,
        }
    }

    /// Read the case-insensitive sections in file order. Malformed
    /// entries retain their ordinal and cannot shift later choices.
    pub fn parse(ini: &str, ordinal: u32) -> Self {
        let mut curves = BTreeMap::<_, Vec<Option<Curve>>>::new();
        let mut section = None;
        for line in ini.trim_start_matches('\u{feff}').lines() {
            let line = line.split(';').next().unwrap_or_default().trim();
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = SECTIONS
                    .into_iter()
                    .find(|s| s.eq_ignore_ascii_case(name.trim()));
            } else if let (Some(name), Some((_, value))) = (section, line.split_once('=')) {
                curves.entry(name).or_default().push(Curve::parse(value));
            }
        }
        Self {
            ordinal,
            curves: Arc::new(curves),
        }
    }

    /// Select a different profile without reparsing the resource.
    pub fn select(&self, ordinal: u32) -> Self {
        Self {
            ordinal,
            curves: Arc::clone(&self.curves),
        }
    }

    pub(super) fn sample(&self, section: &str, t: f32) -> Option<f32> {
        let variants = self.curves.get(section)?;
        let curve = variants
            .get(self.ordinal as usize)
            .or_else(|| variants.last())?;
        Some(curve.as_ref()?.sample(t))
    }

    pub(super) fn mansard(&self, [x, z]: [i32; 2], diagonal: bool) -> Option<f32> {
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
