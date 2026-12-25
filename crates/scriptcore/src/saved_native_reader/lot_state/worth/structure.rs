//! Price the saved building using its own key ordinals and the installed
//! catalog. Wall sides and floor sectors may have newer in-memory finishes.
use super::{Item, Rooms, FENCE};
use oh_dbpf::{IndexEntry, Package, Tgi};
use oh_formats::{catalog_foundation, catalog_wall, lot, objd, types};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

const FLOOR_PALETTE: (u32, u32) = (0x0553_ead4, 0x0093_d9d1);
const WALL_PALETTE: (u32, u32) = (0xf12e_5e12, 0x002e_7df7);
const WALL_ATTRIBUTES: (u32, u32) = (types::LOT_WALL_ATTRIBUTES, 0x002f_dacf);

struct Source<'a> {
    id: u64,
    package: &'a Package,
    entries: HashMap<Tgi, &'a IndexEntry>,
    keys: BTreeMap<u16, Tgi>,
}

impl<'a> Source<'a> {
    fn new(package: &'a Package, id: u64) -> Self {
        let mut source = Self {
            id,
            package,
            entries: package
                .entries()
                .iter()
                .filter(|entry| entry.tgi.instance == id)
                .map(|entry| (entry.tgi, entry))
                .collect(),
            keys: BTreeMap::new(),
        };
        source.keys = source
            .pair((types::LOT_KEYS, 0))
            .and_then(|bytes| Some(lot::parse_key_table(&bytes).ok()?.keys))
            .unwrap_or_default();
        source
    }

    fn bytes(&self, key: Tgi) -> Option<Cow<'a, [u8]>> {
        self.package.read(self.entries.get(&key)?).ok()
    }

    fn pair(&self, (type_id, group): (u32, u32)) -> Option<Cow<'a, [u8]>> {
        self.bytes(Tgi {
            type_id,
            group,
            instance: self.id,
        })
    }

    fn finish<const N: usize>(
        &self,
        palette: &BTreeMap<u16, lot::FinishPaletteEntry<N>>,
        index: u16,
    ) -> Option<Tgi> {
        self.keys
            .get(palette.get(&index)?.key_ordinals.first()?)
            .copied()
    }
}

#[derive(Clone, Copy, Default)]
struct Product {
    price: f32,
    kind: u32,
}

fn catalog_entry(key: Tgi) -> Option<Product> {
    let bytes = crate::object_factory::catalog_resource(key).ok()??;
    let (price, kind) = match key.type_id {
        catalog_wall::FINISH_TYPE => (objd::finish_product(&bytes).ok()?.price, 0),
        catalog_wall::TYPE => (
            objd::build::product(key.type_id, &bytes).ok()?.price,
            catalog_wall::parse(&bytes).ok()?.kind,
        ),
        catalog_foundation::TYPE | types::STAIR_STYLE | objd::build::FENCE => {
            let product = objd::build::product(key.type_id, &bytes).ok()?;
            (product.price, product.build?.kind)
        }
        _ => return None,
    };
    Some(Product { price, kind })
}

#[derive(Default)]
struct Catalog(HashMap<Tgi, Product>);

impl Catalog {
    fn get(&mut self, key: Tgi) -> Product {
        *self
            .0
            .entry(key)
            .or_insert_with(|| catalog_entry(key).unwrap_or_default())
    }

    fn finish(&mut self, key: Option<Tgi>) -> f32 {
        key.filter(|k| k.type_id == catalog_wall::FINISH_TYPE)
            .map_or(0., |key| self.get(key).price)
    }
}

fn foundations() -> Option<&'static HashMap<i32, Product>> {
    static PRICES: OnceLock<HashMap<i32, Product>> = OnceLock::new();
    let vfs = crate::resources::player_vfs().ok()?;
    Some(PRICES.get_or_init(|| {
        let mut keys: Vec<_> = vfs
            .iter_type(catalog_foundation::TYPE)
            .map(|e| e.tgi())
            .collect();
        keys.sort_by_key(|k| k.instance);
        let mut prices = HashMap::new();
        for key in keys {
            if let Some(product) = catalog_entry(key) {
                prices.entry(key.instance as i32).or_insert(product);
            }
        }
        prices
    }))
}

