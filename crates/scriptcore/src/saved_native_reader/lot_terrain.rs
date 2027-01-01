//! Runtime edits of level-zero vertices in a mounted lot.

mod constraints;
pub(super) mod objects;
#[cfg(test)]
mod tests;
pub(super) mod tools;

use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{
        self,
        floors::{self, HeightGrid, TerrainGrid},
    },
    types,
};

use objects::Objects;

use super::{record_unimplemented_in, routes::built_lots, Reader, READERS};
use crate::save_resource_scope;

/// The renderer works in row-major order, whereas lot grids store Z first.
pub(super) struct Surface {
    size: [u32; 2],
    revision: u64,
    vertices: Vec<f32>,
}

impl Surface {
    pub(super) fn restored(reader: &Reader, id: u64, bytes: &[u8], size: [u32; 2]) -> Result<Self> {
        let mut surface = Self::read(&HeightGrid::parse(bytes)?, 0, size)?;
        surface.revision = reader
            .terrain_edits
            .get(&id)
            .map_or(1, |previous| previous.revision + 1);
        Ok(surface)
    }

    fn read(grid: &HeightGrid<'_>, layer: u32, size: [u32; 2]) -> Result<Self> {
        let [width, depth] = size;
        let vertices = (0..=depth)
            .flat_map(|z| (0..=width).map(move |x| [x, z]))
            .map(|point| grid.vertex(point, layer).context("incomplete ground grid"))
            .collect::<Result<_>>()?;
        Ok(Self {
            size,
            revision: 0,
            vertices,
        })
    }

    fn update(&mut self, [x, z]: [u32; 2], height: f32) {
        self.vertices[(z * (self.size[0] + 1) + x) as usize] = height;
        self.revision += 1;
    }
}

/// # Safety
/// The caller provides writable space for every vertex of the stated grid.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_copy_lot_terrain_v1(
    lot: u64,
    previous: u64,
    width: u32,
    depth: u32,
    out: *mut f32,
) -> u64 {
    let Ok(readers) = READERS.lock() else {
        return u64::MAX;
    };
    let Some(surface) = readers
        .active
        .as_ref()
        .and_then(|r| r.terrain_edits.get(&lot))
    else {
        return previous;
    };
    if surface.revision == previous {
        return previous;
    }
    if surface.size != [width, depth] || out.is_null() {
        return u64::MAX;
    }
    // SAFETY: the buffer size matches the checked dimensions, and the
    // reader owns the source allocation throughout the synchronous copy.
    unsafe {
        surface
            .vertices
            .as_ptr()
            .copy_to_nonoverlapping(out, surface.vertices.len())
    };
    surface.revision
}

