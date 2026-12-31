//! Lot queries of the own-area placement test that need the search world.
//!
//! See `docs/scriptcore/WorldPlacement.md`, section «Собственные области объекта».

use super::{SavedSearchWorld, Unsupported};
use crate::route_search::planner::world_grid::{bounds, point_inside};
#[cfg(native_stubs)]
use crate::route_search::world_lot::{AreaSector, LotView};
use oh_dbpf::{Package, Tgi};
use oh_formats::{catalog_wall, lot, objd, types};
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

type Point = [f32; 2];
/// A tile and one of its sectors.
#[cfg(native_stubs)]
type TileSector = ([i32; 2], usize);

impl SavedSearchWorld<'_> {
    /// [`Self::sector_room`] of many sectors: the grid is read once.
    #[cfg(native_stubs)]
    pub(crate) fn sector_rooms(
        &self,
        lot: u64,
        level: i32,
        kind: u32,
    ) -> Result<impl Fn([i32; 2], usize) -> i16 + '_, Unsupported> {
        let grids = self.grids(lot)?;
        let grid = grids.room_grid(kind)?;
        let layer = u32::try_from(i64::from(level) - i64::from(grids.lowest)).ok();
        Ok(move |tile, sector| {
            let room = layer.and_then(|layer| grid.room_in_sector(tile, layer, sector));
            room.unwrap_or(0)
        })
    }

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

    /// [`LotView::area_sector`] of each of these sectors of a lot of this
    /// world, or the first one that cannot be read. The areas of neighbouring
    /// places share most of their sectors, so the answers are kept.
    #[cfg(native_stubs)]
    pub(crate) fn area_sectors(
        &self,
        lot: &LotView,
        level: i32,
        sectors: &[([i32; 2], usize)],
    ) -> Result<Vec<AreaSector>, ([i32; 2], usize)> {
        let sea = self.sea_height();
        let mut cache = self.candidate.sectors.borrow_mut();
        let known = kept_level(&mut cache, lot, level, sea);
        let read = |&(tile, side): &([i32; 2], usize)| {
            let kept = &mut known[place(lot, tile, side).ok_or((tile, side))?].facts;
            if kept.is_none() {
                *kept = lot.area_sector(tile, level, side, sea).ok();
            }
            kept.ok_or((tile, side))
        };
        sectors.iter().map(read).collect()
    }

    /// The first of these sectors that is not a [`LotView::flat_sector`], or
    /// the first one before it that cannot be read. The answers are kept.
    #[cfg(native_stubs)]
    pub(crate) fn uneven_sector(
        &self,
        lot: &LotView,
        level: i32,
        sectors: &[TileSector],
    ) -> Result<Option<TileSector>, TileSector> {
        let mut cache = self.candidate.sectors.borrow_mut();
        let known = kept_level(&mut cache, lot, level, self.sea_height());
        for &(tile, side) in sectors {
            let read = || lot.flat_sector(tile, level, side).map_err(|_| (tile, side));
            let flat = match place(lot, tile, side) {
                Some(at) => match known[at].flat {
                    Some(flat) => flat,
                    None => *known[at].flat.insert(read()?),
                },
                None => read()?,
            };
            if !flat {
                return Ok(Some((tile, side)));
            }
        }
        Ok(None)
    }

    /// The first wall or fence of `level` that crosses `polygon` or ends
    /// inside it. A crossed segment of another kind does not count, nor does
    /// what the area `exempts`: walls, and fences.
    pub(crate) fn area_wall(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        exempts: [bool; 2],
    ) -> Result<Crossing, Unsupported> {
        if exempts == [true; 2] {
            return Ok(Crossing::Clear);
        }
        let walls = self.lot_walls(lot)?;
        let limits = bounds(polygon).ok_or(Unsupported)?;
        let floors = walls.floors.as_ref().ok_or(Unsupported)?;
        let lines = floors.get(&level).map_or(&[][..], Vec::as_slice);
        let crossed = lines
            .iter()
            .filter(|line| line.level && crosses(polygon, limits, line.ends));
        let (mut blocked, mut unread) = (None, None);
        for &Line { edge, .. } in crossed {
            match walls.segment(self.package, lot, edge) {
                // The code belongs to the segment the original meets first.
                // Its order is not known, so the codes have to agree.
                Some(Segment {
                    solid: Some(code), ..
                }) if !exempts[usize::from(code != WALL_CODE)] => {
                    let (_, known) = blocked.get_or_insert((edge, Some(code)));
                    *known = known.filter(|&known| known == code);
                }
                Some(_) => {}
                None => unread = Some(edge),
            }
        }
        Ok(match (blocked, unread) {
            (Some((edge, code)), None) => Crossing::Blocked(edge, code),
            (Some((edge, _)), Some(_)) => Crossing::Blocked(edge, None),
            (None, Some(edge)) => Crossing::Unread(edge),
            (None, None) => Crossing::Clear,
        })
    }

    /// A wall or fence of `level` between two points, for an object that a
    /// slot of another one holds. The original asks for the kind of the first
    /// segment it meets alone. Its order is not known, so segments of which
    /// only some count leave the answer open.
    #[cfg(native_stubs)]
    pub(crate) fn line_wall(
        &self,
        lot: u64,
        line: [Point; 2],
        level: i32,
    ) -> Result<Crossing, Unsupported> {
        let walls = self.lot_walls(lot)?;
        let floors = walls.floors.as_ref().ok_or(Unsupported)?;
        let mut met = Vec::new();
        for &Line { edge, ends, .. } in floors.get(&level).into_iter().flatten() {
            if crate::save_handles::segment_crosses_wall(line, ends) {
                let segment = walls.segment(self.package, lot, edge);
                met.push((edge, segment.map(|segment| segment.solid)));
            }
        }
        let Some(&(first, _)) = met.first() else {
            return Ok(Crossing::Clear);
        };
        if met.iter().all(|(_, solid)| *solid == Some(None)) {
            return Ok(Crossing::Clear);
        }
        // A low fence has the code of any other fence here.
        let code = |solid: Option<Option<u64>>| solid.flatten().map(|code| code.min(0x47));
        let codes: Option<Vec<_>> = met.iter().map(|&(_, solid)| code(solid)).collect();
        Ok(match codes {
            Some(codes) => {
                let same = codes.iter().all(|&code| code == codes[0]);
                Crossing::Blocked(first, same.then_some(codes[0]))
            }
            None => Crossing::Unread(first),
        })
    }

    /// The wall or fence that stands on this edge between two corners of the
    /// tile grid, for objects that need the edge free.
    pub(crate) fn edge_wall(
        &self,
        lot: u64,
        corners: [[i32; 2]; 2],
        level: i32,
    ) -> Result<Crossing, Unsupported> {
        let walls = self.lot_walls(lot)?;
        let Some(edge) = walls.edge(corners, level)? else {
            return Ok(Crossing::Clear);
        };
        Ok(match walls.segment(self.package, lot, edge) {
            // Other kinds than the two solid ones may fail on the roof
            // above them first, with another code.
            Some(segment) if segment.stands => {
                Crossing::Blocked(edge, segment.solid.map(|_| WALL_CODE))
            }
            Some(_) => Crossing::Clear,
            None => Crossing::Unread(edge),
        })
    }

    /// Whether a world box `[left, near, right, far]` meets the box around a
    /// lot other than `lot`.
    #[cfg(native_stubs)]
    pub(crate) fn meets_other_lot(&self, lot: u64, [x0, z0, x1, z1]: [f32; 4]) -> bool {
        self.lots.iter().filter(|other| other.id != lot).any(|lot| {
            bounds(&lot.corners()).is_some_and(|[left, near, right, far]| {
                left < x1 && x0 < right && near < z1 && z0 < far
            })
        })
    }

    /// The product that stands on this edge.
    pub(crate) fn edge_product(
        &self,
        lot: u64,
        corners: [[i32; 2]; 2],
        level: i32,
    ) -> Result<EdgeProduct, Unsupported> {
        let walls = self.lot_walls(lot)?;
        let Some(edge) = walls.edge(corners, level)? else {
            return Ok(EdgeProduct::Bare);
        };
        let Some(key) = walls.product(self.package, lot, edge) else {
            return Ok(EdgeProduct::Unread);
        };
        Ok(match crate::object_factory::saved_or_catalog(key) {
            Ok(Some(data)) => EdgeProduct::Known(key, data.to_vec()),
            // The content that the wall is from can be gone.
            _ => EdgeProduct::Unread,
        })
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

/// The segments by the floor of their first end, in the order of the graph.
type Floors = HashMap<i32, Vec<Line>>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    edge: u32,
    ends: [Point; 2],
    /// Whether the second end stands on the same floor.
    level: bool,
}

