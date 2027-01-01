//! One completed pointer stroke is installed as one lot edit. Height samples
//! and material layers have different resolutions and publication rules.

mod elevation;
mod paint;

use super::{bytes, lot, save_resource_scope, types, Arc, Context, Package, Reader, Result, Tgi};
use anyhow::ensure;
use oh_formats::objd::build::{self, TerrainBrush};
use std::collections::BTreeMap;

pub(crate) struct Stroke<'a> {
    pub(crate) tool: u32,
    pub(crate) key: Tgi,
    pub(crate) mode: u32,
    pub(crate) modifiers: u32,
    pub(crate) start: [f32; 3],
    pub(crate) end: [f32; 3],
    pub(crate) trail: &'a [[f32; 3]],
    pub(crate) width: Option<f32>,
    pub(crate) softness: Option<f32>,
    pub(crate) elapsed_ms: f32,
}

pub(in crate::saved_native_reader) struct TerrainChange {
    pub(in crate::saved_native_reader) lot: u64,
    change: Edit,
}

enum Edit {
    Height(elevation::Change),
    Paint(paint::Change),
}

type Coverage = BTreeMap<[u32; 2], f32>;

struct Ground {
    lot: u64,
    size: [u32; 2],
    layer: u32,
    base: f32,
}

fn key(id: u64, type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: id,
    }
}

fn product(tool: u32, key: Tgi) -> Result<TerrainBrush> {
    let expected = match tool {
        15 => build::SCULPT,
        18 => build::PAINT,
        23 => build::WATER,
        _ => anyhow::bail!("tool does not use a terrain brush"),
    };
    ensure!(key.type_id == expected, "wrong terrain product");
    let data = crate::resources::read_installed_resource(key)?;
    Ok(build::terrain_brush(expected, &data)?)
}

pub(crate) fn brush(tool: u32, key: Tgi) -> Option<TerrainBrush> {
    product(tool, key).ok()
}

pub(crate) fn brush_ready(tool: u32, key: Tgi) -> bool {
    brush(tool, key).is_some()
}

/// How far a point at the border stays inside the lot, so that the rounding of
/// world coordinates does not put it beside a turned lot.
const BORDER: f32 = 0.001;

/// The point of the ground of a lot that is nearest to a world point.
pub(crate) fn on_ground(lot: u64, [x, _, z]: [f32; 3]) -> Option<[f32; 3]> {
    use crate::route_search::world_lot::{LotPoint, LotView};
    let package = save_resource_scope::active_package().ok()??;
    let view = LotView::read(&package, lot)?;
    let [x, z] = view.inset_world_xz([x, z], BORDER);
    let local = view.local([x, 0., z]);
    let y = view.floor(local, 0).ok()? as f32;
    let [_, y, _] = view.world_point(LotPoint { y, ..local });
    Some([x, y, z])
}

