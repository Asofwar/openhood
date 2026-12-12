//! Find walkable shortcuts using the original points and in-segment samples.

use super::{
    delta, distance_sq, dot, point, set_xz, xz, Lot, PlanNode, PlanPoint, Unsupported, Xz,
};

mod curves;

#[cfg(test)]
mod tests;

const NEAR_SQ: f32 = 0.0977;

pub(super) trait ShortcutWorld {
    fn lot(&self, p: Xz) -> Result<Option<Lot>, Unsupported>;
    fn road(&self, p: Xz) -> Result<bool, Unsupported>;
    fn passable(&self, from: PlanPoint, to: PlanPoint) -> Result<bool, Unsupported>;
    fn road_ray(&self, from: Xz, to: Xz) -> Result<bool, Unsupported>;
}

/// Current sample and the endpoints of its supporting segment.
#[derive(Clone, Copy)]
struct Cursor {
    index: usize,
    position: Xz,
    level: i32,
    lot: Option<Lot>,
    target_lot: Option<Lot>,
    step: usize,
    count: usize,
    increment: Xz,
}

impl Cursor {
    fn at(
        world: &impl ShortcutWorld,
        nodes: &[PlanNode],
        index: usize,
    ) -> Result<Self, Unsupported> {
        let lot = world.lot(xz(&nodes[index]))?;
        Self::begin(world, nodes, index, lot)
    }

    fn begin(
        world: &impl ShortcutWorld,
        nodes: &[PlanNode],
        index: usize,
        lot: Option<Lot>,
    ) -> Result<Self, Unsupported> {
        let node = &nodes[index];
        let position = xz(node);
        let level = match lot {
            Some(lot) if node.data != 0 => i32::from(lot.special),
            _ => i32::from(node.level),
        };
        let mut cursor = Self {
            index,
            position,
            level,
            lot,
            target_lot: None,
            step: 0,
            count: 1,
            increment: [0.0; 2],
        };
        if let Some(end) = nodes.get(index + 1) {
            let next = xz(end);
            cursor.target_lot = world.lot(next)?;
            let squared = distance_sq(position, next);
            if squared > 25.0 {
                let count = (squared.sqrt() * 0.2).ceil();
                if count >= i32::MAX as f32 {
                    return Err(Unsupported);
                }
                cursor.count = count as usize;
                cursor.increment = delta(position, next).map(|v| v / count);
            }
        }
        Ok(cursor)
    }

    fn next(&mut self, world: &impl ShortcutWorld, nodes: &[PlanNode]) -> Result<(), Unsupported> {
        if self.index + 1 >= nodes.len() {
            return Ok(());
        }
        while self.step + 1 < self.count {
            self.step += 1;
            self.position[0] += self.increment[0];
            self.position[1] += self.increment[1];
            if world.road(self.position)? {
                continue;
            }
            if self.lot != self.target_lot {
                let next = world.lot(self.position)?;
                let special = next.is_some_and(|lot| lot.special);
                if self.lot.is_some_and(|lot| lot.special) != special {
                    self.level = i32::from(special);
                }
                self.lot = next;
            }
            return Ok(());
        }
        *self = Self::begin(world, nodes, self.index + 1, self.target_lot)?;
        Ok(())
    }

    fn reaches(
        self,
        world: &impl ShortcutWorld,
        nodes: &[PlanNode],
        via: Self,
        to: Self,
    ) -> Result<bool, Unsupported> {
        if distance_sq(xz(&nodes[0]), via.position) < NEAR_SQ {
            return Ok(true);
        }
        if self.step > 0 && self.index > 0 {
            let node = &nodes[self.index];
            let leaving_road = self.index > 1 && node.kind == 10 && nodes[self.index - 1].kind == 1;
            if !leaving_road
                && dot(
                    delta(self.position, xz(node)),
                    delta(self.position, to.position),
                ) > 0.0
            {
                return Ok(false);
            }
        }
        world.passable(
            point(self.position, self.level),
            point(to.position, to.level),
        )
    }

    /// Keep the two reachable samples, preserving the metadata of their host nodes.
    fn join(
        &mut self,
        world: &impl ShortcutWorld,
        nodes: &mut Vec<PlanNode>,
        to: Self,
    ) -> Result<(), Unsupported> {
        if self.index + 1 == to.index && to.step == 0 {
            return self.next(world, nodes);
        }
        let mut end = to.index;
        if self.step != 0 && to.step != 0 && end == self.index + 1 {
            nodes.insert(end, nodes[end]);
            end += 1;
        }
        let start = self.index + usize::from(self.step > 0);
        if self.step > 0 {
            set_xz(&mut nodes[start], self.position);
            nodes[start].level = self.level as i16;
        }
        if to.step > 0 {
            set_xz(&mut nodes[end], to.position);
        }
        if start + 1 < end {
            nodes.drain(start + 1..end);
        }
        *self = Self::at(world, nodes, start)?;
        self.next(world, nodes)
    }
}

fn skippable(nodes: &[PlanNode], i: usize, permit: bool) -> bool {
    let current = &nodes[i];
    let next = nodes.get(i + 1);
    if let Some(next) = next.filter(|_| permit) {
        if matches!(current.kind, 1 | 10 | 11) {
            return false;
        }
        if current.level == next.level {
            return true;
        }
    }
    matches!(current.kind, 0 | 8 | 9)
        && !(current.data == 20
            && ((i > 1 && nodes[i - 1].data == 19) || next.is_some_and(|n| n.data == 19)))
}

fn simplify(
    world: &impl ShortcutWorld,
    nodes: &mut Vec<PlanNode>,
    permit: bool,
) -> Result<(), Unsupported> {
    let mut anchor = Cursor::at(world, nodes, 0)?;
    while anchor.index + 1 < nodes.len() {
        let mut via = Cursor::at(world, nodes, anchor.index + 1)?;
        let mut to = via;
        to.next(world, nodes)?;
        loop {
            let allowed = skippable(nodes, via.index, permit);
            if allowed && anchor.reaches(world, nodes, via, to)? {
                via = to;
                if via.index + 1 == nodes.len() {
                    return anchor.join(world, nodes, via);
                }
                to.next(world, nodes)?;
                continue;
            }
            let missed = to;
            to.next(world, nodes)?;
            if allowed
                && to.index + 1 < nodes.len()
                && skippable(nodes, missed.index, permit)
                && anchor.reaches(world, nodes, missed, to)?
            {
                via = to;
                to.next(world, nodes)?;
                continue;
            }
            anchor.join(world, nodes, via)?;
            break;
        }
    }
    Ok(())
}

pub(super) fn shorten(
    world: &impl ShortcutWorld,
    nodes: &mut Vec<PlanNode>,
    permit: bool,
    crossings: bool,
) -> Result<(), Unsupported> {
    if nodes.len() < 2 {
        return Ok(());
    }
    curves::mark(nodes, crossings);
    curves::shift_markers(world, nodes)?;
    let end = nodes.len() - 1;
    curves::release_turns(nodes, end, 2, 0.75968, crossings);
    curves::bend(world, nodes)?;
    simplify(world, nodes, permit)
}