fn fence_prices() -> Option<&'static HashMap<Tgi, f32>> {
    static PRICES: OnceLock<HashMap<Tgi, f32>> = OnceLock::new();
    let vfs = crate::resources::player_vfs().ok()?;
    Some(PRICES.get_or_init(|| {
        let mut resources: Vec<_> = vfs.iter_type(objd::build::FENCE).collect();
        resources.sort_by_key(|e| e.tgi().instance);
        let mut prices = HashMap::new();
        for resource in resources {
            let Ok(bytes) = vfs.read(&resource) else {
                continue;
            };
            if let Ok((Some(segment), fence)) = objd::build::fence_segment(&bytes) {
                prices.entry(segment).or_insert(fence.price);
            }
        }
        prices
    }))
}

fn fences(items: &[Item], rooms: &Rooms) -> i32 {
    let mut sum = 0.;
    for item in items {
        if item.product.build & FENCE == 0 || !rooms.includes_item(item) {
            continue;
        }
        if let Some(&price) = item.key.and_then(|key| fence_prices()?.get(&key)) {
            sum += price;
        }
    }
    sum as i32
}

struct Space<'a> {
    rooms: &'a Rooms,
    grid: Option<lot::rooms::RoomGrid<'a>>,
    deck: Option<lot::floors::DeckFoundationLayer<'a>>,
    lowest: i32,
}

impl Space<'_> {
    fn foundation(&self, tile: [i32; 2], layer: u32, sector: usize) -> Option<Product> {
        let key = self.deck.as_ref()?.products(tile, layer)?[sector];
        if key == -1 {
            return None;
        }
        foundations()?.get(&key).copied()
    }

    fn includes(&self, tile: [i32; 2], layer: u32, sector: usize) -> bool {
        if !self.rooms.private_only {
            return true;
        }
        let Some(grid) = &self.grid else { return false };
        if !self
            .rooms
            .includes(grid.room_in_sector(tile, layer, sector))
        {
            return false;
        }
        // A basement foundation is outside the apartment on the ground
        // level. Decks supporting another floor inherit its public status.
        match self.foundation(tile, layer, sector).map(|p| p.kind) {
            Some(1 | 2) if self.lowest + layer as i32 == 0 => false,
            Some(3 | 6) if layer + 1 < grid.dimensions()[2] => self
                .rooms
                .includes(grid.room_in_sector(tile, layer + 1, sector)),
            _ => true,
        }
    }

    fn point(&self, [x, z]: [f32; 2], level: i32) -> bool {
        if !self.rooms.private_only {
            return true;
        }
        let Ok(layer) = u32::try_from(level.wrapping_sub(self.lowest)) else {
            return false;
        };
        let dx = x - x.floor();
        let dz = z - z.floor();
        let sector = match (dx > dz, 1. - dx > dz) {
            (true, true) => 0,
            (true, false) => 1,
            (false, false) => 2,
            (false, true) => 3,
        };
        self.includes([x.floor() as i32, z.floor() as i32], layer, sector)
    }

    fn wall(&self, graph: &lot::Walls, [a, b]: [u32; 2]) -> bool {
        if !self.rooms.private_only {
            return true;
        }
        let (Some(a), Some(b)) = (graph.vertices.get(&a), graph.vertices.get(&b)) else {
            return false;
        };
        let [x, z] = a.position;
        let dx = b.position[0] - x;
        let dz = b.position[1] - z;
        let middle = [x + 0.5 * dx, z + 0.5 * dz];
        let offset = 0.2 / dx.hypot(dz).max(1.);
        [offset, -offset]
            .into_iter()
            .all(|sign| self.point([middle[0] + sign * dz, middle[1] - sign * dx], a.floor))
    }

    fn foundation_amount(&self, apartment: bool) -> i32 {
        let Some(deck) = &self.deck else { return 0 };
        let [width, depth, levels] = deck.dimensions();
        let mut sum = 0.;
        for layer in 0..levels {
            for x in 0..width {
                for z in 0..depth {
                    let tile = [x as i32, z as i32];
                    let Some(products) = deck.products(tile, layer) else {
                        continue;
                    };
                    for (sector, key) in products.into_iter().enumerate() {
                        if key == -1 || !self.includes(tile, layer, sector) {
                            continue;
                        }
                        if let Some(product) = foundations().and_then(|all| all.get(&key)) {
                            let price = f64::from(product.price) * 0.25;
                            sum += if apartment { price.trunc() } else { price };
                        }
                    }
                }
            }
        }
        sum as i32
    }
}

