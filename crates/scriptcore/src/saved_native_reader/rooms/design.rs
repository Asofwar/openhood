//! Resolve a design pick in the construction data of the mounted lot.
//! Keys are scoped to the lot. Wall sides and floor sectors remain distinct.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, VecDeque},
};

use oh_dbpf::Tgi;
use oh_formats::{catalog_foundation, lot, objd, types};

use super::{resource, Lot, LotView};
use crate::rain_puddles::Part;

mod walls;
use walls::wall;

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};
const FLOOR: u32 = 2;
const WALL: u32 = 3;
const FENCE: u32 = 4;
const STAIRS: u32 = 5;
const RAILING: u32 = 6;
const EDGE: u32 = 7;
const CEILING: u32 = 8;
const FOUNDATION: u32 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Piece {
    Stilts {
        group: u32,
    },
    Tile {
        layer: u32,
        tile: [i32; 2],
        sector: usize,
    },
    Edge {
        edge: u32,
        side: usize,
    },
    Flight {
        owner: u64,
        flight: u32,
        rail: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Target {
    pub(crate) lot: u64,
    pub(crate) kind: u32,
    pub(crate) piece: Piece,
}

pub(crate) struct Source {
    pub(crate) target: Target,
    pub(crate) product: Tgi,
    pub(crate) preset: Tgi,
    pub(crate) targets: Vec<Target>,
}

impl Source {
    pub(crate) fn xml(&self) -> Option<Vec<u16>> {
        let package = crate::save_resource_scope::active_package().ok()??;
        Lot::read(&package, self.target.lot).ok()?.xml(self.preset)
    }
}

/// The finishes of a lot as one package has them, without any newer paint.
pub(crate) struct SavedFinishes<'a> {
    lot: Lot<'a>,
    patterns: Option<Cow<'a, [u8]>>,
    palette: super::finishes::Palette,
    walls: Option<walls::Finishes>,
}

impl<'a> SavedFinishes<'a> {
    pub(crate) fn read(package: &'a oh_dbpf::Package, id: u64) -> Option<Self> {
        let lot = Lot::read(package, id).ok()?;
        Some(Self {
            patterns: lot.data(types::LOT_GRID, 0x0093_deb7),
            palette: Default::default(),
            walls: walls::Finishes::read(&lot, WALL),
            lot,
        })
    }

    /// Product and preset of a wall side or a floor sector that has a finish.
    pub(crate) fn get(&mut self, piece: Piece) -> Option<(Tgi, Tgi)> {
        let (product, preset) = match piece {
            Piece::Edge { edge, side } => self.walls.as_ref()?.face(WALL, edge, side)?,
            Piece::Tile {
                layer,
                tile,
                sector,
            } => {
                let grid = lot::floors::FloorPatterns::parse(self.patterns.as_ref()?).ok()?;
                let id = grid.pattern(tile, layer, sector)?;
                let (product, preset, _) = self.palette.finish(&self.lot, id).ok()??;
                (product, preset)
            }
            _ => return None,
        };
        (product.type_id == oh_formats::catalog_wall::FINISH_TYPE).then_some((product, preset))
    }

    /// The catalog product of a wall.
    pub(crate) fn wall(&self, edge: u32) -> Option<Tgi> {
        self.walls.as_ref()?.wall(edge)
    }

    pub(crate) fn xml(&self, preset: Tgi) -> Option<Vec<u16>> {
        self.lot.xml(preset)
    }
}

impl<'a> Lot<'a> {
    fn data(&self, type_id: u32, group: u32) -> Option<Cow<'a, [u8]>> {
        resource(
            self.package,
            Tgi {
                type_id,
                group,
                instance: self.id,
            },
        )
        .ok()?
    }

    fn keys(&self) -> Option<BTreeMap<u16, Tgi>> {
        Some(
            lot::parse_key_table(&self.data(types::LOT_KEYS, 0)?)
                .ok()?
                .keys,
        )
    }

    /// The text of a design that the lot keeps under a preset key.
    fn xml(&self, preset: Tgi) -> Option<Vec<u16>> {
        if preset == EMPTY {
            return None;
        }
        let keys = self.keys()?;
        let bytes = self.data(types::WALL_FLOOR_COMPOSITOR, 0)?;
        let entry = lot::parse_compositor_presets(&bytes)
            .ok()?
            .into_iter()
            .find(|entry| keys.get(&entry.external_ordinal) == Some(&preset))?;
        let references = entry
            .references
            .iter()
            .map(|id| keys.get(id).copied())
            .collect::<Option<Vec<_>>>()?;
        objd::inline_design_xml(entry.material, &references).ok()
    }

    fn source_for(&self, kind: u32, piece: Piece, product: Tgi, preset: Tgi) -> Source {
        let target = Target {
            lot: self.id,
            kind,
            piece,
        };
        Source {
            target,
            product,
            preset,
            targets: vec![target],
        }
    }
}

