//! A platform is a connected area of deck sectors of one catalog kind. The
//! room manager keeps a room definition and a wall graph for them, whose
//! edges are exactly the sides of those areas.

use super::{bytes, lot, rooms, types, walls, BTreeMap, BTreeSet, Result, Workspace};
use lot::floors::{deck_foundation_key, DeckFoundationLayer};
use oh_formats::catalog_foundation as catalog;

/// Room definition of the platforms.
pub(in crate::saved_native_reader) const DEFINITION: i32 = 3;
/// The walls, windows and fences that close a side to a Sim.
const BARRIERS: u32 = 0x002e_7b1c;

/// A sector of a tile: X, Z and the index of the sector.
pub(in crate::saved_native_reader) type Sector = (i32, i32, usize);

/// Where each sector lies from the centre of its tile.
pub(in crate::saved_native_reader) const TOWARDS: [[i32; 2]; 4] =
    [[0, -1], [1, 0], [0, 1], [-1, 0]];

/// One side of a sector with nothing of its area beyond it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::saved_native_reader) struct Side {
    pub(in crate::saved_native_reader) sector: Sector,
    /// Both ends in half tiles.
    pub(in crate::saved_native_reader) ends: rooms::Edge,
}

/// The sides of an area in the order of its tiles and sectors.
pub(in crate::saved_native_reader) fn sides(area: &BTreeSet<Sector>) -> Vec<Side> {
    let mut sides = Vec::new();
    for &sector in area {
        let (x, z, at) = sector;
        let [dx, dz] = TOWARDS[at];
        let next = (at + 1) % 4;
        let centre = [2 * x + 1, 2 * z + 1];
        let corner = |at: usize| {
            let [x, z] = [2 * x, 2 * z];
            [[x, z], [x + 2, z], [x + 2, z + 2], [x, z + 2]][at]
        };
        let neighbours = [
            ((x + dx, z + dz, (at + 2) % 4), [corner(at), corner(next)]),
            ((x, z, next), [corner(next), centre]),
            ((x, z, (at + 3) % 4), [centre, corner(at)]),
        ];
        for (beyond, ends) in neighbours {
            if !area.contains(&beyond) {
                sides.push(Side { sector, ends });
            }
        }
    }
    sides
}

/// The half tiles that a wall or a fence of the lot takes on a level.
pub(in crate::saved_native_reader) fn barriers(
    package: &oh_dbpf::Package,
    lot: u64,
    level: i32,
) -> Result<BTreeSet<rooms::Edge>> {
    let key = oh_dbpf::Tgi {
        type_id: types::LOT_WALL,
        group: BARRIERS,
        instance: lot,
    };
    Ok(match bytes(package, key)? {
        Some(raw) => rooms::barriers(&lot::parse_walls(&raw)?, level),
        None => BTreeSet::new(),
    })
}

/// Whether nothing stands on the side.
pub(in crate::saved_native_reader) fn is_open(
    blocked: &BTreeSet<rooms::Edge>,
    side: &Side,
) -> bool {
    let [a, b] = side.ends;
    let middle = [a[0] + b[0], a[1] + b[1]];
    if middle.iter().all(|n| n % 2 == 0) && (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) == 2 {
        let middle = middle.map(|n| n / 2);
        !blocked.contains(&rooms::ordered(a, middle))
            && !blocked.contains(&rooms::ordered(middle, b))
    } else {
        !blocked.contains(&rooms::ordered(a, b))
    }
}

/// Catalog kinds of the deck products of a lot.
#[derive(Default)]
pub(in crate::saved_native_reader) struct Kinds(BTreeMap<i32, Option<u32>>);