fn floor_amount(source: &Source<'_>, space: &Space<'_>, catalog: &mut Catalog) -> i32 {
    let palette = source
        .pair(FLOOR_PALETTE)
        .and_then(|bytes| lot::parse_floor_finish_palette(&bytes).ok())
        .unwrap_or_default();
    let changed = crate::design::swap::has_floor_changes(source.id);
    let mut sum = 0.;
    if !changed && !space.rooms.private_only {
        for (index, finish) in &palette {
            let key = source.finish(&palette, *index);
            sum += f64::from(catalog.finish(key)) * f64::from(finish.use_count);
        }
    } else if let Some(bytes) = source.bytes(lot::floors::floor_pattern_key(source.id)) {
        let Ok(patterns) = lot::parse_floor_patterns(&bytes) else {
            return 0;
        };
        for layer in 0..patterns.levels {
            for x in 0..patterns.size[0] {
                for z in 0..patterns.size[1] {
                    let Some(indices) = patterns.sample(layer, x, z) else {
                        continue;
                    };
                    let tile = [x as i32, z as i32];
                    for (sector, index) in indices.into_iter().enumerate() {
                        if !space.includes(tile, layer, sector) {
                            continue;
                        }
                        let replaced = if changed {
                            crate::design::swap::floor_product(source.id, layer, tile, sector)
                        } else {
                            None
                        };
                        let key = replaced.or_else(|| source.finish(&palette, index));
                        sum += f64::from(catalog.finish(key));
                    }
                }
            }
        }
    }
    (sum * 0.25) as i32
}

fn wall_amount(source: &Source<'_>, space: &Space<'_>, catalog: &mut Catalog) -> i32 {
    let Some(graph) = source
        .pair((types::LOT_WALL, crate::save_handles::WALL_QUERY_GRAPH_GROUP))
        .and_then(|bytes| lot::parse_walls(&bytes).ok())
    else {
        return 0;
    };
    let Some(attributes) = source
        .pair(WALL_ATTRIBUTES)
        .and_then(|bytes| lot::parse_wall_edge_attributes(&bytes).ok())
    else {
        return 0;
    };
    let palette = source
        .pair(WALL_PALETTE)
        .and_then(|bytes| lot::parse_wall_finish_palette(&bytes).ok())
        .unwrap_or_default();
    let mut sum = 0.;
    for edge in &graph.edges {
        if !space.wall(&graph, edge.vertices) {
            continue;
        }
        let Some(attr) = attributes.get(&edge.id) else {
            continue;
        };
        let Some(&key) = source.keys.get(&attr.metadata) else {
            continue;
        };
        if !matches!(key.type_id, catalog_wall::TYPE | objd::build::FENCE) {
            continue;
        }
        let product = catalog.get(key);
        sum += product.price;
        if product.kind != 2 {
            for (side, index) in attr.sides.into_iter().enumerate() {
                let finish = crate::design::swap::wall_product(source.id, edge.id, side)
                    .or_else(|| source.finish(&palette, index));
                sum += catalog.finish(finish);
            }
        }
    }
    sum as i32
}