pub(crate) fn source(kind: u32, bytes: [u8; 12], flood: bool) -> Option<Source> {
    locate(kind, crate::native::read_vector3(bytes), flood, false)
}

pub(crate) fn locate(kind: u32, position: [f32; 3], flood: bool, paint: bool) -> Option<Source> {
    if !position.into_iter().all(f32::is_finite) {
        return None;
    }
    let (package, id) = super::super::saved_frame_lot(position).ok()??;
    locate_in(&package, id, kind, position, flood, paint)
}

/// The same on one lot of a package that does not have to be mounted.
pub(crate) fn locate_in(
    package: &oh_dbpf::Package,
    id: u64,
    kind: u32,
    position: [f32; 3],
    flood: bool,
    paint: bool,
) -> Option<Source> {
    let view = LotView::read(package, id)?;
    let point = view.local(position);
    if !view.contains(point) {
        return None;
    }
    let xz = [point.x, point.z];
    let lot = Lot::read(package, id).ok()?;
    if matches!(kind, WALL | FENCE | STAIRS | RAILING) {
        // What stands on a storey belongs to it up to its top. A little below
        // the next floor `floor_level` names that one already, which is right
        // only for what has nothing here.
        let next = view.floor_level(point).ok()?;
        let own = (view.level_range()[0]..=next).rev().find(|&level| {
            view.floor(point, level)
                .is_ok_and(|y| f64::from(point.y) >= y)
        });
        let mut levels = vec![own.unwrap_or(next), next];
        levels.dedup();
        return levels.into_iter().find_map(|level| match kind {
            WALL | FENCE => wall(&lot, kind, xz, level, flood, paint),
            _ => stairs(&lot, kind, xz, level, flood),
        });
    }
    let level = view.nearest_level(point, false).ok()?;
    let part = Part::at(xz, level);
    let layer = view.layer(level)?;
    match kind {
        FLOOR | CEILING => floor(&lot, kind, part, layer, flood, paint),
        EDGE => wall(&lot, kind, xz, level, flood, paint),
        FOUNDATION => foundation(&lot, part, layer, xz),
        _ => None,
    }
}

fn adjacent([x, z]: [i32; 2], sector: usize) -> [([i32; 2], usize); 3] {
    // The other two sides of a triangle meet its neighbours inside the cell.
    let [dx, dz] = [[0, -1], [1, 0], [0, 1], [-1, 0]][sector];
    [
        ([x, z], (sector + 1) % 4),
        ([x, z], (sector + 3) % 4),
        ([x + dx, z + dz], (sector + 2) % 4),
    ]
}

fn connected(
    start: ([i32; 2], usize),
    flood: bool,
    mut accept: impl FnMut([i32; 2], usize) -> bool,
) -> Vec<([i32; 2], usize)> {
    let mut queue = VecDeque::from([start]);
    let mut seen = BTreeSet::new();
    let mut selected = Vec::new();
    while let Some((tile, sector)) = queue.pop_front() {
        if !seen.insert((tile, sector)) || !accept(tile, sector) {
            continue;
        }
        selected.push((tile, sector));
        for neighbour in adjacent(tile, sector) {
            if flood || neighbour.0 == start.0 {
                queue.push_back(neighbour);
            }
        }
    }
    selected
}