#[cfg(test)]
thread_local! {
    /// The resources that this thread has read, for tests of how often.
    static READ: std::cell::RefCell<Vec<Tgi>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn bytes(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>> {
    #[cfg(test)]
    READ.with_borrow_mut(|read| read.push(key));
    Ok(package.stream(key)?.map(|bytes| bytes.into_owned()))
}

/// Whether water stands at the vertex or next to it, so that the surface of a
/// pond has a corner there.
fn touches_water(
    water: &TerrainGrid<'_>,
    ground: &HeightGrid<'_>,
    layer: u32,
    [x, z]: [u32; 2],
) -> bool {
    let near = |n: u32| n.saturating_sub(1)..=n + 1;
    near(x).any(|x| {
        near(z).any(|z| {
            let levels = (water.vertex([x, z])).zip(ground.vertex([x, z], layer));
            levels.is_some_and(|(water, ground)| water > ground)
        })
    })
}

/// Whether the lot admits the edit, even one that changes nothing.
fn edit(
    reader: &mut Reader,
    package: &Arc<Package>,
    id: u64,
    xz: [f32; 2],
    height: f32,
) -> Result<bool> {
    let description = bytes(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: id,
        },
    )?
    .context("missing terrain lot")?;
    let desc = lot::parse_description(&description)?;
    let [width, depth] = desc.dimensions;
    let [lowest, highest] = desc.level_range;
    let [x, z] = xz.map(|v| v as i32);
    // The validation path stores the truncated coordinates in signed bytes.
    let point = [x, z].map(|n| i32::from(n as i8) as u32);
    if !(lowest..=highest).contains(&0)
        || point[0] == 0
        || point[0] >= width
        || point[1] == 0
        || point[1] >= depth
    {
        return Ok(false);
    }
    let layer = u32::try_from(-i64::from(lowest))?;
    let levels = u32::try_from(i64::from(highest) - i64::from(lowest) + 1)?;
    let target = height - desc.origin[1];
    ensure!(target.is_finite(), "invalid terrain height");
    let ground_key = floors::height_grid_key(id);
    let water_key = floors::terrain_grid_key(id);
    let mut ground = bytes(package, ground_key)?.context("missing lot heights")?;
    let grid = HeightGrid::parse(&ground)?;
    let [nx, nz, count] = grid.dimensions();
    ensure!(
        [nx - 1, nz - 1, count] == [width, depth, levels],
        "invalid lot elevation dimensions"
    );
    let old = grid.vertex(point, layer).context("missing ground vertex")?;
    let objects = Objects::read(reader, package, id, [point; 2]);
    let heights = [old, target];
    let built = constraints::Built::new(package, id);
    if !constraints::allowed(&built, &grid, point, layer, heights, &objects)? {
        return Ok(false);
    }
    let mut water = bytes(package, water_key)?;
    let row = point[0] as usize * nz as usize + point[1] as usize;
    let mut changed = old != target;
    let mut at_pond = false;
    if let Some(water) = &mut water {
        let surface = TerrainGrid::parse(water)?;
        ensure!(surface.dimensions() == [nx, nz], "invalid water dimensions");
        at_pond = touches_water(&surface, &grid, layer, point);
        if [x as u32, z as u32] == point && surface.vertex(point) != Some(target - 1.) {
            let offset = 12 + row * 4;
            water[offset..offset + 4].copy_from_slice(&(target - 1.).to_le_bytes());
            changed = true;
        }
    }
    if !changed {
        return Ok(true);
    }
    let initial = (!reader.terrain_edits.contains_key(&id))
        .then(|| Surface::read(&grid, layer, desc.dimensions))
        .transpose()?;
    let followers = objects.followers(reader, package, std::iter::once((point, old != target)));
    let offset = 16 + 4 * (layer as usize * nx as usize * nz as usize + row);
    ground[offset..offset + 4].copy_from_slice(&target.to_le_bytes());
    let edits = std::iter::once((ground_key, ground.clone()))
        .chain(water.as_ref().map(|w| (water_key, w.clone())));
    save_resource_scope::replace_grids(package, edits)?;
    reader.query_revision = reader.query_revision.wrapping_add(1);
    if let Some(routing) = &mut reader.routing {
        routing.dirty_lots.insert(id);
    }
    reader
        .routes
        .cache
        .update_elevations(id, &ground, water.as_deref());
    built_lots::mark_ground(reader, id);
    if let Some(surface) = initial {
        reader.terrain_edits.insert(id, surface);
    }
    if let Some(surface) = reader.terrain_edits.get_mut(&id) {
        surface.update(point, target);
    }
    if at_pond {
        // Only a lot that is read again shows another pond.
        super::scene_media::show_anew(reader, id);
    }
    objects::settle(reader, &followers)?;
    Ok(true)
}

pub(crate) fn set_height(id: u64, x: f32, z: f32, height: f32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|r| id != 0 && r.lot_ids.contains(&id))
    else {
        return;
    };
    let result = save_resource_scope::active_package()
        .and_then(|package| package.context("missing lot package"))
        .and_then(|package| edit(reader, &package, id, [x, z], height));
    if result.is_err() {
        record_unimplemented_in(reader, "World_LotSetTerrainHeightImpl");
    }
    drop(readers);
    if matches!(result, Ok(true)) {
        crate::script_events::lot_event(15, id, 0);
    }
}
