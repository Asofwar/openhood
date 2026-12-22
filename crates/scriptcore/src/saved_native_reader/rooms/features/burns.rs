//! The floor effect and its one-tile sampling border, in lot coordinates.
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Weak},
};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};

use super::super::finishes::Palette;
use super::{mounted, resource, Lot, Point};
use crate::{
    floor_marks::BurntTileV1,
    route_search::world_lot::{LotPoint, LotView},
    saved_native_reader::READERS,
};

const FADE_SECONDS: f32 = 4.;

struct Fade {
    adding: bool,
    elapsed: f32,
    needs_finish: bool,
}

impl Fade {
    fn byte(&self) -> u8 {
        let t = self.elapsed / FADE_SECONDS;
        let opacity = if self.adding { t } else { 1. - t };
        (opacity * 255.) as u8
    }
}

#[derive(Default)]
pub(super) struct Burns {
    marks: HashMap<Point, Fade>,
    geometry: Vec<BurntTileV1>,
    package: Weak<Package>,
}

impl Burns {
    pub(super) fn restore(&mut self, point: Point) {
        self.marks.insert(
            point,
            Fade {
                adding: true,
                elapsed: FADE_SECONDS,
                needs_finish: true,
            },
        );
    }

    // The loader considers the saved marks only on finished tiles. A live
    // addition goes directly through the supporting floor test instead.
    fn restore_finishes(&mut self, package: &Package, id: u64) -> Result<()> {
        if !self.marks.values().any(|mark| mark.needs_finish) {
            return Ok(());
        }
        let lot = Lot::read(package, id)?;
        if let Some(bytes) = resource(package, lot::floors::floor_pattern_key(id))? {
            let patterns = lot::parse_floor_patterns(&bytes)?;
            let mut palette = Palette::default();
            for (&[x, z, level], mark) in &mut self.marks {
                if !mark.needs_finish {
                    continue;
                }
                let layer = (level - lot.levels[0]) as u32;
                let sectors = patterns
                    .sample(layer, x as u32, z as u32)
                    .context("missing floor finishes")?;
                for sector in sectors {
                    if palette.finish(&lot, sector)?.is_some() {
                        mark.needs_finish = false;
                        break;
                    }
                }
            }
        }
        self.marks.retain(|_, mark| !mark.needs_finish);
        Ok(())
    }

    pub(super) fn change(&mut self, point: Point, adding: bool) {
        if let Some(mark) = self.marks.get_mut(&point) {
            mark.adding = adding;
            mark.elapsed = 0.;
            mark.needs_finish &= !adding;
        } else if adding {
            self.marks.insert(
                point,
                Fade {
                    adding,
                    elapsed: 0.,
                    needs_finish: false,
                },
            );
            self.package = Weak::new();
        }
    }

    pub(super) fn advance(&mut self, seconds: f32) {
        let count = self.marks.len();
        self.marks.retain(|_, fade| {
            fade.elapsed = (fade.elapsed + seconds).min(FADE_SECONDS);
            fade.adding || fade.elapsed < FADE_SECONDS
        });
        if count != self.marks.len() {
            self.package = Weak::new();
        }
    }

    pub(super) fn frame(&mut self, package: &Arc<Package>, id: u64) -> Result<Vec<BurntTileV1>> {
        if self.marks.is_empty() {
            self.geometry.clear();
            return Ok(Vec::new());
        }
        // Terrain edits replace the live package. Even on the same lot they
        // can change the upper diagonal and the height of every corner.
        let current = Arc::downgrade(package);
        if !current.ptr_eq(&self.package) {
            self.restore_finishes(package, id)?;
            self.geometry = geometry(package, id, &self.marks)?;
            self.package = current;
        }
        let mut tiles = self.geometry.clone();
        for tile in &mut tiles {
            let key = [i32::from(tile.x), i32::from(tile.z), i32::from(tile.level)];
            tile.strength = self.marks.get(&key).map_or(0, Fade::byte);
        }
        Ok(tiles)
    }
}

pub(crate) fn frame(id: u64) -> Result<Vec<BurntTileV1>> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("saved reader lock poisoned"))?;
    // Without a mounted world nothing can be burnt.
    let Some(reader) = readers.active.as_mut() else {
        return Ok(Vec::new());
    };
    if !reader.lot_ids.contains(&id) {
        return Ok(Vec::new());
    }
    let package = crate::save_resource_scope::active_package()?.context("missing lot resources")?;
    mounted(reader, &package, id)?.burns.frame(&package, id)
}

fn geometry(package: &Package, id: u64, marks: &HashMap<Point, Fade>) -> Result<Vec<BurntTileV1>> {
    let view = LotView::read(package, id).context("missing floor lot")?;
    let [width, depth, _] = view
        .grid_dimensions()
        .ok()
        .context("invalid lot dimensions")?;
    ensure!(width <= 64 && depth <= 64, "floor exceeds the burn mask");
    let floor = view.floor_grid().ok().context("invalid floor heights")?;
    let supported = |[x, z, level]: Point| -> Result<bool> {
        if x as u32 >= width || z as u32 >= depth {
            return Ok(false);
        }
        let point = LotPoint {
            x: x as f32,
            z: z as f32,
            y: 0.,
        };
        view.floor_present(point, level)
            .ok()
            .context("invalid floor mask")
    };
    let mut candidates = BTreeSet::new();
    for &[x, z, level] in marks.keys() {
        if supported([x, z, level])? {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    candidates.insert([x + dx, z + dz, level]);
                }
            }
        }
    }
    let diagonals = diagonal_walls(package, id)?;
    let mut tiles = Vec::with_capacity(candidates.len());
    for [x, z, level] in candidates {
        if !supported([x, z, level])? {
            continue;
        }
        let layer = view.layer(level).context("missing floor layer")?;
        let mut raised = 0;
        for bit in [1, 2, 4, 8] {
            if view
                .deck
                .sector_material([x, z], level, bit, false)
                .ok()
                .context("invalid foundation")?
                == Some(5)
            {
                raised |= bit;
            }
        }
        let mut heights = [0.; 4];
        for (y, [dx, dz]) in heights.iter_mut().zip([[0, 0], [0, 1], [1, 1], [1, 0]]) {
            *y = floor
                .vertex([x as u32 + dx, z as u32 + dz], layer)
                .context("missing floor height")?;
        }
        tiles.push(BurntTileV1 {
            x: x as u8,
            z: z as u8,
            level: level.try_into()?,
            strength: 0,
            raised,
            diagonal_wall: u8::from(diagonals.contains(&[x, z, level])),
            reserved: [0; 2],
            heights,
        });
    }
    Ok(tiles)
}

fn diagonal_walls(package: &Package, id: u64) -> Result<BTreeSet<Point>> {
    let mut cells = BTreeSet::new();
    let key = Tgi {
        type_id: types::LOT_WALL,
        group: 0x002e_7b1e,
        instance: id,
    };
    if let Some(bytes) = resource(package, key)? {
        let graph = lot::parse_walls(&bytes)?;
        for edge in &graph.edges {
            let [a, b] = edge.vertices.map(|v| &graph.vertices[&v]);
            let [x, z] = a.position;
            let [u, v] = b.position;
            if a.floor == b.floor && (x - u).abs() == 1. && (z - v).abs() == 1. {
                cells.insert([x.min(u) as i32, z.min(v) as i32, a.floor]);
            }
        }
    }
    Ok(cells)
}