fn floor(
    lot: &Lot<'_>,
    kind: u32,
    part: Part,
    layer: u32,
    flood: bool,
    paint: bool,
) -> Option<Source> {
    let sector = part.sector.trailing_zeros() as usize;
    // Underside patterns use the same sector array and palette as floors
    // but live in a separate optional grid. The facing room is one level down.
    let group = if kind == CEILING {
        0x0081_53da
    } else {
        0x0093_deb7
    };
    let patterns = lot.data(types::LOT_GRID, group);
    let grid = patterns
        .as_deref()
        .map(lot::floors::FloorPatterns::parse)
        .transpose()
        .ok()?;
    if grid.is_none() && kind != CEILING {
        return None;
    }
    let slab_data = if kind == CEILING {
        Some(lot.data(types::LOT_GRID, 0x0093_deb7)?)
    } else {
        None
    };
    let slabs = slab_data
        .as_deref()
        .map(lot::floors::FloorPatterns::parse)
        .transpose()
        .ok()?;
    let pattern = |tile, sector| {
        if let Some(slabs) = &slabs {
            let floor = Target {
                lot: lot.id,
                kind: FLOOR,
                piece: Piece::Tile {
                    layer,
                    tile,
                    sector,
                },
            };
            let covered = match crate::design::swap::finish_key(floor) {
                Some(key) => key != EMPTY,
                None => slabs.pattern(tile, layer, sector)? != 0,
            };
            if !covered {
                return None;
            }
        }
        match &grid {
            Some(grid) => grid.pattern(tile, layer, sector),
            None => Some(0),
        }
    };
    let id = pattern(part.tile, sector)?;
    let piece = Piece::Tile {
        layer,
        tile: part.tile,
        sector,
    };
    let target = Target {
        lot: lot.id,
        kind,
        piece,
    };
    let room_layer = if kind == CEILING {
        layer.checked_sub(1)?
    } else {
        layer
    };
    let (product, preset) = match super::finishes::Palette::default().finish(lot, id).ok()? {
        Some((key, preset, _)) if key.type_id != 0xdead => (key, preset),
        _ if paint && id == 0 => (EMPTY, EMPTY),
        _ if crate::design::swap::has_finish(target) => (EMPTY, EMPTY),
        _ => return None,
    };
    if !paint && crate::design::swap::finish_key(target) == Some(EMPTY) {
        return None;
    }
    // The upper and lower faces of a slab need separate edit identities.
    let mut source = lot.source_for(kind, piece, product, preset);
    let room_data = lot.grid(0).ok();
    let rooms = room_data
        .as_deref()
        .and_then(|bytes| lot::rooms::parse(bytes).ok());
    let room = rooms
        .as_ref()
        .and_then(|r| r.room_in_sector(part.tile, room_layer, sector));
    let overlay = crate::design::swap::finish_key(target);
    let matches = |tile: [i32; 2], sector| {
        if (tile[0] as u32) >= lot.dimensions[0] || (tile[1] as u32) >= lot.dimensions[1] {
            return false;
        }
        if let Some(rooms) = rooms.as_ref() {
            if rooms.room_in_sector(tile, room_layer, sector) != room {
                return false;
            }
        }
        let other = Target {
            piece: Piece::Tile {
                layer,
                tile,
                sector,
            },
            ..target
        };
        let current = crate::design::swap::finish_key(other);
        if current.is_some() || overlay.is_some() {
            return current == overlay;
        }
        pattern(tile, sector) == Some(id)
    };
    source.targets = connected((part.tile, sector), flood && rooms.is_some(), matches)
        .into_iter()
        .map(|(tile, sector)| Target {
            piece: Piece::Tile {
                layer,
                tile,
                sector,
            },
            ..target
        })
        .collect();
    (!source.targets.is_empty()).then_some(source)
}

fn foundation(lot: &Lot<'_>, part: Part, layer: u32, point: [f32; 2]) -> Option<Source> {
    let data = resource(lot.package, lot::floors::deck_foundation_key(lot.id)).ok()??;
    let data = crate::route_search::height::foundation::deck_bytes(
        data,
        lot.dimensions,
        lot.levels,
        lot.version,
    )
    .ok()?;
    let grid = lot::floors::DeckFoundationLayer::parse(&data).ok()?;
    let sector = part.sector.trailing_zeros() as usize;
    let index = grid.products(part.tile, layer)?[sector];
    // The deck stores a catalog instance. Stilt catalog kinds are 7..=9;
    // converted runtime foundation classes use a separate enumeration.
    if index == -1 || !matches!(super::super::foundation_kind(index).ok()??, 7..=9) {
        return None;
    }
    let groups = lot::stilts::parse(&lot.data(lot::stilts::TYPE, 0)?).ok()?;
    let group = lot::stilts::closest(&groups, point)?;
    let keys = lot.keys()?;
    let product = keys.get(&group.style[0]).copied()?;
    if product.type_id != catalog_foundation::TYPE {
        return None;
    }
    let preset = keys.get(&group.style[3]).copied().unwrap_or(EMPTY);
    Some(lot.source_for(
        FOUNDATION,
        Piece::Stilts { group: group.id },
        product,
        preset,
    ))
}

