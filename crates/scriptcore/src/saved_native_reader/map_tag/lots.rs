//! Lot bounds use the unpadded building rectangle, used floor vertices and roof peaks.

use super::{transformed, Bounds};
use crate::roof_surface::RoofShape;
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{
        self,
        floors::{self, HeightGrid, PatternLayer},
    },
    types,
};
use std::borrow::Cow;

pub(in crate::saved_native_reader) mod peaks;
#[cfg(test)]
mod tests;

pub(super) fn bounds(package: &Package, id: u64, sea: Option<f32>) -> Result<Bounds> {
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: id,
    };
    let resource = |key| -> Result<Option<Cow<'_, [u8]>>> {
        package
            .entries()
            .iter()
            .find(|e| e.tgi == key)
            .map(|entry| Ok(package.read(entry)?))
            .transpose()
    };
    let description = resource(key(types::LDES))?.context("missing lot description")?;
    let desc = lot::parse_description(&description)?;
    let size = desc.dimensions.map(|value| value as f32);
    let floor_data = resource(floors::height_grid_key(id))?.context("missing floor heights")?;
    let grid = HeightGrid::parse(&floor_data)?;
    let patterns = resource(floors::floor_pattern_key(id))?;
    let patterns = patterns.as_deref().map(PatternLayer::parse).transpose()?;
    let elevations = floor_range(&desc, &grid, patterns.as_ref())?;

    let peak = roof_peak(package, id, &desc, &grid)?;
    let mut result = placed(desc.origin, desc.heading, size, elevations, peak);
    if (desc.class, desc.subtype) == (1, Some(0x50)) {
        result[0][1] = sea.unwrap_or(10.);
        result[1][1] = result[0][1] + 0.75;
    }
    Ok(result)
}

/// The building-height query and the map bounds use the same local peak.
pub(in crate::saved_native_reader) fn roof_peak(
    package: &Package,
    id: u64,
    desc: &lot::Description<'_>,
    grid: &HeightGrid<'_>,
) -> Result<Option<f32>> {
    let resource = |type_id| {
        crate::roof_volumes::saved_resource(
            package,
            Tgi {
                type_id,
                group: 0,
                instance: id,
            },
        )
    };
    let size = desc.dimensions.map(|d| d as f32);
    let mut roof_peak = None;
    if let Some(data) = resource(types::LOT_ROOF)? {
        let roof = lot::parse_roof(&data)?;
        if !roof.pieces.is_empty() {
            let data = resource(types::LOT_KEYS)?.context("missing lot construction keys")?;
            let keys = lot::parse_key_table(&data)?;
            let mut profiles = None;
            for piece in roof.pieces {
                let key = keys
                    .keys
                    .get(&piece.shape_ref)
                    .filter(|key| key.type_id == types::ROOF_STYLE)
                    .context("missing roof style key")?;
                let (kind, _) = crate::roof_volumes::read_style(package, *key)?
                    .context("missing roof style")?;
                if !matches!(kind, 1..=14 | 17..=30) {
                    continue;
                }
                let layer = piece.floors[0]
                    .checked_sub(desc.level_range[0])
                    .and_then(|v| u32::try_from(v).ok())
                    .context("invalid roof level")?;
                let base = grid
                    .height(piece.start.map(f32::floor), layer)
                    .context("invalid roof base")? as f32;
                let shape = RoofShape {
                    kind,
                    start: piece.start,
                    end: piece.end,
                    rise: piece.height,
                    square_ridge_x: roof.square_ridge_x,
                };
                if matches!(kind, 18..=21 | 23..=28) && profiles.is_none() {
                    profiles = Some(peaks::load_profiles(roof.pagoda_curve)?);
                }
                let peak = peaks::height(shape, base, size, profiles.as_ref())
                    .context("unresolved roof peak")?;
                roof_peak = Some(peak.max(roof_peak.unwrap_or(f32::MIN)));
            }
        }
    }
    Ok(roof_peak)
}

fn floor_range(
    desc: &lot::Description<'_>,
    heights: &HeightGrid<'_>,
    patterns: Option<&PatternLayer<'_>>,
) -> Result<[f32; 2]> {
    let [width, depth, layers] = heights.dimensions();
    let [low, high] = desc.level_range;
    ensure!(
        desc.dimensions == [width - 1, depth - 1]
            && i64::from(high) - i64::from(low) + 1 == i64::from(layers),
        "inconsistent floor dimensions"
    );
    let initial = heights
        .vertex([0, 0], 0)
        .context("invalid first elevation")?;
    let mut range = [initial; 2];
    for layer in 0..layers {
        let mut include = |x, z| -> Result<()> {
            let value = heights
                .vertex([x, z], layer)
                .context("invalid floor sample")?;
            range[0] = range[0].min(value);
            range[1] = range[1].max(value);
            Ok(())
        };
        let Some(patterns) =
            patterns.filter(|_| low != high && i64::from(low) + i64::from(layer) != 0)
        else {
            for x in 0..width {
                for z in 0..depth {
                    include(x, z)?;
                }
            }
            continue;
        };
        let [tile_width, tile_depth, _] = patterns.dimensions();
        for x in 0..width - 1 {
            for z in 0..depth - 1 {
                if patterns
                    .tile([x, z], layer)
                    .context("missing floor pattern")?
                    == [0; 4]
                {
                    continue;
                }
                // The row advance precedes the diagonal. On the last pattern
                // row the same-column neighbour takes the diagonal's place.
                include(x, z)?;
                let next_x = if x + 1 < tile_width {
                    include(x + 1, z)?;
                    x + 1
                } else {
                    x
                };
                if z + 1 < tile_depth {
                    include(next_x, z + 1)?;
                }
            }
        }
    }
    Ok(range)
}

/// The presence of any roof triggers a second alignment in the lot frame,
/// even when the top occupied floor is higher than the roof.
fn placed(
    [x, y, z]: [f32; 3],
    heading: f32,
    [w, d]: [f32; 2],
    [bottom, top]: [f32; 2],
    roof: Option<f32>,
) -> Bounds {
    let (s, c) = f64::from(heading).sin_cos();
    let (s, c) = (s as f32, c as f32);
    let world = |[u, v, w]: [f32; 3]| [u * c + w * s + x, v + y, w * c - u * s + z];
    let result = transformed([[0., bottom, 0.], [w, top, d]], world);
    let Some(peak) = roof else {
        return result;
    };

    let local = |[a, b, h]: [f32; 3]| {
        [
            a * c - h * s + (-x * c + z * s),
            b - y,
            h * c + a * s + (-z * c - x * s),
        ]
    };
    let mut area = transformed(result, local);
    area[0][1] = result[0][1] - y;
    area[1][1] = (result[1][1] - y).max(peak);
    transformed(area, world)
}
