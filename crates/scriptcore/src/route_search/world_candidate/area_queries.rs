//! Lot queries of the own-area placement test that need the search world.
//!
//! See `docs/scriptcore/WorldPlacement.md`, section «Собственные области объекта».

use super::{SavedSearchWorld, Unsupported};
use crate::route_search::planner::world_grid::{bounds, point_inside};
use oh_dbpf::{Package, Tgi};
use oh_formats::{catalog_wall, lot, types};
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

type Point = [f32; 2];

impl SavedSearchWorld<'_> {
    /// Room of one sector in definition `kind`. A sector outside the grid
    /// reads as no room.
    pub(crate) fn sector_room(
        &self,
        lot: u64,
        tile: [i32; 2],
        level: i32,
        sector: usize,
        kind: u32,
    ) -> Result<i16, Unsupported> {
        let grids = self.grids(lot)?;
        let grid = grids.room_grid(kind)?;
        let Ok(layer) = u32::try_from(i64::from(level) - i64::from(grids.lowest)) else {
            return Ok(0);
        };
        Ok(grid.room_in_sector(tile, layer, sector).unwrap_or(0))
    }

    /// The first wall or fence of `level` that crosses `polygon` or ends
    /// inside it. A crossed segment of another kind does not count.
    pub(crate) fn area_wall(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<Crossing, Unsupported> {
        let walls = self.lot_walls(lot)?;
        let limits = bounds(polygon).ok_or(Unsupported)?;
        let mut crossed = Vec::new();
        for edge in &walls.graph.edges {
            let [a, b] = edge.vertices.map(|v| walls.graph.vertices.get(&v));
            let (Some(a), Some(b)) = (a, b) else {
                return Err(Unsupported);
            };
            if a.floor == level
                && b.floor == level
                && crosses(polygon, limits, [a.position, b.position])
            {
                crossed.push(edge.id);
            }
        }
        let mut answer = Crossing::Clear;
        for edge in crossed {
            match walls.obstructs(self.package, lot, edge) {
                Some(true) => return Ok(Crossing::Blocked(edge)),
                Some(false) => {}
                None => answer = Crossing::Unread(edge),
            }
        }
        Ok(answer)
    }

    /// The walls of a lot, read once for the whole search.
    fn lot_walls(&self, lot: u64) -> Result<Rc<LotWalls>, Unsupported> {
        let mut cache = self.candidate.walls.borrow_mut();
        let walls = cache
            .entry(lot)
            .or_insert_with(|| LotWalls::read(self.package, lot).map(Rc::new));
        walls.clone().ok_or(Unsupported)
    }
}

/// `None` is a graph that cannot be read.
pub(in crate::route_search) type WallCache = RefCell<HashMap<u64, Option<Rc<LotWalls>>>>;

pub(in crate::route_search) struct LotWalls {
    graph: lot::Walls,
    /// Products of the segments, empty while their tables are unread.
    products: OnceCell<HashMap<u32, Tgi>>,
    /// Answers of [`obstructs`] by product.
    solid: RefCell<HashMap<Tgi, Option<bool>>>,
}

impl LotWalls {
    fn read(package: &Package, lot: u64) -> Option<Self> {
        let key = Tgi {
            type_id: types::LOT_WALL,
            group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
            instance: lot,
        };
        let bytes = resource(package, key).ok()??;
        Some(Self {
            graph: lot::parse_walls(&bytes).ok()?,
            products: OnceCell::new(),
            solid: Default::default(),
        })
    }

    fn obstructs(&self, package: &Package, lot: u64, edge: u32) -> Option<bool> {
        let products = self
            .products
            .get_or_init(|| products(package, lot).unwrap_or_default());
        let key = *products.get(&edge)?;
        *self
            .solid
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| obstructs(package, key))
    }
}