/// Facts about the sectors of a lot, by lot, level and the bits of the sea
/// height: four sectors for each tile, row after row.
#[cfg(native_stubs)]
pub(in crate::route_search) type SectorCache = RefCell<Levels>;

#[cfg(native_stubs)]
type Levels = HashMap<(u64, i32, u32), Vec<Sector>>;

/// What is known of one sector so far.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Default)]
pub(in crate::route_search) struct Sector {
    facts: Option<AreaSector>,
    flat: Option<bool>,
}

#[cfg(native_stubs)]
fn kept_level<'a>(
    cache: &'a mut Levels,
    lot: &LotView,
    level: i32,
    sea: f32,
) -> &'a mut Vec<Sector> {
    let [width, depth] = lot.dimensions().map(|side| side as usize);
    cache
        .entry((lot.id, level, sea.to_bits()))
        .or_insert_with(|| vec![Sector::default(); width * depth * 4])
}

/// Where [`kept_level`] has a sector. None outside the lot.
#[cfg(native_stubs)]
fn place(lot: &LotView, tile: [i32; 2], side: usize) -> Option<usize> {
    let [width, depth] = lot.dimensions().map(|side| side as usize);
    let [x, z] = tile.map(|v| usize::try_from(v).unwrap_or(usize::MAX));
    (x < width && z < depth).then_some((z * width + x) * 4 + side)
}

