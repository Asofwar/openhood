//! Lot-local routing spaces. See docs/scriptcore/RouteGeometry.md.

#[cfg(native_stubs)]
mod built;
mod classify;
mod edit;
mod flood;
mod layout;
mod overlap;
pub(crate) mod searches;
mod shape;
#[cfg(test)]
pub(crate) mod tests;
mod tunnels;
mod updates;

use std::{
    collections::BTreeSet,
    ops::Range,
    sync::{Arc, Mutex},
};

use super::planner::{
    connectivity::PortalGoal,
    path::PlanNode,
    point_check::open_class,
    portal_search::NodePoint,
    portal_state::{PortalCheckCache, PORTAL_SEARCH},
    quadtree::{self, Cell, CellStart, CellWorld},
};
use super::world_lot::LotView;
use crate::route_plan::Unsupported;
use oh_formats::lot_routing::{
    self, Geometry, LevelGeometryRef, LevelMaskNode, LevelMaskRef, LotPlacement, RoutingLevel,
};

#[cfg(native_stubs)]
pub(crate) use built::rebuild;
pub(crate) use shape::ShapeInfo;
#[cfg(native_stubs)]
pub(crate) use updates::{apply_unknown, apply_updates, AppliedEdits};

/// Side of the smallest leaf, eight cells of 0.125 m. The saved bounds are
/// padded by the same distance.
const LEAF: f32 = 1.0;

#[derive(Clone, Debug)]
pub(crate) struct LotGeometry {
    pub(crate) placement: LotPlacement,
    pub(crate) register: Arc<Geometry>,
    pub(crate) min: [f32; 2],
    pub(crate) side: f32,
    max: [f32; 2],
    levels: Vec<Arc<Level>>,
    houseboats: Arc<[u64]>,
    updates: Arc<updates::Updates>,
    prepared: Arc<Mutex<Option<tunnels::Prepared>>>,
}