impl TerrainChange {
    pub(in crate::saved_native_reader) fn prepare(
        reader: &mut Reader,
        id: u64,
        stroke: Stroke<'_>,
    ) -> Result<Option<Self>> {
        let package = save_resource_scope::active_package()?.context("no active lot package")?;
        let raw = bytes(&package, key(id, types::LDES))?.context("missing lot")?;
        let desc = lot::parse_description(&raw)?;
        let [lowest, highest] = desc.level_range;
        ensure!((lowest..=highest).contains(&0), "lot has no ground");
        let ground = Ground {
            lot: id,
            size: desc.dimensions,
            layer: u32::try_from(-i64::from(lowest))?,
            base: desc.origin[1],
        };
        let plot = reader
            .routing
            .as_ref()
            .and_then(|r| r.lots.iter().find(|l| l.id() == id))
            .context("missing lot transform")?;
        let local = |point: [f32; 3]| {
            if !plot.contains_world_xz(point) {
                return None;
            }
            let [x, _, z] = plot.world_to_local(point);
            Some([x, z])
        };
        let Some(start) = local(stroke.start) else {
            return Ok(None);
        };
        let change = match stroke.tool {
            13 | 14 => {
                let end = local(stroke.end).unwrap_or(start);
                let rect = if stroke.tool == 14 {
                    [[0; 2], ground.size]
                } else {
                    [start, end].map(|p| p.map(|v| v.round().max(0.) as u32))
                };
                let target = stroke.start[1] - ground.base;
                let Some(edit) = elevation::level(reader, &package, &ground, rect, target)? else {
                    return Ok(None);
                };
                Edit::Height(edit)
            }
            15 | 18 | 23 => {
                let brush = product(stroke.tool, stroke.key)?;
                let scale = if stroke.tool == 18 { 4 } else { 1 };
                let ticks: Vec<_> = stroke.trail.iter().copied().filter_map(local).collect();
                let points = if ticks.is_empty() {
                    std::slice::from_ref(&start)
                } else {
                    &ticks[..]
                };
                let coverage = rasterize(&brush, &stroke, ground.size, scale, points)?;
                let alternate =
                    (stroke.modifiers & 1 != 0) ^ (stroke.tool == 18 && stroke.mode != 0);
                let operation = brush.operations[usize::from(alternate)];
                if let Some(texture) = brush.texture {
                    let Some(edit) =
                        paint::prepare(&package, &ground, texture, operation, coverage)?
                    else {
                        return Ok(None);
                    };
                    Edit::Paint(edit)
                } else {
                    let amount = brush.strength * stroke.elapsed_ms.max(1.) / points.len() as f32;
                    let Some(edit) = elevation::sculpt(
                        reader, &package, &ground, operation, coverage, amount, alternate,
                    )?
                    else {
                        return Ok(None);
                    };
                    Edit::Height(edit)
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(Self { lot: id, change }))
    }

    pub(in crate::saved_native_reader) fn apply(
        &self,
        reader: &mut Reader,
        redo: bool,
    ) -> Result<()> {
        ensure!(
            reader.lot_ids.contains(&self.lot),
            "lot no longer available"
        );
        let package = save_resource_scope::active_package()?.context("missing lot package")?;
        match &self.change {
            Edit::Height(change) => change.apply(reader, &package, self.lot, redo)?,
            Edit::Paint(change) => {
                change.apply(&package, redo)?;
                reader.terrain_surfaces = Default::default();
            }
        }
        reader.query_revision = reader.query_revision.wrapping_add(1);
        Ok(())
    }
}

fn rasterize(
    brush: &TerrainBrush,
    stroke: &Stroke<'_>,
    size: [u32; 2],
    scale: u32,
    points: &[[f32; 2]],
) -> Result<Coverage> {
    let tip = crate::resources::read_installed_resource(brush.tip)?;
    let image = image::load_from_memory_with_format(&tip, image::ImageFormat::Png)?.into_luma8();
    let [width, height] = [image.width(), image.height()];
    ensure!(width != 0 && height != 0, "empty brush tip");
    let factor = scale as f32;
    // The width goes across the whole tip.
    let radius = brush.width * stroke.width.unwrap_or(1.) * factor / 2.;
    ensure!(radius.is_finite() && radius > 0., "invalid brush radius");
    let softness = (stroke.softness.unwrap_or(0.) / 10.).clamp(0., 1.);
    let [max_x, max_z] = size.map(|n| n.saturating_mul(scale));
    let (sin, cos) = brush.rotation.sin_cos();
    let mut map = Coverage::new();
    let mut stamp = |cx: f32, cz: f32| {
        let bound = radius * (cos.abs() + sin.abs());
        let min_x = (cx - bound).ceil().max(0.) as u32;
        let min_z = (cz - bound).ceil().max(0.) as u32;
        let x_end = max_x.min((cx + bound).floor() as u32);
        let z_end = max_z.min((cz + bound).floor() as u32);
        for x in min_x..=x_end {
            for z in min_z..=z_end {
                let dx = (x as f32 - cx) / radius;
                let dz = (z as f32 - cz) / radius;
                let u = dx * cos + dz * sin;
                let v = dz * cos - dx * sin;
                if u.abs() > 1. || v.abs() > 1. {
                    continue;
                }
                let col = ((1. + u) * 0.5 * (width - 1) as f32).round() as u32;
                let row = ((1. + v) * 0.5 * (height - 1) as f32).round() as u32;
                let value = f32::from(image.get_pixel(col, row)[0]) / 255.;
                let fade = if softness == 0. {
                    1.
                } else {
                    ((1. - u.abs().max(v.abs())) / softness).clamp(0., 1.)
                };
                let weight = value * fade;
                if weight > 0. {
                    let entry = map.entry([x, z]).or_default();
                    *entry = entry.max(weight);
                }
            }
        }
    };
    let mut prev: Option<[f32; 2]> = None;
    for [x, z] in points
        .iter()
        .map(|point| point.map(|v| (v * factor).round()))
    {
        if let Some([x0, z0]) = prev {
            let (dx, dz): (f32, f32) = (x - x0, z - z0);
            let n = dx.abs().max(dz.abs()) as u32;
            for k in 1..n {
                let t = k as f32 / n as f32;
                stamp(x0 + t * dx, z0 + t * dz);
            }
        }
        stamp(x, z);
        prev = Some([x, z]);
    }
    Ok(map)
}