pub(in crate::route_search) struct LotWalls {
    graph: lot::Walls,
    /// A search asks for the walls around thousands of places, so the ends are
    /// looked up once. `None` if a segment has an end that the graph lacks.
    floors: Option<Floors>,
    /// Products of the segments, empty while their tables are unread.
    products: OnceCell<HashMap<u32, Tgi>>,
    /// Answers of [`segment`] by product.
    known: RefCell<HashMap<Tgi, Option<Segment>>>,
}

impl LotWalls {
    fn read(package: &Package, lot: u64) -> Option<Self> {
        let key = Tgi {
            type_id: types::LOT_WALL,
            group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
            instance: lot,
        };
        let bytes = resource(package, key).ok()??;
        let graph = lot::parse_walls(&bytes).ok()?;
        Some(Self {
            floors: floors(&graph),
            graph,
            products: OnceCell::new(),
            known: Default::default(),
        })
    }

    /// The edge of a level between two corners.
    fn edge(&self, corners: [[i32; 2]; 2], level: i32) -> Result<Option<u32>, Unsupported> {
        let [a, b] = corners.map(|corner| corner.map(|v| v as f32));
        for edge in &self.graph.edges {
            let mut ends = [[0.; 2]; 2];
            let mut here = true;
            for (end, vertex) in ends.iter_mut().zip(edge.vertices) {
                let vertex = self.graph.vertices.get(&vertex).ok_or(Unsupported)?;
                *end = vertex.position;
                here &= vertex.floor == level;
            }
            if here && (ends == [a, b] || ends == [b, a]) {
                return Ok(Some(edge.id));
            }
        }
        Ok(None)
    }

    fn product(&self, package: &Package, lot: u64, edge: u32) -> Option<Tgi> {
        let products = self
            .products
            .get_or_init(|| products(package, lot).unwrap_or_default());
        products.get(&edge).copied()
    }

    fn segment(&self, package: &Package, lot: u64, edge: u32) -> Option<Segment> {
        let key = self.product(package, lot, edge)?;
        *self
            .known
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| segment(package, key))
    }
}

