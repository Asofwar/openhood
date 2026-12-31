//! A pool is dug one level below its surface. The engine puts a wall of the
//! pool's own product on each side of it, and these walls make its rooms.

use anyhow::ensure;

use super::{
    bytes, lot,
    platforms::{decks, edges, Decks, Kinds, Sector},
    rooms, types, walls, BTreeMap, BTreeSet, Context, Result, Tgi, Workspace,
};
use crate::{
    design::swap::{self, Paint},
    save_handles::WALL_QUERY_GRAPH_GROUP,
};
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

/// The covering that the catalog lays on the bottom of a pool or a fountain.
fn bottom_of(product: i32) -> Result<Tgi> {
    let key = crate::catalog_products::lists::deck_product(product).context("no foundation")?;
    let data = crate::resources::read_installed_resource(key)?;
    catalog_foundation::floor(&data)?.context("no floor for the foundation")
}

/// The sectors of a layer by tile.
type Cells = BTreeMap<[u32; 2], u8>;

/// What an edit does by itself around new and old water.
#[derive(Default)]
pub(super) struct Basin {
    /// The covering that it laid on the bottom, by product and layer.
    laid: BTreeMap<(Tgi, u32), Cells>,
    /// How many sectors with such a covering went with the water.
    taken: BTreeMap<Tgi, u32>,
    /// Every sector that lost its bottom.
    bare: BTreeMap<u32, Cells>,
    /// The products of the walls that it put up.
    walls: BTreeSet<Tgi>,
}

impl Basin {
    /// The part of the price of the coverings that nobody pays or gets back.
    pub(super) fn free(&self, returned: f32, cost: impl Fn(Tgi) -> f32) -> f32 {
        let sectors = |cells: &Cells| cells.values().map(|mask| mask.count_ones()).sum::<u32>();
        let laid = self.laid.iter();
        let laid = laid.map(|(&(key, _), cells)| cost(key) * sectors(cells) as f32);
        let taken = self.taken.iter();
        let taken = taken.map(|(&key, &count)| cost(key) * count as f32 * returned);
        laid.sum::<f32>() - taken.sum::<f32>()
    }
}

impl super::Change {
    /// The first designs of the coverings on the bottom and the sides of new
    /// water, which the grids do not name.
    pub(in super::super) fn basin_paint(&self) -> Result<Option<Paint>> {
        let mut edges = Vec::new();
        if !self.basin.walls.is_empty() {
            let [old, new] = self.pair(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP)?;
            let [_, rows] = self.pair(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf)?;
            let [_, keys] = self.pair(types::LOT_KEYS, 0)?;
            let known: BTreeSet<u32> = match old {
                Some(raw) => lot::parse_walls(&raw)?.edges.iter().map(|e| e.id).collect(),
                None => BTreeSet::new(),
            };
            let rows = lot::parse_wall_edge_attributes(&rows.context("no wall attributes")?)?;
            let keys = lot::parse_key_table(&keys.context("no key table")?)?.keys;
            let mut coverings = BTreeMap::new();
            for &wall in &self.basin.walls {
                let data = crate::resources::read_installed_resource(wall)?;
                if let Some(covering) = catalog_wall::default_finish(&data)? {
                    coverings.insert(wall, covering);
                }
            }
            for edge in lot::parse_walls(&new.context("no wall graph")?)?.edges {
                let wall = rows.get(&edge.id).and_then(|row| keys.get(&row.metadata));
                let covering = wall.and_then(|wall| coverings.get(wall));
                if let (Some(&covering), false) = (covering, known.contains(&edge.id)) {
                    edges.push((edge.id, covering));
                }
            }
        }
        let laid = self.basin.laid.iter();
        let bare = self.basin.bare.iter();
        let floors = laid
            .map(|(&(key, layer), cells)| (layer, cells, key))
            .chain(bare.map(|(&layer, cells)| (layer, cells, super::floors::EMPTY)));
        let floors: Vec<_> = floors.collect();
        if floors.is_empty() && edges.is_empty() {
            return Ok(None);
        }
        let paint = swap::first_designs(self.lot, &floors, &edges);
        Ok(Some(paint.context("a covering of the pool has no design")?))
    }
}

