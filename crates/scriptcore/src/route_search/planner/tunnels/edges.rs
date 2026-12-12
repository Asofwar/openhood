//! Refresh exterior lot exits after changes to the portal table.

use super::{
    insert, update_references, Arc, LotConnectivity, PortalObject, TunnelFootprint, Unsupported,
    EDGE,
};
use std::{cmp::Ordering, collections::BTreeMap};

type Point = [f32; 2];
type Flags = BTreeMap<u32, u32>;
const EPSILON: f32 = 1.0 / 65536.0;
const BLOCKED: u32 = 1 << 29;

/// Floor resource or index of an eligible layer of terrain paint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Surface {
    Floor([u32; 4]),
    Paint(u32),
}

pub(crate) trait EdgeWorld {
    fn size(&self) -> Result<[u32; 2], Unsupported>;
    fn ground_tree(&self, level: i32) -> bool;
    fn occupied(&self, lot: &LotConnectivity, rect: [Point; 2]) -> Result<bool, Unsupported>;
    /// The saved lot transform determines the roadside probe from this world waypoint.
    fn road_flags(&self, waypoint: Point) -> Result<[bool; 2], Unsupported>;
    fn anchor(&self, level: i32) -> Result<Option<Point>, Unsupported>;
    fn paving(
        &self,
        cell: [i32; 2],
        level: i32,
        previous: Option<Surface>,
    ) -> Result<Option<Surface>, Unsupported>;
}

#[derive(Clone, Copy)]
struct Bounds {
    size: [u32; 2],
    level: i32,
}

fn axis(side: u32) -> Option<usize> {
    match side {
        1 | 4 => Some(0),
        2 | 8 => Some(1),
        _ => None,
    }
}

fn direction(p: &PortalObject) -> u32 {
    p.waypoint >> 24 & 15
}

impl LotConnectivity {
    /// A refresh mirrors the exit's blocked bit into the street vertex.
    pub(crate) fn refreshed_exit(&self, tile: u16, node: u16) -> Option<(u16, bool)> {
        if !self.exits_refreshed {
            return None;
        }
        let key = u32::from(tile) << 16 | u32::from(node);
        let index = *self.edge_waypoints.get(&key)?;
        let portals = &self.areas.get(usize::from(self.shared_area))?.portals;
        let exit = portals.get(usize::from(index))?.as_ref()?;
        if !exit.shared_ends()
            || exit.waypoint & 0x3fff != u32::from(tile)
            || (exit.waypoint >> 14) & 0x3ff != u32::from(node)
        {
            return None;
        }
        Some((u16::from(index), exit.waypoint & BLOCKED != 0))
    }
}

fn offsets(limit: i32) -> impl Iterator<Item = i32> {
    std::iter::once(0).chain((1..=limit).flat_map(|n| [n, -n]))
}

fn apply(rows: &[[f32; 4]; 4], [x, z]: Point) -> Point {
    [0, 2].map(|i| (x * rows[0][i] + 0.0 * rows[1][i]) + z * rows[2][i] + rows[3][i])
}

fn spacing(lot: &LotConnectivity) -> Point {
    let mut half = [0.0f32; 2];
    let mut previous = None;
    let mut side = 0;
    for door in lot.portal_list.iter().filter(|p| p.shared_ends()) {
        let current = direction(door);
        let Some(axis) = axis(current) else {
            if half.iter().all(|r| r.abs() >= EPSILON) {
                break;
            }
            side = 0;
            previous = None;
            continue;
        };
        let p = door.ends[1];
        if current != side {
            side = current;
            previous = Some(p);
        } else if let Some(start) = previous.take() {
            let dx = f64::from(start.x - p.x);
            let dz = f64::from(start.z - p.z);
            half[axis] = ((dx * dx + dz * dz).sqrt() * 0.5) as f32;
        }
    }
    half
}

impl Bounds {
    fn side(self, [x, z]: Point) -> u32 {
        let [w, d] = self.size.map(|v| v as f32);
        let horizontal = if x < 0.25 {
            8
        } else if x > w - 0.25 {
            2
        } else {
            0
        };
        let vertical = if z < 0.25 {
            1
        } else if z > d - 0.25 {
            4
        } else {
            0
        };
        horizontal | vertical
    }

    fn key(self, side: u32, point: Point) -> u32 {
        let [mut x, mut z] = point.map(|c| c as i32 as u32);
        match side {
            1 => z = 0,
            2 => x = self.size[0] - 1,
            4 => z = self.size[1] - 1,
            8 => x = 0,
            _ => {}
        }
        x << 16 | z
    }

