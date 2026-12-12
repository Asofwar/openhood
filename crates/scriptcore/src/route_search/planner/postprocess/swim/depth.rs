//! Insert the two sides of a water boundary before grouping short runs.

use super::super::water::boundary;
use super::{
    advance, along, place, point, surface, water_kind, xz, PlanNode, Unsupported, WaterWorld,
    DEPTH, SWIM, WADE,
};

struct Depth<'a, W> {
    world: &'a W,
    sea: f32,
    limit: f32,
    ignore_pond: bool,
}

impl<W: WaterWorld> Depth<'_, W> {
    fn kind(&self, pos: [f32; 2], level: i16, previous: u16) -> Result<u16, Unsupported> {
        water_kind(
            self.world,
            point(pos, level),
            self.limit,
            self.sea,
            self.ignore_pond,
            None,
            previous == 0,
        )
    }

    fn on_floor(&self, node: PlanNode, pos: [f32; 2]) -> Result<PlanNode, Unsupported> {
        let y = self.world.water_floor(point(pos, 0), true, false)?;
        Ok(place(node, pos, y))
    }

    fn edge(
        &self,
        node: PlanNode,
        pos: [f32; 2],
        class: u16,
        bridges: bool,
    ) -> Result<PlanNode, Unsupported> {
        if class & SWIM != 0 {
            Ok(place(node, pos, surface(self.world, pos, bridges)?))
        } else {
            self.on_floor(node, pos)
        }
    }

    fn cross(
        &self,
        path: &mut Vec<PlanNode>,
        source: PlanNode,
        target: PlanNode,
        mut previous: u16,
        current: u16,
    ) -> Result<(), Unsupported> {
        let border = |from, class| {
            boundary(from, xz(target), |pos| {
                Ok(self.kind(pos, source.level, class)? == class)
            })
        };
        let mut from = xz(source);
        let direct = matches!((previous, current), (0, SWIM) | (SWIM, 0));
        let mut wading = source;
        wading.flags = (wading.flags & !DEPTH) | WADE;
        if direct {
            let [left, right] = border(from, previous)?;
            let mut start = place(source, left, surface(self.world, left, false)?);
            start.flags = previous;
            path.push(start);
            path.push(self.on_floor(wading, right)?);
            previous = WADE;
            from = right;
        }
        let [left, right] = border(from, previous)?;
        let mut start = self.edge(source, left, previous, current == 0)?;
        start.flags |= previous;
        if direct {
            path.push(self.on_floor(wading, along(from, left, 0.5))?);
        }
        path.push(start);
        path.push(self.edge(target, right, current, current == 0)?);
        Ok(())
    }
}

pub(super) fn classify(
    world: &impl WaterWorld,
    nodes: &mut Vec<PlanNode>,
    flags: u32,
    sea: f32,
    limit: f32,
) -> Result<(), Unsupported> {
    let depth = Depth {
        world,
        sea,
        limit,
        ignore_pond: flags & 0x0800_0000 != 0,
    };
    let mut path = Vec::with_capacity(nodes.len());
    let mut previous = if flags & 0x1000_0000 != 0 { SWIM } else { 0 };
    for (i, mut node) in nodes.iter().copied().enumerate() {
        if node.kind != 13 {
            node.flags |= depth.kind(xz(node), node.level, previous)?;
            let current = node.flags & DEPTH;
            if i > 0 && previous != current {
                depth.cross(&mut path, nodes[i - 1], node, previous, current)?;
            }
        }
        previous = node.flags & DEPTH;
        path.push(node);
    }
    *nodes = path;
    Ok(())
}

/// Distances refer to original runs even after an earlier relabeling.
pub(super) fn regroup(nodes: &mut [PlanNode]) {
    let mut previous = 0;
    let mut first = 0;
    while first < nodes.len() {
        let class = nodes[first].flags & DEPTH;
        let mut end = first + 1;
        while end < nodes.len() && nodes[end].flags & DEPTH == class {
            end += 1;
        }
        let Some(next) = nodes.get(end).map(|n| n.flags & DEPTH) else {
            break;
        };
        let limit = match (class, next) {
            (SWIM, WADE) if first == 0 || previous == WADE => Some(1.0),
            (WADE, SWIM) if previous == SWIM => Some(10.0),
            _ => None,
        };
        if let Some(limit) = limit {
            let length = nodes[first..=end]
                .windows(2)
                .fold(0.0, |sum, pair| advance(sum, pair[0], pair[1]));
            if length <= limit {
                for node in &mut nodes[first..end] {
                    node.flags = next;
                }
            }
        }
        previous = class;
        first = end;
    }
}
