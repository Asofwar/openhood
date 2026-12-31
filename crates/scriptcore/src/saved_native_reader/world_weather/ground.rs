//! Geometry is shared by snow and leaf cover. Only changes to the terrain,
//! shelter or explicit snow update require a new lot traversal. The quarters
//! under objects are kept apart and follow only the objects that matter.
use super::super::{record_unimplemented_in, snow, Reader};
use crate::{
    rain_puddles::{part_centre, Part},
    route_search::world_lot::LotView,
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_world::lot_weather::{Cover, Model};
use std::sync::{Arc, Weak};

pub(super) mod objects;

#[derive(Default)]
pub(super) struct Cache {
    package: Weak<Package>,
    mask: Vec<Cover>,
    snow_ready: bool,
    objects: Vec<objects::Blocker>,
    /// Quarters of each tile under `objects`; empty without any.
    covered: Vec<u8>,
    #[cfg(test)]
    rebuilds: usize,
}

impl Cache {
    pub(super) fn invalidate(&mut self) {
        self.snow_ready = false;
    }
}

pub(super) fn models(reader: &mut Reader, owners: &[u64], snow_amount: f32) -> Vec<Model> {
    let snowy = snow_amount > 0.;
    let active = &reader.presentation.highlights;
    if !snowy && active.is_empty() {
        return Vec::new();
    }
    let catalog = &mut reader.presentation.catalog_snow;
    owners
        .iter()
        .filter_map(|&guid| {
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
    owners: &[u64],
) -> Result<Vec<Cover>> {
    let snowy = snow_amount > 0.;
    let leaves = reader.floor_features.get_mut().get(&id);
    if !snowy && leaves.map_or(true, |grid| grid.leaf_cells().next().is_none()) {
        return Ok(Vec::new());
    }
    let package = package.context("missing ground cover resources")?;
    let current = Arc::downgrade(package);
    if reader.lot_state.get(&id).map_or(true, |lot| {
        let cache = &lot.weather.ground;
        !cache.package.ptr_eq(&current) || (snowy && !cache.snow_ready)
    }) {
        let mask = surface(reader, package, id, snowy)?;
        reader.lot_state.entry(id).or_default().weather.ground = Cache {
            package: current,
            mask,
            snow_ready: snowy,
            ..Cache::default()
        };
    }
    if snowy {
        shade(reader, package, id, owners)?;
    }
    let mut density = [0u8; 64 * 64];
    if let Some(grid) = reader.floor_features.get_mut().get(&id) {
        for ([x, z], value) in grid.leaf_cells() {
            if x < 64 && z < 64 {
                density[usize::from(z) * 64 + usize::from(x)] = value;
            }
        }
    }
    let snow = (snow_amount * 255.).round() as u8;
    let cache = &reader.lot_state[&id].weather.ground;
    Ok(cache
        .mask
        .iter()
        .copied()
        .filter_map(|mut cell| {
            let [x, z] = cell.cell.map(usize::from);
            let tile = z * 64 + x;
            cell.leaves = density[tile];
            cell.snow_quarters = match snow {
                0 => 0,
                _ => cell.snow_quarters & !cache.covered.get(tile).copied().unwrap_or(0),
            };
            cell.snow = if cell.snow_quarters == 0 { 0 } else { snow };
            (cell.snow != 0 || cell.leaves != 0).then_some(cell)
        })
        .collect())
}

/// Brings the quarters under objects up to date. Every visit compares the
/// list of these objects; only a change in it reads the lot again.
fn shade(reader: &mut Reader, package: &Package, id: u64, owners: &[u64]) -> Result<()> {
    let mut shelters = std::mem::take(&mut reader.presentation.snow_shelters);
    let found = objects::find(reader, &mut shelters, owners);
    reader.presentation.snow_shelters = shelters;
    let mut unread = 0;
    if reader
        .lot_state
        .entry(id)
        .or_default()
        .weather
        .ground
        .objects
        != found
    {
        let mut covered = Vec::new();
        if !found.is_empty() {
            let view = LotView::read(package, id).context("missing ground cover lot")?;
            (covered, unread) = objects::covered(&view, &found);
        }
        let cache = &mut reader.lot_state.entry(id).or_default().weather.ground;
        (cache.objects, cache.covered) = (found, covered);
        #[cfg(test)]
        {
            cache.rebuilds += 1;
        }
    }
    if unread > 0 {
        record_unimplemented_in(reader, "ground snow under an unreadable footprint");
    }
    Ok(())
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
            let tile = [x as i32, z as i32];
            let open = |&sector: &u8| {
                let p = part_centre(tile, sector);
                let protected = greenhouse.is_some_and(|c| {
                    (p[0] - c.x).powi(2) + (p[1] - c.z).powi(2) < snow::GREENHOUSE_RADIUS.powi(2)
                });
                let part = Part {
                    level: 0,
                    tile,
                    sector,
                };
                !protected && shelter.as_ref().is_some_and(|s| s.ground_snow(part))
            };
            let mut heights = [0.; 4];
            for (height, [dx, dz]) in heights.iter_mut().zip([[0, 0], [0, 1], [1, 1], [1, 0]]) {
                *height = floor
                    .vertex([x + dx, z + dz], layer)
                    .context("short ground grid")?;
            }
            cells.push(Cover {
                cell: [x as u8, z as u8],
                leaves: 0,
                snow: 0,
                snow_quarters: [1, 2, 4, 8].into_iter().filter(open).sum(),
                heights,
            });
        }
    }
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::snow::snow_amount;
    use crate::weather::index;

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