pub(in crate::saved_native_reader) fn stair_steps([x, z]: [f32; 2], orientation: u32) -> f64 {
    let (width, run) = match orientation {
        0 => (x, -z),
        2 => (-z, -x),
        4 => (-x, z),
        6 => (z, x),
        _ => return 0.,
    };
    f64::from(width) * f64::from((run * 4. + 0.5) as u32)
}

fn stair_amount(source: &Source<'_>, space: &Space<'_>, catalog: &mut Catalog) -> i32 {
    let Some(stairs) = source
        .pair((lot::MODULAR_STAIRS_TYPE, 0))
        .and_then(|bytes| lot::parse_modular_stair_groups(&bytes).ok())
    else {
        return 0;
    };
    let mut sum = 0.;
    for group in stairs {
        let Some(&key) = source.keys.get(&group.style.catalog) else {
            continue;
        };
        if key.type_id != types::STAIR_STYLE {
            continue;
        }
        let stair = group.placement;
        let (from, to) = (stair.from, stair.to);
        let delta = [to.x - from.x, to.z - from.z];
        // The end landing chooses the room, sampled half a tile inward.
        let [dx, dz] = match stair.orientation {
            0 => [-0.5, 0.5],
            2 => [0.5, 0.5],
            4 => [0.5, -0.5],
            6 => [-0.5, -0.5],
            _ => continue,
        };
        if space.point([to.x + dx, to.z + dz], to.level) {
            sum += stair_steps(delta, stair.orientation) * f64::from(catalog.get(key).price);
        }
    }
    sum as i32
}

pub(super) fn amount(
    id: u64,
    rooms: &Rooms,
    apartment: bool,
    items: &mut [Item],
    cached: Option<i32>,
) -> i32 {
    let Some(package) = crate::save_resource_scope::active_package().ok().flatten() else {
        return 0;
    };
    let source = Source::new(&package, id);
    let Some(description) = source.pair((types::LDES, 0)) else {
        return 0;
    };
    let Ok(desc) = lot::parse_description(&description) else {
        return 0;
    };
    let room_data = rooms
        .private_only
        .then(|| source.bytes(lot::rooms::definition_key(id, 2)))
        .flatten();
    let deck_data = source
        .bytes(lot::floors::deck_foundation_key(id))
        .and_then(|bytes| {
            crate::route_search::height::foundation::deck_bytes(
                bytes,
                desc.dimensions,
                desc.level_range,
                desc.version,
            )
            .ok()
        });
    let space = Space {
        rooms,
        grid: room_data
            .as_deref()
            .and_then(|bytes| lot::rooms::parse(bytes).ok()),
        deck: deck_data
            .as_deref()
            .and_then(|bytes| lot::floors::DeckFoundationLayer::parse(bytes).ok()),
        lowest: desc.level_range[0],
    };
    if rooms.private_only && space.grid.is_some() {
        for item in items.iter_mut() {
            item.private = item.local.map(|(point, level)| space.point(point, level));
        }
    }
    if let Some(value) = cached {
        return value;
    }
    let mut catalog = Catalog::default();
    wall_amount(&source, &space, &mut catalog)
        .wrapping_add(floor_amount(&source, &space, &mut catalog))
        .wrapping_add(fences(items, rooms))
        .wrapping_add(space.foundation_amount(apartment))
        .wrapping_add(stair_amount(&source, &space, &mut catalog))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modular_steps_rotate_with_the_footprint() {
        for (heading, delta) in [
            (0, [2., -3.]),
            (2, [-3., -2.]),
            (4, [-2., 3.]),
            (6, [3., 2.]),
        ] {
            assert_eq!(stair_steps(delta, heading), 24.);
        }
        assert_eq!(stair_steps([1., -1.125], 0), 5.);
        assert_eq!(stair_steps([1., -1.125], 3), 0.);
    }
}
