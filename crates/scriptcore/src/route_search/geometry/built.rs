//! Shapes of walls and floors, brought up to date with the lot's own grids.
//!
//! The routing data of a lot describes it as the original saved it. The build
//! tools change the grids, so whatever these say otherwise is put in place
//! here. Everything the two agree on keeps the contours of the original.

mod contours;
mod grids;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use super::{Level, LotGeometry};
use contours::{cut, patched, walls, Contour, Tiles, JOINT, LEDGE, WHOLE};
use oh_formats::lot_routing::{
    Geometry, GeometryData, LevelGeometryRef, ObjectShape, Reference, ShapeGroup,
};

use grids::Built;

const FLOOR: i8 = 3;
const HEADROOM: i8 = 21;
const FINISH: i8 = 22;
const WALL: i8 = 23;
const STEEP: i8 = 28;
const HOLE: i8 = 29;
/// Pond water and its shores, which decide about their tiles themselves.
const WATER: [i8; 4] = [26, 27, 30, 31];
/// Every wall and floor shape counts a second time, this much wider and under
/// a class of its own. That keeps Sims off the walls and the edges of floors.
const MARGIN: f32 = 0.123;

/// Brings the shapes of a lot in line with its grids in the package. Returns
/// the levels where they were not. A lot with grids that cannot be read keeps
/// the shapes it has.
pub(crate) fn rebuild(
    geometry: &mut LotGeometry,
    package: &oh_dbpf::Package,
    lot: u64,
) -> BTreeSet<i32> {
    match Built::read(package, lot) {
        Ok(built) => geometry.rebuild(&built),
        Err(error) => {
            eprintln!("ROUTE_SHAPES lot={lot:016X} kept as saved: {error:#}");
            BTreeSet::new()
        }
    }
}

/// Which shape of a level: its category, and for walls the open ones or not.
#[derive(Clone, Copy, PartialEq)]
struct Kind {
    category: i8,
    open: bool,
}

impl Kind {
    fn of(category: i8) -> Self {
        Self {
            category,
            open: matches!(category, FLOOR | STEEP),
        }
    }

    fn walls(open: bool) -> Self {
        Self {
            category: WALL,
            open,
        }
    }
}

impl LotGeometry {
    /// Brings the shapes in line with the grids. Returns the levels where
    /// they were not.
    fn rebuild(&mut self, built: &Built) -> BTreeSet<i32> {
        let closed = self.closed_class();
        // A floor changes the headroom of the level below, so read the saved
        // floors before any of them is replaced.
        let saved: BTreeMap<i32, Tiles> = built
            .levels()
            .map(|level| {
                let contours = self.saved_contours(level, Kind::of(FLOOR));
                (level, Tiles::of(built.size, &contours))
            })
            .collect();
        let mut changed = BTreeSet::new();
        for level in built.levels() {
            let mut next = Vec::new();
            if level != 0 {
                let kind = Kind::of(FLOOR);
                let contours = self.saved_contours(level, kind);
                let floor = built.floor(level);
                if let Some(contours) = patched(&contours, &saved[&level], floor, LEDGE) {
                    self.drop_finish(level, floor);
                    next.push((kind, contours));
                }
            } else if !built.houseboat {
                for (kind, old, new) in self.ground(built) {
                    let contours = self.saved_contours(0, kind);
                    let contours = patched(&contours, &old, &new, JOINT);
                    next.extend(contours.map(|contours| (kind, contours)));
                }
            }
            if let Some(above) = saved.get(&(level + 1)) {
                let kind = Kind::of(HEADROOM);
                let contours = self.saved_contours(level, kind);
                let old = Tiles::of(built.size, &contours);
                let new = built.headroom(level, &old, above);
                let contours = patched(&contours, &old, &new, JOINT);
                next.extend(contours.map(|contours| (kind, contours)));
            }
            let [solid, open] =
                [false, true].map(|open| self.saved_contours(level, Kind::walls(open)));
            if let Some([solid, open]) = walls([&solid, &open], built.walls(level)) {
                next.push((Kind::walls(false), solid));
                next.push((Kind::walls(true), open));
            }
            if !next.is_empty() {
                changed.insert(level);
            }
            for (kind, contours) in next {
                self.put(level, kind, closed, contours);
            }
        }
        if !changed.is_empty() {
            self.prepared = Arc::default();
        }
        changed
    }

    /// The class of this lot's closed shapes, 9 or 10. All have the same.
    fn closed_class(&self) -> i8 {
        let mut classes = self
            .levels()
            .flat_map(|level| &level.entries)
            .filter_map(|entry| self.register.shape(entry.geometry_id))
            .filter(|shape| matches!(shape.selector(), HEADROOM | HOLE))
            .map(|shape| shape.flags as i8);
        classes.next().unwrap_or(10)
    }

    /// The register ID of a shape.
    fn position(&self, level: i32, kind: Kind) -> Option<u32> {
        let mut entries = self.entries(level)?.iter();
        entries.find_map(|entry| {
            let record = self.register.record(entry.geometry_id)?;
            let shape = self.register.shape(entry.geometry_id)?;
            let found = matches!(record.kind, 6 | 10)
                && shape.selector() == kind.category
                && (shape.flags as i8 == 0) == kind.open;
            found.then_some(entry.geometry_id)
        })
    }

    fn saved_contours(&self, level: i32, kind: Kind) -> Vec<Contour> {
        self.position(level, kind)
            .and_then(|id| self.register.shape(id))
            .into_iter()
            .flat_map(|shape| &shape.groups)
            .flat_map(|group| group.contours.clone())
            .collect()
    }