impl Kinds {
    pub(in crate::saved_native_reader) fn kind(&mut self, product: i32) -> Result<Option<u32>> {
        if product == -1 {
            return Ok(None);
        }
        #[cfg(test)]
        {
            use crate::route_search::height::foundation::TEST_KINDS;
            if let Some(kind) = TEST_KINDS.with(|kinds| kinds.borrow().get(&product).copied()) {
                return Ok(Some(kind));
            }
        }
        if let Some(&known) = self.0.get(&product) {
            return Ok(known);
        }
        let kind = crate::saved_native_reader::foundation_kind(product)?;
        self.0.insert(product, kind);
        Ok(kind)
    }
}

/// The products on the sectors of each layer.
pub(super) type Decks = BTreeMap<u32, BTreeMap<Sector, i32>>;

/// The sectors of one catalog kind and their products, for each layer that
/// has some.
pub(super) fn decks(raw: &[u8], wanted: u32, kinds: &mut Kinds) -> Result<Decks> {
    let grid = DeckFoundationLayer::parse(raw)?;
    let [width, depth, layers] = grid.dimensions();
    let mut decks = Decks::new();
    for layer in 0..layers {
        for x in 0..i32::try_from(width)? {
            for z in 0..i32::try_from(depth)? {
                let products = grid.products([x, z], layer).unwrap_or([-1; 4]);
                for (sector, product) in products.into_iter().enumerate() {
                    if kinds.kind(product)? == Some(wanted) {
                        let layer = decks.entry(layer).or_default();
                        layer.insert((x, z, sector), product);
                    }
                }
            }
        }
    }
    Ok(decks)
}

/// The edges of the wall graph on the sides of a level's decks and the
/// products there. The two halves of a diagonal through a tile are one edge.
pub(super) fn edges(area: &BTreeMap<Sector, i32>) -> BTreeMap<rooms::Edge, i32> {
    let sectors = area.keys().copied().collect();
    let mut edges: BTreeMap<_, _> = sides(&sectors)
        .iter()
        .map(|side| {
            let ends = rooms::ordered(side.ends[0], side.ends[1]);
            (ends, area[&side.sector])
        })
        .collect();
    let halves: Vec<_> = edges
        .keys()
        .copied()
        .filter(|[a, b]| (a[0] - b[0]).abs() == 1)
        .collect();
    for [a, b] in halves {
        // Only the first half starts at a corner.
        let far = [2 * b[0] - a[0], 2 * b[1] - a[1]];
        if a[0] % 2 == 0 && edges.contains_key(&rooms::ordered(b, far)) {
            edges.remove(&rooms::ordered(a, b));
            if let Some(product) = edges.remove(&rooms::ordered(b, far)) {
                edges.insert(rooms::ordered(a, far), product);
            }
        }
    }
    edges
}

