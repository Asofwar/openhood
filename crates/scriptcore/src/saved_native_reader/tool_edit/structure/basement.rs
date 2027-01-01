//! A basement is a room under the ground. The engine puts a wall of its own
//! product between dug and solid ground and a floor on the bottom.

use super::{
    bytes, lot,
    platforms::{decks as decks_of, edges, Kinds},
    pools::{wall_around, POOL},
    rooms, types, walls, BTreeMap, BTreeSet, Context, Result, Tgi, Workspace,
};
use crate::{design::swap, save_handles::WALL_QUERY_GRAPH_GROUP};
use lot::floors::{basement_mask_key, deck_foundation_key, DeckFoundationLayer, FloorMask};
use oh_formats::catalog_wall;

pub(super) const WALL: Tgi = Tgi {
    type_id: catalog_wall::TYPE,
    group: 0,
    instance: catalog_wall::BASEMENT,
};
/// The catalog covering `BasementFloor`.
const FLOOR: Tgi = Tgi {
    type_id: catalog_wall::FINISH_TYPE,
    group: 0,
    instance: 0x3F02_1C63_B16E_E2F4,
};

/// Each side of a tile: the sector at it, the way over it, and both ends.
const SIDES: [(usize, [i32; 2], [[i32; 2]; 2]); 4] = [
    (0, [0, -1], [[0, 0], [1, 0]]),
    (1, [1, 0], [[1, 0], [1, 1]]),
    (2, [0, 1], [[0, 1], [1, 1]]),
    (3, [-1, 0], [[0, 0], [0, 1]]),
];
const DIAGONALS: [[[i32; 2]; 2]; 2] = [[[0, 0], [1, 1]], [[0, 1], [1, 0]]];

