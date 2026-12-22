//! A pool is dug one level below its surface. The engine puts a wall of the
//! pool's own product on each side of it, and these walls make its rooms.

use anyhow::ensure;

use super::{
    bytes, lot,
    platforms::{decks, edges, Decks, Kinds},
    rooms, types, walls, BTreeMap, BTreeSet, Context, Result, Tgi, Workspace, READERS,
};
use crate::save_handles::WALL_QUERY_GRAPH_GROUP;
use lot::floors::deck_foundation_key;
use oh_formats::{catalog_foundation, catalog_wall};

/// Catalog kind of the pool foundations.
pub(in crate::saved_native_reader) const POOL: u32 = 3;
/// Catalog kind of the foundations of built fountains.
pub(in crate::saved_native_reader) const BUILT_FOUNTAIN: u32 = 6;

const CURVE_ROW: usize = 27;

/// The catalog wall around a foundation, which has the same instance. The
/// deck grid holds only the low half of that.
fn wall_around(product: i32) -> Result<Tgi> {
    let vfs = crate::resources::player_vfs()?;
    let instance = vfs
        .iter_type(catalog_foundation::TYPE)
        .map(|entry| entry.tgi().instance)
        .filter(|&instance| instance as u32 == product as u32)
        .min()
        .context("unknown foundation")?;
    let wall = Tgi {
        type_id: catalog_wall::TYPE,
        group: 0,
        instance,
    };
    crate::resources::read_installed_resource(wall).context("no wall for the foundation")?;
    Ok(wall)
}

/// The tiles that a curved corner takes.
pub(in crate::saved_native_reader) fn curve_tiles(
    curve: &lot::pools::Curve,
) -> impl Iterator<Item = [i32; 2]> {
    let [x, z] = curve.anchor.map(|n| n.round() as i32);
    let [width, depth] = curve.size.map(|n| n as i32);
    let (xs, zs) = match curve.direction {
        2 => (x..x + depth, z - width..z),
        4 => (x - width..x, z - depth..z),
        6 => (x - depth..x, z..z + width),
        _ => (x..x + width, z..z + depth),
    };
    xs.flat_map(move |x| zs.clone().map(move |z| [x, z]))
}

/// The table without the curves that lost a tile of water, or `None` if all
/// of them stay.
fn without_broken_curves(
    raw: &[u8],
    whole: impl Fn(&lot::pools::Curve) -> bool,
) -> Result<Option<Vec<u8>>> {
    let kept: Vec<_> = lot::pools::parse(raw)?.iter().map(whole).collect();
    if kept.iter().all(|&kept| kept) {
        return Ok(None);
    }
    let mut table = raw[..4].to_vec();
    let count = kept.iter().filter(|&&kept| kept).count();
    table.extend(u32::try_from(count)?.to_le_bytes());
    for (row, kept) in raw[8..].chunks_exact(CURVE_ROW).zip(kept) {
        if kept {
            table.extend(row);
        }
    }
    Ok(Some(table))
}

impl Workspace {
    /// The level that water with its surface on `surface` is dug on.
    pub(in super::super) fn water_level(&self, surface: i32) -> Result<i32> {
        let level = surface - 1;
        if self.layer(level).is_err() {
            // Like any place where nothing can be built, it only refuses the edit.
            let mut readers = READERS.lock().map_err(|_| anyhow::anyhow!("no reader"))?;
            let reader = readers.active.as_mut().context("no reader")?;
            if reader.dry_lots.insert(self.lot) {
                let lot = self.lot;
                eprintln!("PoolToolWithoutLevelBelow: lot {lot:016X} has no level {level}");
            }
            anyhow::bail!("no level for the water");
        }
        Ok(level)
    }

    /// Puts up and takes down the walls of the pools that the edit changed.
    pub(super) fn finish_pools(&mut self) -> Result<()> {
        let deck = deck_foundation_key(self.lot);
        let Some(raw) = self.streams.get(&deck) else {
            return Ok(());
        };
        let mut kinds = Kinds::default();
        let after = decks(raw, POOL, &mut kinds)?;
        let fountains = decks(raw, BUILT_FOUNTAIN, &mut kinds)?;
        self.drop_broken_curves(&[&after, &fountains])?;
        let before = match bytes(&self.package, deck)? {
            Some(raw) => decks(&raw, POOL, &mut kinds)?,
            None => BTreeMap::new(),
        };
        if before == after {
            return Ok(());
        }
        let graph = self.key(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP);
        let graph = lot::parse_walls(&bytes(&self.package, graph)?.context("missing wall graph")?)?;
        let attributes = self.key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf);
        let attributes = bytes(&self.package, attributes)?.context("missing wall attributes")?;
        let attributes = lot::parse_wall_edge_attributes(&attributes)?;
        let keys = lot::parse_key_table(&self.key_data)?.keys;

        let layers: BTreeSet<u32> = before.keys().chain(after.keys()).copied().collect();
        for layer in layers {
            let level = self.levels[0] + i32::try_from(layer)?;
            let area = |decks: &Decks| decks.get(&layer).cloned().unwrap_or_default();
            let [old, new] = [&before, &after].map(area);
            if old == new {
                continue;
            }
            // Every wall that stands on this level and its product.
            let mut standing = BTreeMap::<rooms::Edge, Option<Tgi>>::new();
            for edge in &graph.edges {
                let ends = edge.vertices.map(|id| &graph.vertices[&id]);
                if ends.iter().all(|end| end.floor == level) {
                    let [a, b] = ends.map(|end| end.position.map(|n| (2. * n).round() as i32));
                    let row = attributes.get(&edge.id);
                    let product = row.and_then(|row| keys.get(&row.metadata)).copied();
                    standing.insert(rooms::ordered(a, b), product);
                }
            }
            let [old, new] = [old, new].map(|area| edges(&area));
            for (&ends, &product) in &old {
                let wall = wall_around(product)?;
                if !new.contains_key(&ends) && standing.get(&ends) == Some(&Some(wall)) {
                    self.pool_side(ends, level, None)?;
                }
            }
            for (&ends, &product) in &new {
                if !standing.contains_key(&ends) {
                    self.pool_side(ends, level, Some(wall_around(product)?))?;
                }
            }
        }
        Ok(())
    }

    fn drop_broken_curves(&mut self, water: &[&Decks]) -> Result<()> {
        let key = lot::pools::resource_key(self.lot);
        let raw = match self.streams.get(&key) {
            Some(raw) => raw.clone(),
            None => match bytes(&self.package, key)? {
                Some(raw) => raw,
                None => return Ok(()),
            },
        };
        let whole = |curve: &lot::pools::Curve| {
            let Ok(layer) = self.layer(curve.base_level) else {
                return false;
            };
            let is_water = |[x, z]: [i32; 2]| {
                let mut areas = water.iter().filter_map(|decks| decks.get(&layer));
                areas.any(|area| area.contains_key(&(x, z, 0)))
            };
            curve_tiles(curve).all(is_water)
        };
        if let Some(table) = without_broken_curves(&raw, whole)? {
            self.streams.insert(key, table);
        }
        Ok(())
    }

    fn pool_side(&mut self, ends: rooms::Edge, level: i32, product: Option<Tgi>) -> Result<()> {
        ensure!(
            ends.iter().flatten().all(|n| n % 2 == 0),
            "a pool of a part of a tile"
        );
        let [a, b] = ends.map(|end| end.map(|n| n / 2));
        self.walls.push(walls::Segment {
            a,
            b,
            floor: level,
            product,
        });
        Ok(())
    }
}