    /// The closed and the dear ground: holes, and tiles that are too steep.
    /// Around a pond the water decides, so the slopes there stay as saved.
    fn ground(&self, built: &Built) -> [(Kind, Tiles, Tiles); 2] {
        let water: Vec<Contour> = self
            .entries(0)
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| self.register.shape(entry.geometry_id))
            .filter(|shape| WATER.contains(&shape.selector()))
            .flat_map(|shape| &shape.groups)
            .flat_map(|group| group.contours.clone())
            .collect();
        let water = Tiles::of(built.size, &water);
        let shore = |at| Tiles::around(at).any(|at| water.get(at) != 0);
        [(HOLE, grids::Slope::Closed), (STEEP, grids::Slope::Dear)].map(|(category, slope)| {
            let kind = Kind::of(category);
            let old = Tiles::of(built.size, &self.saved_contours(0, kind));
            let mut new = old.clone();
            for at in Tiles::inner(built.size) {
                let hole = if category == HOLE { built.hole(at) } else { 0 };
                let sloping = if shore(at) {
                    old.get(at)
                } else if built.slope(at) == slope {
                    WHOLE
                } else {
                    0
                };
                new.set(at, sloping | hole);
            }
            (kind, old, new)
        })
    }

    /// Takes the finish away with its floor, since its cells count as crossed.
    fn drop_finish(&mut self, level: i32, floor: &Tiles) {
        let mut changes = Vec::new();
        for entry in self.entries(level).unwrap_or_default() {
            let shape = self.register.shape(entry.geometry_id);
            let Some(shape) = shape.filter(|shape| shape.selector() == FINISH) else {
                continue;
            };
            let contours = shape.groups.iter().flat_map(|group| &group.contours);
            if let Some(left) = cut(contours, floor) {
                changes.push((entry.geometry_id, left));
            }
        }
        for (id, contours) in changes {
            self.replace(level, id, contours);
        }
    }

    fn put(&mut self, level: i32, kind: Kind, closed: i8, contours: Vec<Contour>) {
        if let Some(id) = self.position(level, kind) {
            self.replace(level, id, contours);
            return;
        }
        if contours.is_empty() {
            return;
        }
        let class = if kind.open { 0 } else { closed };
        // One unit, and the flag of a clearance of its own, as saved ones have.
        let flags = u32::from_le_bytes([class as u8, kind.category as u8, level as u8, 6]);
        let lot = self.placement.id();
        let shape = ObjectShape {
            index: 1,
            lot,
            owner: lot << 16 | u64::from(kind.category as u8) << 8 | 5,
            clearance: 0.,
            flags,
            level_offset: 0,
            options: 0,
            groups: vec![ShapeGroup::new(Vec::new())],
        };
        let record = if kind.category == WALL { 10 } else { 6 };
        let cost = if kind.category == STEEP { 11. } else { 1. };
        let fresh = Geometry::direct(record, shape, cost, &[Reference::open(MARGIN)]);
        let id = Arc::make_mut(&mut self.register).append(&fresh) + 1;
        let found = self.levels.iter().position(|item| item.floor == level);
        let index = found.unwrap_or_else(|| {
            let mut fresh = Level::empty(level);
            fresh.fallback.0 = closed + 2;
            self.levels.push(Arc::new(fresh));
            self.levels.len() - 1
        });
        let entries = &mut Arc::make_mut(&mut self.levels[index]).entries;
        // The word of the wider one says that it is a reference.
        entries.extend([(id, 0), (id + 1, 0x400)].map(|(geometry_id, metadata)| {
            LevelGeometryRef {
                geometry_id,
                metadata,
            }
        }));
        self.replace(level, id, contours);
    }

    /// Gives a shape of a level other contours. Each entry that leads to it
    /// keeps its place in the order and its padding.
    fn replace(&mut self, level: i32, id: u32, contours: Vec<Contour>) {
        const FILLED: u32 = 0x200;

        // An entry that refers to another shape keeps what it has.
        let record = self.register.record(id);
        if !record.is_some_and(|record| matches!(record.data, GeometryData::Shape { .. })) {
            return;
        }
        let root = self.root_square();
        let Some(level) = self.levels.iter_mut().find(|item| item.floor == level) else {
            return;
        };
        let level = Arc::make_mut(level);
        let padding = |entry: &LevelGeometryRef| {
            let record = self.register.record(entry.geometry_id)?;
            match record.data {
                GeometryData::Shape { .. } => (entry.geometry_id == id).then_some(0.),
                GeometryData::Proxy { padding, .. } => {
                    (record.proxy_target == Some(id)).then_some(padding)
                }
            }
        };
        let paddings: Vec<Option<f32>> = level.entries.iter().map(padding).collect();
        let removed: Vec<bool> = paddings.iter().map(Option::is_some).collect();
        level.remove_groups(&removed);
        let group = ShapeGroup::new(contours);
        for (at, padding) in paddings.into_iter().enumerate() {
            let Some(padding) = padding else {
                continue;
            };
            let metadata = &mut level.entries[at].metadata;
            if group.contours.is_empty() {
                *metadata &= !FILLED;
            } else {
                *metadata |= FILLED;
                level.add_group(root, at as u32, &group, padding);
            }
        }
        if let Some(shape) = Arc::make_mut(&mut self.register).shape_mut(id) {
            shape.groups = vec![group];
        }
    }
}

#[cfg(test)]
mod tests;