    fn scan<W: EdgeWorld>(self, world: &W, lot: &mut LotConnectivity) -> Result<(), Unsupported> {
        if !world.ground_tree(self.level) {
            return Ok(());
        }
        let mut flags = Flags::new();
        for (side, axis) in [(1, 0), (2, 1), (4, 0), (8, 1)] {
            // The scan reuses the side's starting key for every sample.
            let key = self.key(side, [0.; 2]);
            for n in 1..self.size[axis] - 1 {
                let mut lo = [n as f32; 2];
                let mut hi = [n as f32 + 1.0; 2];
                let other = 1 - axis;
                if matches!(side, 1 | 8) {
                    lo[other] = -0.123;
                    hi[other] = 0.5;
                } else {
                    hi[other] = self.size[other] as f32 + 0.123;
                    lo[other] = hi[other] - 0.5;
                }
                flags.insert(key, u32::from(world.occupied(lot, [lo, hi])?));
            }
        }
        lot.edge_flags = flags;
        Ok(())
    }

    fn landing(self, flags: &Flags, mut point: Point, radius: Point) -> (Point, Option<bool>) {
        let side = self.side(point);
        let Some(axis) = axis(side) else {
            return (point, None);
        };
        let center = point[axis].floor() + 0.5;
        // Larger offsets are always outside the range of legal tiles.
        let limit = (radius[axis] as i32).min(self.size[axis] as i32);
        for offset in offsets(limit) {
            let candidate = center + offset as f32;
            if candidate < 1.0 || candidate > self.size[axis] as f32 - 1.1 {
                continue;
            }
            point[axis] = candidate;
            if flags
                .get(&self.key(side, point))
                .is_some_and(|f| f & 1 == 0)
            {
                return (point, Some(false));
            }
        }
        point[axis] = center;
        (point, Some(true))
    }

    fn shape(self, lot: &LotConnectivity, p: &PortalObject) -> TunnelFootprint {
        let point = [p.ends[0].x, p.ends[0].z];
        let mut lo = point.map(|c| c - 0.123);
        let mut hi = point.map(|c| c + 0.123);
        for (axis, low, high) in [(0, 8, 2), (1, 1, 4)] {
            if direction(p) & low != 0 {
                lo[axis] = 0.;
                hi[axis] = 0.5;
            }
            if direction(p) & high != 0 {
                hi[axis] = self.size[axis] as f32;
                lo[axis] = hi[axis] - 0.5;
            }
        }
        TunnelFootprint {
            lot_id: lot.lot_id,
            id: p.owner,
            level: 0,
            kind: EDGE,
            class: 0,
            cost: 1.0,
            polygon: [lo, [lo[0], hi[1]], hi, [hi[0], lo[1]]],
        }
    }

    fn move_exit<W: EdgeWorld>(
        self,
        world: &W,
        lot: &mut LotConnectivity,
        door: &mut Arc<PortalObject>,
        seed: Point,
        radius: Point,
    ) -> Result<(), Unsupported> {
        if !door.shared_ends() {
            return Ok(());
        }
        let ([x, z], blocked) = self.landing(&lot.edge_flags, seed, radius);
        let previous = door.ends[0];
        if blocked.map_or(true, |flag| flag == (door.waypoint & BLOCKED != 0))
            && previous.level == self.level
            && (previous.x - x).abs() <= EPSILON
            && (previous.z - z).abs() <= EPSILON
        {
            return Ok(());
        }
        let p = Arc::make_mut(door);
        let side = direction(p);
        p.ends[0].x = x;
        p.ends[0].z = z;
        p.ends[0].level = self.level;
        if let Some(flag) = lot.edge_flags.get(&self.key(side, [x, z])) {
            p.waypoint = (p.waypoint & !BLOCKED) | ((flag & 1) << 29);
        }
        let mut outward = [x, z];
        for (axis, low, high) in [(0, 8, 2), (1, 1, 4)] {
            if side & low != 0 {
                outward[axis] -= 0.3;
            }
            if side & high != 0 {
                outward[axis] += 0.3;
            }
        }
        p.waypoint_position = apply(&lot.matrices[1], outward);
        let [road, sidewalk] = world.road_flags(p.waypoint_position)?;
        p.waypoint =
            (p.waypoint & !0x5000_0000) | (u32::from(road) << 28) | (u32::from(sidewalk) << 30);
        if !lot.removed_footprints.contains(&p.owner) {
            lot.removed_footprints.push(p.owner);
        }
        insert(lot, self.shape(lot, p), true);
        Ok(())
    }