type Place = (u32, Sector);

/// The water of a lot by layer and sector, and the tiles under curved corners.
struct Basins {
    water: BTreeMap<Place, i32>,
    bent: BTreeSet<(u32, [i32; 2])>,
}

fn water(decks: [&Decks; 2]) -> BTreeMap<Place, i32> {
    let layers = decks.into_iter().flatten();
    layers
        .flat_map(|(&layer, area)| area.iter().map(move |(&at, &deck)| ((layer, at), deck)))
        .collect()
}

impl Basins {
    fn new(decks: [&Decks; 2], curves: Option<&[u8]>, lowest: i32) -> Result<Self> {
        let curves = curves.map(lot::pools::parse).transpose()?;
        let mut bent = BTreeSet::new();
        for curve in curves.unwrap_or_default() {
            if let Ok(layer) = u32::try_from(i64::from(curve.base_level) - i64::from(lowest)) {
                bent.extend(curve_tiles(&curve).map(|tile| (layer, tile)));
            }
        }
        let water = water(decks);
        Ok(Self { water, bent })
    }

    fn opens(&self, place: Place) -> bool {
        let (layer, (x, z, _)) = place;
        self.water.contains_key(&place) && !self.bent.contains(&(layer, [x, z]))
    }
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
    /// The level that water with its surface on `surface` is dug on. A lot
    /// without it gets it with the edit.
    pub(in super::super) fn water_level(&mut self, surface: i32) -> Result<i32> {
        let level = surface - 1;
        if let Err(error) = self.dig_to(level) {
            // Like any place where nothing can be built, it only refuses the edit.
            self.log_dry("PoolToolWithoutLevelBelow", level, &error)?;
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
        let (mut before, mut old_fountains) = (Decks::new(), Decks::new());
        if let Some(raw) = self.saved(deck)? {
            before = decks(&raw, POOL, &mut kinds)?;
            old_fountains = decks(&raw, BUILT_FOUNTAIN, &mut kinds)?;
        }
        self.finish_basins([&before, &old_fountains], [&after, &fountains])?;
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
                    let wall = wall_around(product)?;
                    self.basin.walls.insert(wall);
                    self.pool_side(ends, level, Some(wall))?;
                }
            }
        }
        Ok(())
    }

    /// Opens the floor over new water and lays the bottom that its foundation
    /// names. Both go with the water. Under a curved corner the floor stays,
    /// because its rim is drawn from it.
    fn finish_basins(&mut self, before: [&Decks; 2], after: [&Decks; 2]) -> Result<()> {
        let key = lot::pools::resource_key(self.lot);
        let old = Basins::new(
            before,
            bytes(&self.package, key)?.as_deref(),
            self.levels[0],
        )?;
        let new = match self.streams.get(&key) {
            Some(table) => Basins::new(after, Some(table), self.levels[0])?,
            None => Basins {
                water: water(after),
                bent: old.bent.clone(),
            },
        };
        let mut bottoms = BTreeMap::<i32, Tgi>::new();
        let places: BTreeSet<_> = old.water.keys().chain(new.water.keys()).copied().collect();
        for place in places {
            let (layer, (x, z, sector)) = place;
            let at = [u32::try_from(x)?, u32::try_from(z)?];
            let (bit, level) = (1 << sector, self.levels[0] + i32::try_from(layer)?);
            if old.opens(place) != new.opens(place) {
                self.mask(at, layer + 1, bit, !new.opens(place))?;
            }
            let (product, new_water) = match (old.water.get(&place), new.water.get(&place)) {
                (None, Some(&product)) => (product, true),
                (Some(&product), None) => (product, false),
                _ => continue,
            };
            let bottom = match bottoms.get(&product) {
                Some(&bottom) => bottom,
                None => *bottoms.entry(product).or_insert(bottom_of(product)?),
            };
            let laid = self.covering(at, layer, sector)?;
            if new_water {
                if laid.is_none() {
                    self.floor(at, level, bit, Some(bottom))?;
                    let cells = self.basin.laid.entry((bottom, layer)).or_default();
                    *cells.entry(at).or_default() |= bit;
                }
            } else {
                if laid == Some(self.ordinal(bottom)?) {
                    *self.basin.taken.entry(bottom).or_default() += 1;
                }
                self.floor(at, level, bit, None)?;
                self.no_slab(at, layer, bit)?;
                let cells = self.basin.bare.entry(layer).or_default();
                *cells.entry(at).or_default() |= bit;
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

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use super::{
        super::{price::RETURNED, Stream},
        *,
    };
    use crate::{
        route_search::height::foundation::Deck, save_resource_scope,
        saved_native_reader::TEST_WORLD,
    };
    use lot::floors::DeckFoundationLayer;
    use oh_dbpf::Package;

    /// A park of Sunset Valley with a pool, whose description is older than the
    /// foundation layers of basements.
    const PARK: u64 = 0x0908_0021_70D5_7180;

    /// `OPENHOOD_TEST_EDITS` takes the streams of the edit for the renderer's
    /// `a_pool_of_the_editor_is_drawn_on_its_storey`.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn the_pools_of_an_old_lot_keep_their_level_and_get_a_new_one() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        let _world = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::resources::oh_xml_enable(Some(no_xml));
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("no game")?;
        let world = "GameData/Shared/NonPackaged/Worlds/Sunset Valley.world";
        let package = Arc::new(Package::open(Path::new(&game).join(world))?);
        let stream = |type_id| {
            let instance = PARK;
            let key = Tgi {
                type_id,
                group: 0,
                instance,
            };
            bytes(&package, key)?.context("no stream")
        };
        let desc = stream(types::LDES)?;
        let desc = lot::parse_description(&desc)?;
        assert_eq!((desc.version, desc.level_range), (32, [-1, 3]));
        let plot = stream(types::LOT_LOCATION)?;
        let plot = oh_formats::lot_routing::parse(&plot)?.placement();
        let vfs = crate::resources::player_vfs()?;
        let mut foundations = vfs.iter_type(catalog_foundation::TYPE);
        let product = foundations.find(|entry| {
            let data = vfs.read(entry);
            data.is_ok_and(|data| catalog_foundation::kind(&data) == Ok(POOL))
        });
        let product = product.context("no pool")?.tgi();

        let key = deck_foundation_key(PARK);
        let stock = bytes(&package, key)?.context("no foundations")?;
        let count = |layer: u32, raw: &[u8]| -> Result<usize> {
            let decks = decks(raw, POOL, &mut Kinds::default())?;
            Ok(decks.get(&layer).map_or(0, BTreeMap::len))
        };
        let old = count(0, &stock)?;
        assert!(old > 0);

        let mut work = Workspace::over(package.clone(), plot)?;
        let level = work.water_level(1)?;
        let block = |[x, z]: [u32; 2], side: u32| {
            (0..side * side).map(move |at| [x + at / side, z + at % side])
        };
        let flat = |&at: &[u32; 2]| {
            let mut points = block(at, 4).map(|point| point.map(|n| n as f32));
            let first = points.next().unwrap();
            [level, level + 1].iter().all(|&level| {
                let height = |point| work.point(point, level).unwrap()[1];
                points.clone().all(|point| height(point) == height(first))
            })
        };
        let [width, depth] = desc.dimensions;
        let mut corners = (0..width - 3).flat_map(|x| (0..depth - 3).map(move |z| [x, z]));
        let corner = corners.find(flat).context("no flat place")?;
        let tiles: Vec<_> = block(corner, 3).collect();
        for &tile in &tiles {
            work.deck(tile, level, 15, Some(product))?;
        }
        let change = work.finish()?.context("nothing changed")?;
        let edit = change.streams.iter().find(|edit| edit.key == key);
        let edit = edit.context("no new foundations")?;
        // Undo puts back the very stream of the world.
        assert_eq!(edit.before.as_ref(), Some(&stock));
        let layers = DeckFoundationLayer::parse(&edit.after)?.dimensions()[2];
        assert_eq!(layers, 5);
        assert_eq!([count(0, &edit.after)?, count(1, &edit.after)?], [old, 36]);

        // Only the new tiles are paid for.
        let _mount = save_resource_scope::mount_saved_world(package.clone(), None, None)?;
        let foundation = |key: Tgi| f32::from(u8::from(key.type_id == catalog_foundation::TYPE));
        assert_eq!(change.price(RETURNED, &foundation)?, 9.);

        // The scripts find both pools on their levels.
        let staged = change.staged(&package)?;
        let deck = Deck::read(
            &staged,
            PARK,
            desc.dimensions,
            desc.level_range,
            desc.version,
        );
        for tile in tiles.iter().map(|tile| tile.map(|at| at as i32)) {
            let kinds = [-1, 0, 1].map(|level| deck.material(tile, level).unwrap());
            assert_eq!(kinds, [None, Some(POOL), None]);
        }
        // Another edit starts from the layers of the first one.
        let mut work = Workspace::over(staged, plot)?;
        for &tile in &tiles {
            work.deck(tile, level, 15, None)?;
        }
        let removal = work.finish()?.context("nothing changed")?;
        let edit = removal.streams.iter().find(|edit| edit.key == key);
        let after = &edit.context("no new foundations")?.after;
        assert_eq!([count(0, after)?, count(1, after)?], [old, 0]);

        // A lot of the same world that has nothing below the ground.
        let package = Arc::new(Package::open(Path::new(&game).join(world))?);
        let lots = package.entries().iter().map(|entry| entry.tgi);
        let (mut count, mut priced) = (0, 0);
        for key in lots.filter(|key| key.type_id == types::LDES) {
            let lot = key.instance;
            let raw = bytes(&package, key)?.context("no lot")?;
            let desc = lot::parse_description(&raw)?;
            let plot = lot::companion_key(key, types::LOT_LOCATION);
            let plot = bytes(&package, plot)?.context("no place")?;
            let plot = oh_formats::lot_routing::parse(&plot)?.placement();
            let mut work = Workspace::over(package.clone(), plot)?;
            let [low, high] = desc.level_range;
            assert_eq!(work.water_level(low)?, low - 1);
            // Nothing is built yet, so the lot stays.
            assert!(work.finish()?.is_none());
            let mut work = Workspace::over(package.clone(), plot)?;
            let level = work.water_level(low)?;
            work.deck([1, 1], level, 15, Some(product))?;
            let change = work.finish()?.with_context(|| format!("lot {lot:X}"))?;
            for stream in &change.streams {
                assert_eq!(
                    stream.before,
                    bytes(&package, stream.key)?,
                    "{}",
                    stream.key
                );
            }
            let staged = change.staged(&package)?;
            let new = bytes(&staged, key)?.context("no lot")?;
            let new = lot::parse_description(&new)?;
            assert_eq!(new.level_range, [low - 1, high]);
            assert_eq!((new.text_keys, new.tail), (desc.text_keys, desc.tail));
            let deck = Deck::read(&staged, lot, desc.dimensions, new.level_range, desc.version);
            assert_eq!(deck.material([1, 1], low - 1).unwrap(), Some(POOL));
            // Neither the older floors nor the older decks are paid again.
            assert_eq!(change.price(RETURNED, &foundation)?, 1., "lot {lot:X}");
            priced += usize::from(change.streams.len() > 10);
            count += 1;
        }
        eprintln!("LOTS {count}");
        assert!(count > 50 && priced == count);

        if let Some(directory) = std::env::var_os("OPENHOOD_TEST_EDITS") {
            for Stream { key, after, .. } in &change.streams {
                let [kind, group] = [key.type_id, key.group];
                let name = format!("01_{kind:08X}_{group:08X}_{PARK:016X}");
                std::fs::write(Path::new(&directory).join(name), after)?;
            }
        }
        Ok(())
    }
}