fn floors(graph: &lot::Walls) -> Option<Floors> {
    let mut floors = Floors::new();
    for edge in &graph.edges {
        let [a, b] = edge.vertices.map(|v| graph.vertices.get(&v));
        let (a, b) = (a?, b?);
        floors.entry(a.floor).or_default().push(Line {
            edge: edge.id,
            ends: [a.position, b.position],
            level: a.floor == b.floor,
        });
    }
    Some(floors)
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

/// What stands on one edge of the tile grid.
pub(crate) enum EdgeProduct {
    Bare,
    /// With the product's own record.
    Known(Tgi, Vec<u8>),
    /// Something stands there, but its product cannot be read.
    Unread,
}

/// What the wall graph holds under an area, with the segment's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Crossing {
    Clear,
    /// With the error code, when it is known.
    Blocked(u32, Option<u64>),
    /// The kind of a crossed segment cannot be read.
    Unread(u32),
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>, Unsupported> {
    let bytes = package.stream(key).map_err(|_| Unsupported)?;
    Ok(bytes.map(|bytes| bytes.into_owned()))
}

/// Error code of a solid wall. The other codes are those of fences, and of the
/// wall product that counts as one.
const WALL_CODE: u64 = 0x46;

/// How a segment of the wall graph counts for placement.
#[derive(Clone, Copy)]
struct Segment {
    /// The error code of an area that crosses it: a fence, and a wall product
    /// of one of the two solid kinds, stop it.
    solid: Option<u64>,
    /// It takes the edge from an object that needs the edge free: a fence,
    /// and every wall product but those without the flag, as the rim of a
    /// platform.
    stands: bool,
}

/// The facts of product `key`, or `None` when it cannot be read.
fn segment(package: &Package, key: Tgi) -> Option<Segment> {
    const FENCE: u32 = 0x0418_fe2a;
    const STANDS: u32 = 0x100;
    let data = || match resource(package, key) {
        Ok(None) => product(key),
        data => data.ok()?,
    };
    if key.type_id == FENCE {
        let fields = data().and_then(|data| objd::build::fence_models(&data).ok());
        let low = fields.is_some_and(|(models, _)| models.half_wall);
        return Some(Segment {
            solid: Some(if low { 0x48 } else { 0x47 }),
            stands: true,
        });
    }
    if key.type_id != catalog_wall::TYPE {
        return None;
    }
    let wall = catalog_wall::parse(&data()?).ok()?;
    Some(Segment {
        solid: match wall.field_8c {
            0 => Some(WALL_CODE),
            1 => Some(0x47),
            _ => None,
        },
        stands: wall.flags & STANDS != 0,
    })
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

    /// The walls between the corners of a grid on two storeys, with a segment
    /// from one storey to the other among them.
    fn graph() -> lot::Walls {
        let mut vertices = std::collections::BTreeMap::new();
        for number in 0..18_u32 {
            let corner = number % 9;
            let vertex = lot::WallVertex {
                position: [(corner % 3) as f32, (corner / 3) as f32],
                floor: (number / 9) as i32,
            };
            vertices.insert(number, vertex);
        }
        let ends = [[9, 10], [0, 1], [4, 13], [1, 4], [13, 14], [3, 4], [8, 0]];
        let edge = |(id, vertices)| lot::WallEdge {
            id,
            vertices,
            labels: [0; 2],
        };
        lot::Walls {
            grid_size: [2; 2],
            kind: 0,
            vertices,
            labels: vec![],
            edges: (50..).zip(ends).map(edge).collect(),
        }
    }

    #[test]
    fn a_floor_lists_the_segments_that_stand_on_it_in_the_order_of_the_graph() {
        let mut graph = graph();
        let floors = floors(&graph).unwrap();
        for level in -1..3 {
            let mut lines = floors.get(&level).cloned().unwrap_or_default();
            lines.retain(|line| line.level);
            let lines: Vec<_> = lines.iter().map(|line| (line.edge, line.ends)).collect();
            let ends = |edge: &lot::WallEdge| edge.vertices.map(|v| &graph.vertices[&v]);
            let expected: Vec<_> = graph
                .edges
                .iter()
                .filter(|edge| ends(edge).iter().all(|end| end.floor == level))
                .map(|edge| (edge.id, ends(edge).map(|end| end.position)))
                .collect();
            assert_eq!(lines, expected, "level {level}");
        }
        // The segment to the storey above is listed where it starts.
        assert_eq!(floors[&0].len(), 5);
        assert_eq!(floors[&0][1].edge, 52);
        assert!(!floors[&0][1].level);
        assert_eq!(floors[&1].len(), 2);
        // One end that is missing leaves every floor of the lot unknown.
        graph.vertices.remove(&14);
        assert!(super::floors(&graph).is_none());
    }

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