    fn target<W: EdgeWorld>(
        self,
        world: &W,
        flags: &Flags,
        side: u32,
        anchor: Point,
    ) -> Result<([i32; 2], bool), Unsupported> {
        let a = axis(side).ok_or(Unsupported)?;
        let mut cell = anchor.map(|x| i32::from(x as i32 as i8));
        cell[1 - a] = if matches!(side, 2 | 4) {
            self.size[1 - a] as i32 - 1
        } else {
            0
        };
        let limit = self.size[a] as i32 - 1;
        let sample = |offset: i32, surface| {
            let mut at = cell;
            at[a] += offset;
            if !(1..limit).contains(&at[a])
                || flags
                    .get(&self.key(side, at.map(|n| n as f32)))
                    .is_some_and(|f| f & 1 != 0)
            {
                return Ok(None);
            }
            world.paving(at, self.level, surface)
        };
        for start in offsets(limit) {
            let Some(surface) = sample(start, None)? else {
                continue;
            };
            let mut lo = start;
            let mut hi = start;
            if start >= 0 {
                while sample(hi + 1, Some(surface))?.is_some() {
                    hi += 1;
                }
            }
            if start <= 0 {
                while sample(lo - 1, Some(surface))?.is_some() {
                    lo -= 1;
                }
            }
            cell[a] += (lo + hi) / 2;
            return Ok((cell, true));
        }
        Ok((cell, false))
    }

    fn select<W: EdgeWorld>(
        self,
        world: &W,
        flags: &Flags,
        portals: &[Arc<PortalObject>],
    ) -> Result<Option<(usize, Point)>, Unsupported> {
        if portals.is_empty() {
            return Ok(None);
        }
        let Some(anchor) = world.anchor(self.level)? else {
            return Ok(None);
        };
        let [x, z] = anchor;
        let [w, d] = self.size.map(|n| n as f32);
        let mut order = [(8, x), (2, w - x), (1, z), (4, d - z)];
        order.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(Ordering::Equal));
        let mut best = f32::MAX;
        let mut answer = None;
        for (rank, (side, _)) in order.into_iter().enumerate() {
            let axis = axis(side).ok_or(Unsupported)?;
            let (target, paved) = self.target(world, flags, side, anchor)?;
            let cell = target.map(|c| c as f32);
            let penalty = rank as f32 * 5.0 + if paved { 0.0 } else { 10.0 };
            for (index, door) in portals.iter().enumerate() {
                let mut end = [door.ends[0].x, door.ends[0].z];
                if !door.shared_ends()
                    || self.side(end) != side
                    || flags.get(&self.key(side, end)).is_some_and(|f| f & 1 != 0)
                {
                    continue;
                }
                let dx = end[0] - cell[0];
                let dz = end[1] - cell[1];
                let cost = dx * dx + dz * dz + penalty;
                if cost < best {
                    best = cost;
                    end[axis] = cell[axis] + 0.5;
                    answer = Some((index, end));
                }
            }
        }
        Ok(answer)
    }
}

pub(crate) fn refresh<W: EdgeWorld>(
    world: &W,
    lot: &mut LotConnectivity,
) -> Result<(), Unsupported> {
    let bounds = Bounds {
        size: world.size()?,
        level: lot.ground_level(),
    };
    if bounds.size.iter().any(|&n| n == 0 || n > i8::MAX as u32) {
        return Err(Unsupported);
    }
    bounds.scan(world, lot)?;
    let half = spacing(lot);
    let area = lot
        .areas
        .get(usize::from(lot.shared_area))
        .ok_or(Unsupported)?;
    let mut exits = area
        .portals
        .get(..lot.edge_count as usize)
        .ok_or(Unsupported)?
        .iter()
        .cloned()
        .collect::<Option<Vec<_>>>()
        .ok_or(Unsupported)?;
    for portal in &mut exits {
        let seed = portal.ends[1];
        bounds.move_exit(world, lot, portal, [seed.x, seed.z], half)?;
    }
    lot.main_entrance = -1;
    if let Some((index, point)) = bounds.select(world, &lot.edge_flags, &exits)? {
        bounds.move_exit(world, lot, &mut exits[index], point, half)?;
        lot.main_entrance = i32::from(index as i8);
    }
    let replacements: BTreeMap<_, _> = exits.into_iter().map(|p| (p.id, p)).collect();
    for portal in &mut lot.portal_list {
        if let Some(updated) = replacements.get(&portal.id) {
            *portal = Arc::clone(updated);
        }
    }
    update_references(lot);
    lot.exits_refreshed = true;
    Ok(())
}

#[cfg(test)]
mod tests;
