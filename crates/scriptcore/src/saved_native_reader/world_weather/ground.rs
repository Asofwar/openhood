//! Geometry is shared by snow and leaf cover. Only changes to the terrain,
//! shelter or explicit snow update require a new lot traversal.
use super::super::{lot_roster, snow, Reader};
use crate::{
    rain_puddles::Part,
    route_search::world_lot::LotView,
    weather::{index, SETTINGS},
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_world::lot_weather::{Cover, Model};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(super) struct Cache {
    package: Weak<Package>,
    mask: Vec<Cover>,
    snow_ready: bool,
}

impl Cache {
    pub(super) fn invalidate(&mut self) {
        self.snow_ready = false;
    }
}

pub(super) fn snow_amount(values: &[f32; SETTINGS]) -> f32 {
    if !matches!(values[index::WEATHER_TERRAIN] as u16, 1 | 2) {
        return 0.;
    }
    let snow = values[index::SNOW].abs();
    let frost = values[index::FROST];
    let amount = if frost > 0.5 { snow.max(frost) } else { snow };
    if amount > 1.2e-7 {
        amount.min(1.)
    } else {
        0.
    }
}

pub(super) fn models(reader: &mut Reader, id: u64, snow_amount: f32) -> Vec<Model> {
    let snowy = snow_amount > 0.;
    let active = &reader.presentation.highlights;
    if !snowy && active.is_empty() {
        return Vec::new();
    }
    let owners = lot_roster::contents(reader, id);
    let catalog = &mut reader.presentation.catalog_snow;
    owners
        .into_iter()
        .filter_map(|guid| {
            let highlighted = active.contains(&guid);
            let exclude_snow = snowy
                && !snow::allows(&reader.world, guid, false, |key| {
                    *catalog.entry(key).or_insert_with(|| {
                        crate::object_factory::saved_or_catalog(key)
                            .ok()
                            .flatten()
                            .is_some_and(|bytes| {
                                oh_formats::objd::catalog_blocks_snow(&bytes).unwrap_or(false)
                            })
                    })
                });
            (highlighted || exclude_snow).then_some(Model {
                guid,
                highlight: u8::from(highlighted),
                exclude_snow: u8::from(exclude_snow),
            })
        })
        .collect()
}

pub(super) fn cover(
    reader: &mut Reader,
    package: Option<&Arc<Package>>,
    id: u64,
    snow_amount: f32,
) -> Result<Vec<Cover>> {
    let snowy = snow_amount > 0.;
    let leaves = reader.floor_features.get(&id);
    if !snowy && leaves.is_none_or(|grid| grid.leaf_cells().next().is_none()) {
        return Ok(Vec::new());
    }
    let package = package.context("missing ground cover resources")?;
    let current = Arc::downgrade(package);
    if reader.lot_state.get(&id).is_none_or(|lot| {
        let cache = &lot.weather.ground;
        !cache.package.ptr_eq(&current) || (snowy && !cache.snow_ready)
    }) {
        let mask = surface(reader, package, id, snowy)?;
        reader.lot_state.entry(id).or_default().weather.ground = Cache {
            package: current,
            mask,
            snow_ready: snowy,
        };
    }
    let mut density = [0u8; 64 * 64];
    if let Some(grid) = leaves {
        for ([x, z], value) in grid.leaf_cells() {
            if x < 64 && z < 64 {
                density[usize::from(z) * 64 + usize::from(x)] = value;
            }
        }
    }
    let snow = (snow_amount * 255.).round() as u8;
    Ok(reader.lot_state[&id]
        .weather
        .ground
        .mask
        .iter()
        .copied()
        .filter_map(|mut cell| {
            let [x, z] = cell.cell.map(usize::from);
            cell.leaves = density[z * 64 + x];
            cell.snow &= snow;
            (cell.snow != 0 || cell.leaves != 0).then_some(cell)
        })
        .collect())
}

fn surface(reader: &Reader, package: &Arc<Package>, id: u64, snowy: bool) -> Result<Vec<Cover>> {
    let view = LotView::read(package, id).context("missing ground cover lot")?;
    let [width, depth, _] = view.grid_dimensions().ok().context("invalid ground size")?;
    ensure!(width <= 64 && depth <= 64, "lot exceeds ground mask");
    let Some(layer) = view.layer(0) else {
        return Ok(Vec::new());
    };
    let floor = view.floor_grid().ok().context("missing ground vertices")?;
    let shelter = if snowy {
        let sea = reader.routing.as_ref().and_then(|r| r.sea_level);
        crate::save_handles::puddle_lot(package.clone(), id, sea)?
    } else {
        None
    };
    let greenhouse = shelter
        .as_ref()
        .and_then(|_| snow::greenhouse_center(reader, id))
        .map(|world| view.local(world));
    let mut cells = Vec::with_capacity((width * depth) as usize);
    for z in 0..depth {
        for x in 0..width {
            let p = [x as f32 + 0.5, z as f32 + 0.5];
            let protected = greenhouse.is_some_and(|c| {
                (p[0] - c.x).powi(2) + (p[1] - c.z).powi(2) < snow::GREENHOUSE_RADIUS.powi(2)
            });
            let open = !protected
                && shelter
                    .as_ref()
                    .is_some_and(|s| s.ground_snow(Part::at(p, 0)));
            let mut heights = [0.; 4];
            for (height, [dx, dz]) in heights.iter_mut().zip([[0, 0], [0, 1], [1, 1], [1, 0]]) {
                *height = floor
                    .vertex([x + dx, z + dz], layer)
                    .context("short ground grid")?;
            }
            cells.push(Cover {
                cell: [x as u8, z as u8],
                leaves: 0,
                snow: if open { u8::MAX } else { 0 },
                heights,
            });
        }
    }
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frost_and_snow_require_ground_weather() {
        let mut values = crate::weather::DEFAULTS;
        values[index::SNOW] = 0.3;
        assert_eq!(snow_amount(&values), 0.);
        values[index::WEATHER_TERRAIN] = 2.;
        assert_eq!(snow_amount(&values), 0.3);
        values[index::SNOW] = 0.;
        values[index::FROST] = 0.5;
        assert_eq!(snow_amount(&values), 0.);
        values[index::FROST] = 0.8;
        assert_eq!(snow_amount(&values), 0.8);
    }
}
