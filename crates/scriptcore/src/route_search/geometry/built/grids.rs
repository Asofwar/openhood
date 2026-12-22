//! What the grids and the wall graph of a lot say about its shapes.

use std::collections::BTreeMap;

use super::contours::{ends, Ends, Tiles, WHOLE};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{
        self,
        floors::{self, FloorMask, FloorPatterns, HeightGrid},
    },
    objd::build,
    types,
};

/// A floor that is closer than this above a level leaves no room to walk.
const HEADROOM: f32 = 1.0;

/// How the ground of a tile rises from its lowest to its highest corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Slope {
    Even,
    /// From 40 degrees up.
    Dear,
    /// From 45 degrees up.
    Closed,
}

impl Slope {
    fn of(rise: f32) -> Self {
        let from = |degrees: f32| degrees.to_radians().tan();
        if rise >= from(45.) {
            Self::Closed
        } else if rise >= from(40.) {
            Self::Dear
        } else {
            Self::Even
        }
    }
}

/// Walls of a level, and whether each lets Sims through, if that is known.
type Walls = BTreeMap<Ends, Option<bool>>;

/// The parts of a lot that the build tools change, as they are now.
pub(crate) struct Built {
    pub(super) size: [i32; 2],
    pub(super) houseboat: bool,
    lowest: i32,
    /// Floors from the lowest level up. The ground is not one of them.
    floors: Vec<Tiles>,
    /// Tiles where the floor above is too low, for each of those levels.
    low: Vec<Vec<bool>>,
    holes: Tiles,
    slopes: Vec<Slope>,
    walls: BTreeMap<i32, Walls>,
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>> {
    let entry = package.entries().iter().find(|entry| entry.tgi == key);
    let bytes = entry.map(|entry| package.read(entry)).transpose()?;
    Ok(bytes.map(|bytes| bytes.into_owned()))
}

/// Whether Sims walk through a wall of this product.
fn opens(key: Tgi) -> Option<bool> {
    if key.type_id != build::FENCE {
        return Some(false);
    }
    let vfs = crate::resources::player_vfs().ok()?;
    let data = vfs.read(&vfs.get(&key)?).ok()?;
    Some(build::fence_models(&data).ok()?.0.open)
}

impl Built {
    pub(crate) fn read(package: &Package, lot: u64) -> Result<Self> {
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: lot,
        };
        let need = |key| resource(package, key)?.context("missing lot grid");
        let desc = need(key(types::LDES))?;
        let desc = lot::parse_description(&desc)?;
        let [lowest, highest] = desc.level_range;
        ensure!(lowest <= 0 && highest >= 0, "a lot without a ground level");
        let size = desc.dimensions.map(|side| side as i32);
        let mask = need(floors::floor_mask_key(lot))?;
        let mask = FloorMask::parse(&mask)?;
        let patterns = need(floors::floor_pattern_key(lot))?;
        let patterns = FloorPatterns::parse(&patterns)?;
        let heights = need(floors::height_grid_key(lot))?;
        let heights = HeightGrid::parse(&heights)?;

        let layers = 0..=highest.abs_diff(lowest);
        let floor = |layer| {
            let mut tiles = Tiles::new(size);
            for at in Tiles::inner(size) {
                let finished = (0..4)
                    .filter(|&k| patterns.pattern(at, layer, k).is_some_and(|p| p != 0))
                    .fold(0, |bits, k| bits | 1 << k);
                tiles.set(at, finished & mask.sectors(at, layer).unwrap_or(0));
            }
            tiles
        };
        let low = |layer| -> Vec<bool> {
            let tiles = Tiles::inner(size).map(|at| {
                let middle = at.map(|n| n as f32 + 0.5);
                let above = heights.height(middle, layer + 1);
                let room = above.zip(heights.height(middle, layer));
                room.is_some_and(|(above, here)| ((above - here) as f32) < HEADROOM)
            });
            tiles.collect()
        };
        let ground = lowest.unsigned_abs();
        let mut holes = Tiles::new(size);
        let mut slopes = Vec::new();
        for at in Tiles::inner(size) {
            holes.set(at, WHOLE & !mask.sectors(at, ground).unwrap_or(WHOLE));
            let [x, z] = at.map(|n| n as u32);
            let mut span = [f32::INFINITY, f32::NEG_INFINITY];
            for corner in [[x, z], [x + 1, z], [x, z + 1], [x + 1, z + 1]] {
                let height = heights.vertex(corner, ground).context("ground vertex")?;
                span = [span[0].min(height), span[1].max(height)];
            }
            slopes.push(Slope::of(span[1] - span[0]));
        }
        Ok(Self {
            size,
            houseboat: desc.houseboat,
            lowest,
            floors: layers.clone().map(floor).collect(),
            low: layers.map(low).collect(),
            holes,
            slopes,
            walls: read_walls(package, lot)?,
        })
    }