impl Workspace {
    /// Every wall that stands on a level before the edit, and its product.
    pub(super) fn standing(&self, level: i32) -> Result<BTreeMap<rooms::Edge, Option<Tgi>>> {
        let graph = self.key(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP);
        let graph = lot::parse_walls(&bytes(&self.package, graph)?.context("missing wall graph")?)?;
        let attributes = self.key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf);
        let attributes = bytes(&self.package, attributes)?.context("missing wall attributes")?;
        let attributes = lot::parse_wall_edge_attributes(&attributes)?;
        let keys = lot::parse_key_table(&self.key_data)?.keys;
        let mut standing = BTreeMap::new();
        for edge in &graph.edges {
            let ends = edge.vertices.map(|id| &graph.vertices[&id]);
            if ends.iter().all(|end| end.floor == level) {
                let [a, b] = ends.map(|end| end.position.map(|n| (2. * n).round() as i32));
                let row = attributes.get(&edge.id);
                let product = row.and_then(|row| keys.get(&row.metadata)).copied();
                standing.insert(rooms::ordered(a, b), product);
            }
        }
        Ok(standing)
    }

    /// A stream with the changes of the edit so far.
    fn current(&self, key: Tgi) -> Result<Option<Vec<u8>>> {
        match self.streams.get(&key) {
            Some(raw) => Ok(Some(raw.clone())),
            None => self.saved(key),
        }
    }

    /// The edges between dug and solid ground on a level.
    pub(super) fn ground_edges(&self, level: i32) -> Result<BTreeSet<rooms::Edge>> {
        let raw = self.current(basement_mask_key(self.lot))?;
        let (Some(raw), Ok(below)) = (raw, u32::try_from(-1 - level)) else {
            return Ok(BTreeSet::new());
        };
        let mask = FloorMask::parse_basement(&raw)?;
        let [width, depth, _] = mask.dimensions();
        let mut dug = BTreeMap::new();
        for x in 0..i32::try_from(width)? {
            for z in 0..i32::try_from(depth)? {
                let sectors = mask.sectors([x, z], below).unwrap_or(0);
                let sectors = (0..4).filter(|sector| sectors & (1 << sector) != 0);
                dug.extend(sectors.map(|sector| ((x, z, sector), 0)));
            }
        }
        Ok(edges(&dug).into_keys().collect())
    }

    /// Brings the walls and the floor up to the tiles that the edit dug or
    /// filled. A level that the lot could not get has only its mask.
    pub(super) fn finish_basement(&mut self) -> Result<()> {
        let tiles = std::mem::take(&mut self.dug);
        if tiles.is_empty() {
            return Ok(());
        }
        // A houseboat has the floor of its deck.
        let floor = if self.houseboat {
            crate::saved_native_reader::lot_state::deck::default_floor()
        } else {
            Some(FLOOR)
        };
        // `BasementFloor` and the finish of the walls have no designs to paint.
        let painted = |floor| swap::preset(2, floor, u32::MAX).is_some();
        let floor = floor.map(|floor| (floor, painted(floor)));
        let raw_decks = self.current(deck_foundation_key(self.lot))?;
        let pools = match &raw_decks {
            Some(raw) => decks_of(raw, POOL, &mut Kinds::default())?,
            None => BTreeMap::new(),
        };
        let decks = raw_decks.as_deref().map(DeckFoundationLayer::parse);
        let decks = decks.transpose()?;
        let levels: BTreeSet<i32> = tiles.iter().map(|&(level, _)| level).collect();
        for level in levels {
            let Ok(layer) = self.layer(level) else {
                continue;
            };
            let raw = self.stream(basement_mask_key(self.lot))?.clone();
            let mask = FloorMask::parse_basement(&raw)?;
            let below = u32::try_from(-1 - level)?;
            // Beyond the lot nothing is dug.
            let is_dug = |at: [i32; 2], sector: usize| {
                let sectors = mask.sectors(at, below).unwrap_or(0);
                sectors & (1 << sector) != 0
            };
            let standing = self.standing(level)?;
            let pools = pools.get(&layer).map(edges).unwrap_or_default();
            let mut edits = BTreeMap::new();
            for &(_, at) in tiles.iter().filter(|(of, _)| *of == level) {
                let [x, z] = at.map(|n| n as i32);
                let dug = is_dug([x, z], 0);
                let sides = SIDES.map(|(sector, [dx, dz], ends)| {
                    let beyond = is_dug([x + dx, z + dz], (sector + 2) % 4);
                    (ends, dug != beyond)
                });
                // Only a tile that was dug in part has a wall across it.
                let across = DIAGONALS.map(|ends| (ends, false));
                for (ends, wanted) in sides.into_iter().chain(across) {
                    let [a, b] = ends.map(|[dx, dz]| [x + dx, z + dz]);
                    let edge = rooms::ordered(a.map(|n| 2 * n), b.map(|n| 2 * n));
                    let stands = standing.get(&edge);
                    if wanted && stands.is_none() {
                        edits.insert([a, b], Some(WALL));
                    } else if !wanted && stands == Some(&Some(WALL)) {
                        // A pool built against the basement has no wall of its own there.
                        match pools.get(&edge).map(|&product| wall_around(product)) {
                            None => _ = edits.insert([a, b], None),
                            Some(Ok(wall)) => _ = edits.insert([a, b], Some(wall)),
                            Some(Err(error)) => {
                                eprintln!("A pool keeps the wall of its basement: {error:#}");
                            }
                        }
                    }
                }
                let decks = decks
                    .as_ref()
                    .and_then(|decks| decks.products([x, z], layer));
                self.basement_floor(at, level, dug, floor, decks)?;
            }
            for ([a, b], product) in edits {
                let floor = level;
                let mut put = |product| {
                    self.walls.push(walls::Segment {
                        a,
                        b,
                        floor,
                        product,
                    });
                };
                // A new edge gets the finish of its own product.
                if let Some(wall) = product.filter(|&wall| wall != WALL) {
                    put(None);
                    self.basin.walls.insert(wall);
                }
                put(product);
            }
        }
        Ok(())
    }

    fn basement_floor(
        &mut self,
        at: [u32; 2],
        level: i32,
        dug: bool,
        floor: Option<(Tgi, bool)>,
        decks: Option<[i32; 4]>,
    ) -> Result<()> {
        let layer = self.layer(level)?;
        for sector in 0..4 {
            let bit = 1 << sector;
            if dug {
                let Some((floor, painted)) = floor else {
                    continue;
                };
                if self.covering(at, layer, sector)?.is_none() {
                    self.floor(at, level, bit, Some(floor))?;
                    if painted {
                        self.basin.lay(floor, layer, at, bit);
                    }
                }
            } else if decks.map_or(true, |decks| decks[sector] == -1) {
                // The bottom of a pool stays with its water.
                self.floor(at, level, bit, None)?;
                self.no_slab(at, layer, bit)?;
                self.basin.strip(layer, at, bit);
            }
        }
        Ok(())
    }
}