/// Squared distance to a finite edge and side of the directed edge.
fn projection(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, usize) {
    let [x, z] = [p[0] - a[0], p[1] - a[1]];
    let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
    let length = dx * dx + dz * dz;
    let t = if length > 0.0 {
        ((x * dx + z * dz) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (
        (x - t * dx).powi(2) + (z - t * dz).powi(2),
        usize::from(dx * z - dz * x < 0.0),
    )
}

fn stair_distance(point: [f32; 2], start: [f32; 2], end: [f32; 2]) -> f32 {
    (0..2)
        .map(|i| {
            let bound = point[i].clamp(start[i].min(end[i]), start[i].max(end[i]));
            (point[i] - bound).powi(2)
        })
        .sum()
}

fn stairs(lot: &Lot<'_>, kind: u32, point: [f32; 2], level: i32, flood: bool) -> Option<Source> {
    let rows = lot::parse_modular_stair_groups(&lot.data(lot::MODULAR_STAIRS_TYPE, 0)?).ok()?;
    let keys = lot.keys()?;
    let mut nearest = None;
    let mut distance = f32::INFINITY;
    for group in &rows {
        let placement = group.placement;
        let (a, b) = (placement.from, placement.to);
        if level < a.level.min(b.level) || level > a.level.max(b.level) {
            continue;
        }
        let start = [a.x, a.z];
        let end = [b.x, b.z];
        let mut consider = |d: f32, rail: u32, style: lot::ModularStyle| {
            if d > 1.0 || d >= distance {
                return;
            }
            let Some(&product) = keys.get(&style.catalog) else {
                return;
            };
            if (kind == STAIRS && product.type_id != types::STAIR_STYLE)
                || (kind == RAILING && product.type_id != types::RAILING_STYLE)
            {
                return;
            }
            distance = d;
            let preset = style
                .finishes
                .and_then(|row| keys.get(&row[2]))
                .copied()
                .unwrap_or(EMPTY);
            let piece = Piece::Flight {
                owner: placement.owner,
                flight: placement.id,
                rail,
            };
            nearest = Some(lot.source_for(kind, piece, product, preset));
        };
        if kind == STAIRS {
            consider(stair_distance(point, start, end), 0, group.style);
        } else {
            for r in &group.railings {
                let last = match placement.orientation {
                    0 | 4 => [end[0], r.anchor[1]],
                    2 | 6 => [r.anchor[0], end[1]],
                    _ => continue,
                };
                consider(projection(point, r.anchor, last).0, r.id, r.style);
            }
        }
    }
    let mut source = nearest?;
    if flood && kind == RAILING {
        let Piece::Flight { owner, flight, .. } = source.target.piece else {
            return None;
        };
        let group = rows.iter().find(|row| row.placement.id == flight)?;
        source.targets = group
            .railings
            .iter()
            .filter(|r| keys.get(&r.style.catalog) == Some(&source.product))
            .map(|r| Target {
                piece: Piece::Flight {
                    owner,
                    flight,
                    rail: r.id,
                },
                ..source.target
            })
            .collect();
    }
    Some(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sectors_join_across_a_shared_edge_and_never_jump_a_cut() {
        let only = |p: [i32; 2], sector: usize| match p {
            [0, 0] => sector == 1 || sector == 3,
            [1, 0] => sector == 3 || sector == 0,
            _ => false,
        };
        assert_eq!(connected(([0, 0], 1), false, only), [([0, 0], 1)]);
        assert_eq!(
            connected(([0, 0], 1), true, only),
            [([0, 0], 1), ([1, 0], 3), ([1, 0], 0)]
        );
        assert_eq!(connected(([0, 0], 3), true, only), [([0, 0], 3)]);
    }

    #[test]
    fn wall_side_is_relative_to_the_directed_segment() {
        let a = [1., 1.];
        let b = [1., 2.];
        let p = [0.75, 1.75];
        assert_eq!(projection(p, a, b), (0.0625, 0));
        assert_eq!(projection(p, b, a), (0.0625, 1));
        assert_eq!(projection([1., 3.], a, b).0, 1.);
    }

    #[test]
    fn stairs_cover_the_entire_flight_width() {
        assert_eq!(stair_distance([1.25, 3.75], [1., 1.], [5., 4.]), 0.);
        assert_eq!(stair_distance([0., 5.], [5., 4.], [1., 1.]), 2.);
    }
}