impl PartialEq for LotGeometry {
    fn eq(&self, other: &Self) -> bool {
        // Preparing query-local tunnels does not change the saved lot.
        self.placement == other.placement
            && self.register == other.register
            && self.levels == other.levels
            && self.houseboats == other.houseboats
            && self.updates == other.updates
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Level {
    pub(crate) floor: i32,
    pub(crate) entries: Vec<LevelGeometryRef>,
    pub(crate) nodes: Vec<Node>,
    pub(crate) masks: Vec<LevelMaskRef>,
    fallback: (i8, f32),
    temporary: Vec<tunnels::Temporary>,
}

/// Child indices are nonzero because the root always occupies index zero.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    Branch([u32; 4]),
    Leaf { header: u32, range: Range<usize> },
}

impl Level {
    fn read(level: RoutingLevel<'_>) -> Option<Self> {
        let [cost, class] = level.header_fields;
        let mut nodes = Vec::with_capacity(level.nodes.len());
        let mut masks = Vec::new();
        let mut pending = Vec::new();
        for (index, node) in level.nodes.into_iter().enumerate() {
            let depth = if index == 0 {
                0
            } else {
                let (parent, quadrant, depth) = pending.pop()?;
                let Node::Branch(children) = nodes.get_mut(parent)? else {
                    return None;
                };
                children[quadrant] = index as u32;
                depth
            };
            match node {
                LevelMaskNode::Branch(header) => {
                    if depth >= 13 {
                        return None;
                    }
                    for quadrant in (0..4).rev() {
                        if header & (1 << (27 - quadrant)) != 0 {
                            pending.push((index, quadrant, depth + 1));
                        }
                    }
                    nodes.push(Node::Branch([0; 4]));
                }
                LevelMaskNode::Leaf(leaf) => {
                    let start = masks.len();
                    masks.extend(leaf.references());
                    nodes.push(Node::Leaf {
                        header: leaf.header,
                        range: start..masks.len(),
                    });
                }
            }
        }
        Some(Self {
            floor: level.floor,
            entries: level.geometry,
            masks,
            nodes,
            fallback: (class as i8, f32::from_bits(cost)),
            temporary: Vec::new(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Square {
    x: f32,
    z: f32,
    size: f32,
}

impl Square {
    fn quadrant(self, point: NodePoint) -> usize {
        usize::from(point.x >= self.x) | (usize::from(point.z >= self.z) << 1)
    }

    fn child(self, quadrant: usize) -> Self {
        let d = self.size * 0.25;
        Self {
            x: if quadrant & 1 == 0 {
                self.x - d
            } else {
                self.x + d
            },
            z: if quadrant & 2 == 0 {
                self.z - d
            } else {
                self.z + d
            },
            size: self.size * 0.5,
        }
    }

    /// Decode the three possible subdivisions of an 8 by 8 mask.
    /// Bit zero represents the lower left corner of the complete leaf.
    fn sample(mut self, point: NodePoint, header: u32) -> (Self, Option<u64>) {
        if header & 8 != 0 {
            return (self, None);
        }
        let (mut x, mut z) = (0, 0);
        for (width, start) in [(2, 1), (4, 5), (8, 21)] {
            let q = self.quadrant(point);
            self = self.child(q);
            x = x * 2 + (q & 1);
            z = z * 2 + (q >> 1);
            if width == 8 || header & (8 << (start + x + z * width)) != 0 {
                return (self, Some(1u64 << ((x + 8 * z) * (8 / width))));
            }
        }
        unreachable!("the third subdivision always selects one bit")
    }
}

struct Sample<'a> {
    level: &'a Level,
    masks: &'a [LevelMaskRef],
    square: Square,
    bit: Option<u64>,
    clearance: Option<Square>,
}

/// The padded rectangle of a lot and the side of its root square.
fn extent([left, bottom, right, top]: [f32; 4]) -> Option<([[f32; 2]; 2], f32)> {
    let min = [(left - LEAF).floor(), (bottom - LEAF).floor()];
    let max = [(right + LEAF).ceil(), (top + LEAF).ceil()];
    let width = max[0] - min[0];
    let height = max[1] - min[1];
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let side = (width.max(height) as u32).checked_next_power_of_two()? as f32;
    Some(([min, max], side))
}

impl LotGeometry {
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        let lot = lot_routing::parse(bytes).ok()?;
        let placement = lot.placement();
        let register = lot.geometry().ok()?;
        let mut levels = Vec::new();
        for level in lot.levels(&register).ok()? {
            if levels.iter().any(|l: &Arc<Level>| l.floor == level.floor) {
                return None;
            }
            levels.push(Arc::new(Level::read(level)?));
        }
        let ([min, max], side) = extent(placement.local_bounds())?;
        Some(Self {
            placement,
            register: Arc::new(register),
            min,
            side,
            max,
            levels,
            houseboats: Arc::default(),
            updates: Arc::default(),
            prepared: Arc::default(),
        })
    }

    pub(crate) fn set_houseboats(&mut self, lots: &[LotView]) {
        self.houseboats = lots
            .iter()
            .filter(|lot| lot.houseboat)
            .map(|lot| lot.id)
            .collect();
    }

    pub(crate) fn levels(&self) -> impl Iterator<Item = &Level> {
        self.levels.iter().map(AsRef::as_ref)
    }

    pub(crate) fn level(&self, floor: i32) -> Option<&Level> {
        self.levels().find(|l| l.floor == floor)
    }

    pub(crate) fn entries(&self, floor: i32) -> Option<&[LevelGeometryRef]> {
        Some(&self.level(floor)?.entries)
    }

    /// Flood the saved area. The flood checks start and goal eligibility
    /// before visiting any neighbor and keeps the original record indices.
    pub(crate) fn connected(
        &self,
        cache: &PortalCheckCache,
        start: &PortalGoal,
        records: &[PortalGoal],
    ) -> Result<Option<BTreeSet<u32>>, Unsupported> {
        let point = start.point;
        quadtree::flood(
            &mut flood::FloodCells::new(self, cache),
            cache,
            &[CellStart {
                point,
                probe: point,
            }],
            records,
        )
    }

    pub(crate) fn endpoint(
        &self,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported> {
        self.lookup(point, cache, PORTAL_SEARCH, true)
    }

    fn lookup(
        &self,
        point: NodePoint,
        cache: &PortalCheckCache,
        flags: u32,
        clip: bool,
    ) -> Result<Option<Cell>, Unsupported> {
        let Some(level) = self.active_level(point.level, cache)? else {
            return Ok(None);
        };
        self.sample(&level, point, clip)
            .map(|sample| {
                self.classify(sample, cache, flags, |index| {
                    self.group(&level, index, cache, flags)
                })
            })
            .transpose()
    }

    fn root_square(&self) -> Square {
        Square {
            x: self.min[0] + self.side * 0.5,
            z: self.min[1] + self.side * 0.5,
            size: self.side,
        }
    }

    fn sample<'a>(&self, level: &'a Level, point: NodePoint, clip: bool) -> Option<Sample<'a>> {
        let leaf = self.leaf(level, point, clip)?;
        let (square, bit) = leaf.square.sample(point, leaf.header);
        Some(leaf.sample(level, point, square, bit))
    }

    /// The end of the tree around a point.
    fn leaf(&self, level: &Level, point: NodePoint, clip: bool) -> Option<Leaf> {
        let [x, z] = self.min;
        let max = if clip {
            self.max
        } else {
            [x + self.side, z + self.side]
        };
        if !(x <= point.x && point.x < max[0] && z <= point.z && point.z < max[1]) {
            return None;
        }
        let mut leaf = Leaf {
            node: 0,
            quarter: None,
            square: self.root_square(),
            header: 8,
            clearance: self.root_square(),
        };
        loop {
            match level.nodes.get(leaf.node as usize) {
                Some(Node::Branch(children)) => {
                    let q = leaf.square.quadrant(point);
                    leaf.square = leaf.square.child(q);
                    if leaf.square.size >= 0.5 {
                        leaf.clearance = leaf.square;
                    }
                    if children[q] == 0 {
                        leaf.quarter = Some(q as u8);
                        break;
                    }
                    leaf.node = children[q];
                }
                Some(Node::Leaf { header, .. }) => {
                    leaf.header = *header;
                    break;
                }
                None => break,
            }
        }
        Some(leaf)
    }
}

/// A leaf of the tree or an empty quarter of a branch.
#[derive(Clone, Copy)]
struct Leaf {
    /// The leaf itself, or the branch.
    node: u32,
    quarter: Option<u8>,
    square: Square,
    header: u32,
    /// The smallest square on the way down that a clearance test may use.
    clearance: Square,
}

impl Leaf {
    /// The square of the leaf at the point, as [`Square::sample`] gives it.
    fn sample<'a>(
        &self,
        level: &'a Level,
        point: NodePoint,
        square: Square,
        bit: Option<u64>,
    ) -> Sample<'a> {
        let masks = match level.nodes.get(self.node as usize) {
            Some(Node::Leaf { range, .. }) => &level.masks[range.clone()],
            _ => &[][..],
        };
        let clearance = if self.node != 0 && bit.is_some() && square.size < 0.5 {
            let mut clearance = self.clearance;
            while clearance.size > 0.5 {
                clearance = clearance.child(clearance.quadrant(point));
            }
            Some(clearance)
        } else {
            None
        };
        Sample {
            level,
            masks,
            square,
            bit,
            clearance,
        }
    }
}

impl CellWorld for LotGeometry {
    fn root(&self, level: i32) -> Option<[f32; 3]> {
        self.level(level)?;
        Some([self.min[0], self.min[1], self.side])
    }

    fn cell(
        &self,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported> {
        self.lookup(point, cache, cache.flags, true)
    }

    fn tree_cell(
        &self,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported> {
        self.lookup(point, cache, cache.flags, false)
    }
}