impl Workspace {
    /// Brings the walls and rooms of the platforms up to the edited decks.
    pub(super) fn finish_platforms(&mut self) -> Result<()> {
        let deck = deck_foundation_key(self.lot);
        let Some(after) = self.streams.get(&deck) else {
            return Ok(());
        };
        let mut kinds = Kinds::default();
        let after = decks(after, catalog::FOUNTAIN, &mut kinds)?;
        let before = match bytes(&self.package, deck)? {
            Some(raw) => decks(&raw, catalog::FOUNTAIN, &mut kinds)?,
            None => BTreeMap::new(),
        };
        let layers: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
        let changed = layers
            .into_iter()
            .filter(|layer| {
                let sectors = |decks: &Decks| {
                    let layer = decks.get(layer)?;
                    Some(layer.keys().copied().collect::<Vec<_>>())
                };
                sectors(&before) != sectors(&after)
            })
            .map(|layer| Ok(self.levels[0] + i32::try_from(layer)?))
            .collect::<Result<BTreeSet<i32>>>()?;
        if changed.is_empty() {
            return Ok(());
        }
        let key = self.key(
            types::LOT_WALL,
            crate::save_handles::PLATFORM_WALL_GRAPH_GROUP,
        );
        let Some(raw) = bytes(&self.package, key)? else {
            return Ok(());
        };
        let mut graph = lot::parse_walls(&raw)?;
        let mut next_vertex = walls::next_id(&raw, 20, graph.vertices.keys().copied())?;
        let mut next_edge = walls::next_id(&raw, 24, graph.edges.iter().map(|edge| edge.id))?;
        for &level in &changed {
            let mut wanted = after
                .get(&self.layer(level)?)
                .map(edges)
                .unwrap_or_default();
            let vertices = &graph.vertices;
            graph.edges.retain(|edge| {
                let ends = edge.vertices.map(|id| &vertices[&id]);
                if ends.iter().any(|end| end.floor != level) {
                    return true;
                }
                let [a, b] = ends.map(|end| end.position.map(|n| (2. * n).round() as i32));
                wanted.remove(&rooms::ordered(a, b)).is_some()
            });
            for ends in wanted.into_keys() {
                let mut vertices = [0; 2];
                for (id, end) in vertices.iter_mut().zip(ends) {
                    let position = end.map(|n| n as f32 / 2.);
                    let mut known = graph.vertices.iter();
                    let known = known.find(|(_, v)| v.floor == level && v.position == position);
                    *id = match known {
                        Some((&id, _)) => id,
                        None => {
                            let id = next_vertex;
                            next_vertex += 1;
                            let floor = level;
                            graph
                                .vertices
                                .insert(id, lot::WallVertex { floor, position });
                            id
                        }
                    };
                }
                graph.edges.push(lot::WallEdge {
                    id: next_edge,
                    vertices,
                    labels: [0; 2],
                });
                next_edge += 1;
            }
        }
        // The rooms of this definition have numbers of their own, and no
        // table of the routes counts by them.
        let rooms = self.rooms.clone();
        self.update_rooms(DEFINITION, &mut graph, &changed)?;
        self.rooms = rooms;
        let encoded = walls::encode(&raw, &graph, next_vertex, next_edge)?;
        self.streams.insert(key, encoded);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiles(tiles: &[(i32, i32)]) -> BTreeSet<Sector> {
        let sectors = |&(x, z): &(i32, i32)| (0..4).map(move |sector| (x, z, sector));
        tiles.iter().flat_map(sectors).collect()
    }

    #[test]
    fn a_platform_has_one_side_for_each_outer_edge() {
        assert_eq!(sides(&tiles(&[(0, 0)])).len(), 4);
        assert_eq!(sides(&tiles(&[(0, 0), (1, 0)])).len(), 6);
        // A hole has sides as well.
        let square = (0..9).map(|i| (i % 3, i / 3));
        let ring: Vec<_> = square.filter(|&tile| tile != (1, 1)).collect();
        assert_eq!(sides(&tiles(&ring)).len(), 16);
    }

    #[test]
    fn a_cut_corner_is_two_sides_and_one_edge() {
        let mut area = tiles(&[(0, 0)]);
        area.remove(&(0, 0, 0));
        area.remove(&(0, 0, 1));
        assert_eq!(sides(&area).len(), 4);
        let edges =
            |area: BTreeSet<Sector>| edges(&area.into_iter().map(|sector| (sector, 7)).collect());
        let cut = edges(area);
        assert_eq!(cut.len(), 3);
        assert_eq!(cut.get(&[[0, 0], [2, 2]]), Some(&7));
        // A single sector ends at the centre of the tile.
        let one = BTreeSet::from([(0, 0, 2)]);
        assert_eq!(edges(one).len(), 3);
    }

    #[test]
    fn a_wall_closes_the_whole_side() {
        let [side, ..] = sides(&tiles(&[(0, 0)]))[..] else {
            unreachable!()
        };
        assert!(is_open(&BTreeSet::new(), &side));
        let half = rooms::ordered([1, 0], [2, 0]);
        assert_eq!(side.ends, [[0, 0], [2, 0]]);
        assert!(!is_open(&BTreeSet::from([half]), &side));
    }
}