    pub(super) fn levels(&self) -> impl Iterator<Item = i32> {
        self.lowest..self.lowest + self.floors.len() as i32
    }

    fn layer(&self, level: i32) -> usize {
        (level - self.lowest) as usize
    }

    fn tile(&self, [x, z]: [i32; 2]) -> usize {
        (x * self.size[1] + z) as usize
    }

    pub(super) fn floor(&self, level: i32) -> &Tiles {
        &self.floors[self.layer(level)]
    }

    /// The quarters where the ground was taken out.
    pub(super) fn hole(&self, at: [i32; 2]) -> u8 {
        self.holes.get(at)
    }

    pub(super) fn slope(&self, at: [i32; 2]) -> Slope {
        self.slopes[self.tile(at)]
    }

    /// The low places of a level. Those under a roof stay as saved: only a
    /// floor that came or went above changes them.
    pub(super) fn headroom(&self, level: i32, old: &Tiles, saved_above: &Tiles) -> Tiles {
        let above = self.floor(level + 1);
        let mut new = old.clone();
        for at in Tiles::inner(self.size) {
            if above.get(at) == saved_above.get(at) {
                continue;
            }
            if above.get(at) == 0 {
                new.set(at, 0);
            } else if self.low[self.layer(level)][self.tile(at)] {
                new.set(at, WHOLE);
            }
        }
        new
    }

    pub(super) fn walls(&self, level: i32) -> &Walls {
        static NONE: Walls = BTreeMap::new();
        self.walls.get(&level).unwrap_or(&NONE)
    }
}

fn read_walls(package: &Package, lot: u64) -> Result<BTreeMap<i32, Walls>> {
    let read = |type_id, group| {
        let key = Tgi {
            type_id,
            group,
            instance: lot,
        };
        resource(package, key)
    };
    let mut walls = BTreeMap::<i32, Walls>::new();
    let group = crate::save_handles::WALL_QUERY_GRAPH_GROUP;
    let Some(graph) = read(types::LOT_WALL, group)? else {
        return Ok(walls);
    };
    let graph = lot::parse_walls(&graph)?;
    if graph.edges.is_empty() {
        return Ok(walls);
    }
    let rows = read(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf)?.context("missing wall products")?;
    let rows = lot::parse_wall_edge_attributes(&rows)?;
    let keys = read(types::LOT_KEYS, 0)?.context("missing lot keys")?;
    let keys = lot::parse_key_table(&keys)?.keys;
    let mut known = BTreeMap::new();
    for edge in &graph.edges {
        let [a, b] = edge.vertices.map(|id| graph.vertices.get(&id));
        let (Some(a), Some(b)) = (a, b) else {
            continue;
        };
        if a.floor != b.floor || a.position == b.position {
            continue;
        }
        let product = rows.get(&edge.id).and_then(|row| keys.get(&row.metadata));
        let open = product.and_then(|&key| *known.entry(key).or_insert_with(|| opens(key)));
        let level = walls.entry(a.floor).or_default();
        level.insert(ends(a.position, b.position), open);
    }
    Ok(walls)
}