fn products(package: &Package, lot: u64) -> Option<HashMap<u32, Tgi>> {
    let read = |type_id, group| {
        let key = Tgi {
            type_id,
            group,
            instance: lot,
        };
        resource(package, key).ok()?
    };
    let attributes = read(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf)?;
    let attributes = lot::parse_wall_edge_attributes(&attributes).ok()?;
    let table = read(types::LOT_KEYS, 0)?;
    let keys = lot::parse_key_table(&table).ok()?.keys;
    let product =
        |(edge, row): (u32, lot::WallEdgeAttributes)| Some((edge, *keys.get(&row.metadata)?));
    Some(attributes.into_iter().filter_map(product).collect())
}

/// What the wall graph holds under an area, with the segment's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Crossing {
    Clear,
    Blocked(u32),
    /// The kind of a crossed segment cannot be read.
    Unread(u32),
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>, Unsupported> {
    let Some(entry) = package.entries().iter().find(|e| e.tgi == key) else {
        return Ok(None);
    };
    let bytes = package.read(entry).map_err(|_| Unsupported)?;
    Ok(Some(bytes.to_vec()))
}

/// Whether a segment of product `key` stops an area: every fence does, and
/// wall products of the two solid kinds. `None` when it cannot be read.
fn obstructs(package: &Package, key: Tgi) -> Option<bool> {
    const FENCE: u32 = 0x0418_fe2a;
    if key.type_id == FENCE {
        return Some(true);
    }
    if key.type_id != catalog_wall::TYPE {
        return None;
    }
    let data = match resource(package, key).ok()? {
        Some(data) => data,
        None => product(key)?,
    };
    let wall = catalog_wall::parse(&data).ok()?;
    Some(matches!(wall.field_8c, 0 | 1))
}

#[cfg(native_stubs)]
fn product(key: Tgi) -> Option<Vec<u8>> {
    let vfs = crate::resources::player_vfs().ok()?;
    let entry = vfs.get(&key)?;
    let data = vfs.read(&entry).ok()?.into_owned();
    Some(data)
}

#[cfg(not(native_stubs))]
fn product(_: Tgi) -> Option<Vec<u8>> {
    None
}

/// Whether `segment` ends inside the polygon or crosses one of its edges.
/// Nearly parallel lines never cross, and both line parameters include
/// their ends.
fn crosses(polygon: &[Point], [left, top, right, bottom]: [f32; 4], segment: [Point; 2]) -> bool {
    const PARALLEL: f32 = 0.01;
    let [a, b] = segment;
    if a[0].max(b[0]) < left
        || a[0].min(b[0]) > right
        || a[1].max(b[1]) < top
        || a[1].min(b[1]) > bottom
    {
        return false;
    }
    if point_inside(polygon, a) || point_inside(polygon, b) {
        return true;
    }
    let cross = |[x, z]: Point, [u, v]: Point| x * v - z * u;
    let along = |[a, b]: [Point; 2]| [b[0] - a[0], b[1] - a[1]];
    polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .any(|(&p, &q)| {
            let (side, wall, gap) = (along([p, q]), along(segment), along([p, a]));
            let det = cross(side, wall);
            let unit = |n: f32| (0. ..=1.).contains(&(n / det));
            det.abs() >= PARALLEL && unit(cross(gap, wall)) && unit(cross(gap, side))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_segments_cross_an_outline_or_end_inside_it() {
        let square = [[0., 0.], [2., 0.], [2., 2.], [0., 2.]];
        let limits = bounds(&square).unwrap();
        let meets = |segment| crosses(&square, limits, segment);
        assert!(meets([[1., -1.], [1., 3.]]));
        assert!(meets([[0.5, 0.5], [1.5, 0.5]]));
        // Along a side the segment still crosses the corners' other sides.
        assert!(meets([[2., -1.], [2., 3.]]));
        // An end on a side counts, a gap of a hair does not.
        assert!(meets([[2., 1.], [3., 1.]]));
        assert!(!meets([[2.0005, 1.], [3., 1.]]));
        assert!(!meets([[2.0005, -1.], [2.0005, 3.]]));
        assert!(!meets([[3., 3.], [4., 4.]]));
    }
}
