//! The local grid planner `0x620560` and its caller `0x671930`.
//!
//! `0x620560` is a jump point search over a byte grid: cells are `y·width +
//! x`, a non-zero byte is open. A second byte grid (the "special" grid) marks
//! cells whose passage costs `scale` instead of 1 and that end jumps. The
//! open list is an MSVC binary heap of `(cell, f)` pairs, `g` and the parent
//! live in a hash map, a byte vector closes cells.
//!
//! Helpers: `0x61F7E0` (direction between cells), `0x61F750`/`0x61F890`
//! (neighbor cell), `0x61F9A0`/`0x61F9E0` (cell tests), `0x61FA10` (forced
//! directions), `0x61FE10` (jump), `0x61FFA0` (step cost), `0x620120`
//! (heuristic), the heap `0x61F830`/`0x6EB480`/`0x620280`/`0x620490`/
//! `0x6201C0`. The cost object of `0x671930` (vtable `0xFEF3A8`) is
//! [`EndpointCost`]; its segment cost `0x66E2A0` stays behind
//! [`SegmentCost`].

use std::collections::HashMap;

use super::portal_cost::path_type_mask;

/// A cell of the local grid as `(x, y)`.
pub(crate) type Cell = (u32, u32);

/// `0x61FA10`/`0x61FFA0` hooks: the object `a9` of `0x620560`.
pub(crate) trait LocalCost {
    /// vslot `0x00`: the step `from -> to` uses [`LocalCost::cost`].
    fn applies(&self, from: Cell, to: Cell) -> bool;
    /// vslot `0x04`: every direction around `cell` may be forced.
    fn forced(&self, cell: Cell) -> bool;
    /// vslot `0x08`: the x87 step cost.
    fn cost(&self, from: Cell, to: Cell, scale: f32) -> f64;
}

/// `0x66E2A0(grid, a1, context, from x, from y, to x, to y)`: the world cost
/// of a straight segment, called by the cost object of `0x671930`.
pub(crate) trait SegmentCost {
    fn segment_cost(&self, from: [f32; 2], to: [f32; 2]) -> f64;
}

/// The cost object of `0x671930` (`0x66DBE0`, vtable `0xFEF3A8`).
pub(crate) struct EndpointCost<'a, S: SegmentCost> {
    pub(crate) segments: &'a S,
    /// `+0x10`, `+0x14`
    pub(crate) start: Cell,
    /// `+0x18`, `+0x1C`
    pub(crate) goal: Cell,
    /// `+0x20`, `+0x24`: exact position of the start cell.
    pub(crate) start_position: [f32; 2],
    /// `+0x28`, `+0x2C`
    pub(crate) goal_position: [f32; 2],
}

impl<S: SegmentCost> EndpointCost<'_, S> {
    /// The point of a cell: the exact end for the start and goal cells,
    /// else `(x + 0.5)·4, (y + 0.5)·4`.
    fn point(&self, cell: Cell, end: Cell, exact: [f32; 2]) -> [f32; 2] {
        if cell == end {
            exact
        } else {
            [
                ((f64::from(cell.0) + 0.5) * 4.0) as f32,
                ((f64::from(cell.1) + 0.5) * 4.0) as f32,
            ]
        }
    }
}

impl<S: SegmentCost> LocalCost for EndpointCost<'_, S> {
    /// `0x66DCB0`
    fn applies(&self, from: Cell, to: Cell) -> bool {
        self.forced(from) && self.forced(to)
    }

    /// `0x66DC50`: within 3 cells (both axes, signed) of the start or goal.
    fn forced(&self, cell: Cell) -> bool {
        // `cdq` absolute values: `i32::MIN` stays negative and passes.
        let near = |end: Cell| {
            (cell.0.wrapping_sub(end.0) as i32).wrapping_abs() <= 3
                && (cell.1.wrapping_sub(end.1) as i32).wrapping_abs() <= 3
        };
        near(self.start) || near(self.goal)
    }

    /// `0x66F430`: the scale is not used.
    fn cost(&self, from: Cell, to: Cell, _: f32) -> f64 {
        let from = self.point(from, self.start, self.start_position);
        let to = self.point(to, self.goal, self.goal_position);
        self.segments.segment_cost(from, to)
    }
}

/// The two byte grids of one search.
#[derive(Clone, Copy)]
pub(crate) struct Grids<'a> {
    /// Argument 1: non-zero is open.
    pub(crate) open: &'a [u8],
    /// Argument 2: non-zero is special.
    pub(crate) special: &'a [u8],
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Grids<'_> {
    fn inside(&self, cell: Cell) -> bool {
        cell.0 < self.width && cell.1 < self.height
    }

    fn byte(grid: &[u8], index: u32) -> u8 {
        grid.get(index as usize).copied().unwrap_or(0)
    }

    fn index(&self, cell: Cell) -> u32 {
        cell.1.wrapping_mul(self.width).wrapping_add(cell.0)
    }

    fn xy(&self, index: u32) -> Cell {
        (index % self.width, index / self.width)
    }

    /// `0x61F9E0`
    fn is_open(&self, cell: Cell) -> bool {
        self.inside(cell) && Self::byte(self.open, self.index(cell)) != 0
    }

    fn is_special(&self, cell: Cell) -> bool {
        self.inside(cell) && Self::byte(self.special, self.index(cell)) != 0
    }

    /// `0x61F9A0`: open and not special.
    fn is_plain(&self, cell: Cell) -> bool {
        self.inside(cell)
            && Self::byte(self.open, self.index(cell)) != 0
            && Self::byte(self.special, self.index(cell)) == 0
    }
}

/// `0x61F890`: the neighbor of a cell in a direction (no bounds check).
/// Direction 0 is `y - 1`, then clockwise in steps of 45° (`2` is `x + 1`,
/// `4` is `y + 1`, `6` is `x - 1`).
pub(crate) fn step(cell: Cell, direction: u32) -> Cell {
    let (x, y) = cell;
    match direction & 7 {
        0 => (x, y.wrapping_sub(1)),
        1 => (x.wrapping_add(1), y.wrapping_sub(1)),
        2 => (x.wrapping_add(1), y),
        3 => (x.wrapping_add(1), y.wrapping_add(1)),
        4 => (x, y.wrapping_add(1)),
        5 => (x.wrapping_sub(1), y.wrapping_add(1)),
        6 => (x.wrapping_sub(1), y),
        _ => (x.wrapping_sub(1), y.wrapping_sub(1)),
    }
}

/// `0x61F750`: the neighbor of a cell index; rows wrap.
fn step_index(width: u32, cell: u32, direction: u32) -> u32 {
    match direction & 7 {
        0 => cell.wrapping_sub(width),
        1 => cell.wrapping_sub(width).wrapping_add(1),
        2 => cell.wrapping_add(1),
        3 => cell.wrapping_add(width).wrapping_add(1),
        4 => cell.wrapping_add(width),
        5 => cell.wrapping_add(width).wrapping_sub(1),
        6 => cell.wrapping_sub(1),
        _ => cell.wrapping_sub(width).wrapping_sub(1),
    }
}

/// `0x61F7E0`: direction from `from` to `to`, `0xFF` for the same cell.
pub(crate) fn direction(from: Cell, to: Cell) -> u8 {
    use std::cmp::Ordering::{Equal, Greater, Less};
    match (from.0.cmp(&to.0), from.1.cmp(&to.1)) {
        (Equal, Greater) => 0,
        (Equal, Less) => 4,
        (Equal, Equal) => 0xFF,
        (Less, Greater) => 1,
        (Less, Less) => 3,
        (Less, Equal) => 2,
        (Greater, Less) => 5,
        (Greater, Greater) => 7,
        (Greater, Equal) => 6,
    }
}

fn bit(direction: u8) -> u8 {
    1 << (direction & 7)
}

/// `0x61FA10`: directions forced open at `cell` when arriving in
/// `direction` (`0xFF` — none).
fn forced<C: LocalCost + ?Sized>(
    grids: &Grids<'_>,
    cell: Cell,
    direction: u8,
    cost: Option<&C>,
) -> u8 {
    if direction == 0xFF {
        return 0;
    }
    let d = direction;
    let special = grids.is_special(cell);
    if cost.is_some_and(|cost| cost.forced(cell)) {
        return bit(d.wrapping_sub(2))
            | bit(d.wrapping_add(2))
            | bit(d.wrapping_sub(1))
            | bit(d.wrapping_add(1));
    }
    let plain = |offset: u8| grids.is_plain(step(cell, u32::from(offset)));
    let mut mask = 0u8;
    if d & 1 != 0 {
        if plain(d.wrapping_sub(2)) && !plain(d.wrapping_sub(3)) {
            mask = bit(d.wrapping_sub(2));
        }
        if plain(d.wrapping_add(2)) && !plain(d.wrapping_add(3)) {
            mask |= bit(d.wrapping_add(2));
        }
    } else {
        if plain(d.wrapping_sub(1)) && !plain(d.wrapping_sub(2)) {
            mask = bit(d.wrapping_sub(1));
        }
        if plain(d.wrapping_add(1)) && !plain(d.wrapping_add(2)) {
            mask |= bit(d.wrapping_add(1));
        }
    }
    let differs = |offset: u8| grids.is_special(step(cell, u32::from(offset))) != special;
    if differs(d) {
        return mask
            | bit(d.wrapping_sub(2))
            | bit(d.wrapping_add(2))
            | bit(d.wrapping_sub(1))
            | bit(d.wrapping_add(1));
    }
    if differs(d.wrapping_sub(1)) {
        mask |= bit(d.wrapping_sub(2)) | bit(d.wrapping_add(1)) | bit(d.wrapping_sub(1));
    }
    if differs(d.wrapping_add(1)) {
        mask |= bit(d.wrapping_add(2)) | bit(d.wrapping_add(1)) | bit(d.wrapping_sub(1));
    }
    mask
}

/// `0x61FE10`: jump from `cell` in `direction`; `None` is `-1`.
///
/// The native function calls itself for the continuation in the same
/// direction as its last action; that tail call is a loop here.
fn jump<C: LocalCost + ?Sized>(
    grids: &Grids<'_>,
    goal: u32,
    mut cell: u32,
    direction: u8,
    escape: bool,
    cost: Option<&C>,
) -> Option<u32> {
    loop {
        let next = step_index(grids.width, cell, u32::from(direction));
        let next_xy = grids.xy(next);
        let open = next_xy.1 < grids.height && Grids::byte(grids.open, next) != 0;
        if escape {
            // From a blocked start: only blocked cells expand, to any cell
            // inside the grid.
            if grids.is_open(grids.xy(cell)) {
                return None;
            }
            return (next_xy.1 < grids.height).then_some(next);
        }
        if !open {
            return None;
        }
        if next == goal || forced(grids, next_xy, direction, cost) != 0 || grids.is_special(next_xy)
        {
            return Some(next);
        }
        if direction & 1 != 0 {
            for side in [direction.wrapping_sub(1) & 7, direction.wrapping_add(1) & 7] {
                if jump(grids, goal, next, side, false, cost).is_some() {
                    return Some(next);
                }
            }
        }
        cell = next;
    }
}

/// `0x620120`: the heuristic `max(|dx|, |dy|)` between two cells.
fn heuristic(width: u32, from: u32, to: u32) -> f32 {
    let (ax, ay) = (from % width, from / width);
    let (bx, by) = (to % width, to / width);
    let dy = (f64::from(ay) - f64::from(by)).abs();
    let dx = (f64::from(ax) - f64::from(bx)).abs();
    // The sign bit of `f32(dx - dy)` picks `dy`.
    if ((dx - dy) as f32).is_sign_negative() {
        dy as f32
    } else {
        dx as f32
    }
}

/// `0x61FFA0`: the x87 cost of a step between two cells.
fn step_cost<C: LocalCost + ?Sized>(
    grids: &Grids<'_>,
    from: u32,
    to: u32,
    scale: f32,
    cost: Option<&C>,
) -> f64 {
    let a = grids.xy(from);
    let b = grids.xy(to);
    if let Some(cost) = cost {
        if cost.applies(a, b) {
            return cost.cost(a, b, scale);
        }
    }
    let factor = if Grids::byte(grids.special, from) == 0 && Grids::byte(grids.special, to) == 0 {
        1.0
    } else {
        f64::from(scale)
    };
    let dx = f64::from(a.0) - f64::from(b.0);
    let dy = f64::from(a.1) - f64::from(b.1);
    if a.0 == b.0 || a.1 == b.1 {
        (dx.abs() + dy.abs()) * factor
    } else {
        (dy * dy + dx * dx).sqrt() * factor
    }
}

/// The open list: an MSVC heap of `(cell, f)` with the smallest `f` on top.
struct Heap(Vec<(u32, f32)>);

impl Heap {
    /// `0x61F830` (`_Push_heap`).
    fn sift_up(&mut self, mut hole: usize, top: usize, value: (u32, f32)) {
        while hole > top {
            let parent = (hole - 1) / 2;
            // `comiss; jbe`: stop unless the parent is strictly greater.
            if self.0[parent].1.partial_cmp(&value.1) != Some(std::cmp::Ordering::Greater) {
                break;
            }
            self.0[hole] = self.0[parent];
            hole = parent;
        }
        self.0[hole] = value;
    }

    /// `0x6EB480` (`_Adjust_heap`).
    fn adjust(&mut self, top: usize, bottom: usize, mut hole: usize, value: (u32, f32)) {
        let mut child = 2 * hole + 2;
        while child < bottom {
            if self.0[child].1 > self.0[child - 1].1 {
                child -= 1;
            }
            self.0[hole] = self.0[child];
            hole = child;
            child = 2 * child + 2;
        }
        if child == bottom {
            self.0[hole] = self.0[bottom - 1];
            hole = bottom - 1;
        }
        self.sift_up(hole, top, value);
    }

    /// `0x620490`
    fn push(&mut self, value: (u32, f32)) {
        self.0.push(value);
        let hole = self.0.len() - 1;
        self.sift_up(hole, 0, value);
    }

    /// `0x620280`
    fn pop(&mut self) {
        let last = self.0.len() - 1;
        let value = self.0[last];
        self.0[last] = self.0[0];
        self.adjust(0, last, 0, value);
        self.0.pop();
    }

    /// `0x6201C0`: move entry `index` to the end and push it back.
    fn reheap(&mut self, index: usize) {
        let last = self.0.len() - 1;
        let value = self.0[last];
        self.0[last] = self.0[index];
        self.adjust(0, last, index, value);
        let value = self.0[last];
        self.sift_up(last, 0, value);
    }
}

/// Search state of one cell in the hash map «PathPlan/extraData».
#[derive(Clone, Copy)]
struct Entry {
    g: f32,
    parent: u32,
}

const NO_PARENT: u32 = u32::MAX;
const NEW_ENTRY: Entry = Entry {
    g: 0.0,
    parent: NO_PARENT,
};

/// `0x620560(open, special, width, height, scale, start, goal, out, cost)`.
///
/// On success `out` holds the jump points from start to goal. A start or
/// goal outside the grid answers false and leaves `out` alone; an exhausted
/// search clears it.
pub(crate) fn plan_cells<C: LocalCost + ?Sized>(
    grids: &Grids<'_>,
    scale: f32,
    start: Cell,
    goal: Cell,
    out: &mut Vec<Cell>,
    cost: Option<&C>,
) -> bool {
    if !grids.inside(start) || !grids.inside(goal) {
        return false;
    }
    let width = grids.width;
    let start_index = grids.index(start);
    let goal_index = grids.index(goal);
    if start_index == goal_index {
        out.clear();
        out.push(start);
        return true;
    }
    let escape = Grids::byte(grids.open, start_index) == 0;
    let mut closed = vec![false; (width as usize) * (grids.height as usize)];
    let mut map: HashMap<u32, Entry> = HashMap::new();
    let mut heap = Heap(Vec::new());
    map.insert(start_index, NEW_ENTRY);
    heap.push((start_index, heuristic(width, start_index, goal_index)));
    while let Some(&(current, _)) = heap.0.first() {
        if current == goal_index {
            out.clear();
            out.push(grids.xy(current));
            let mut cell = current;
            loop {
                let parent = map.entry(cell).or_insert(NEW_ENTRY).parent;
                if parent == NO_PARENT {
                    break;
                }
                out.push(grids.xy(parent));
                cell = parent;
            }
            out.reverse();
            return true;
        }
        heap.pop();
        if let Some(slot) = closed.get_mut(current as usize) {
            *slot = true;
        }
        let current_xy = grids.xy(current);
        let (arrival, mut mask) = if current == start_index {
            (0xFF, 0xFF)
        } else {
            let parent = map.entry(current).or_insert(NEW_ENTRY).parent;
            let arrival = direction(grids.xy(parent), current_xy);
            let mask = if arrival == 0xFF {
                0xFF
            } else if arrival & 1 != 0 {
                bit(arrival) | bit(arrival.wrapping_sub(1)) | bit(arrival.wrapping_add(1))
            } else {
                bit(arrival)
            };
            (arrival, mask)
        };
        mask |= forced(grids, current_xy, arrival, cost);
        for side in 0..8u8 {
            if mask & (1 << side) == 0 {
                continue;
            }
            let Some(next) = jump(grids, goal_index, current, side, escape, cost) else {
                continue;
            };
            if closed.get(next as usize).copied().unwrap_or(false) {
                continue;
            }
            let base = map.entry(current).or_insert(NEW_ENTRY).g;
            let g = (step_cost(grids, current, next, scale, cost) + f64::from(base)) as f32;
            match map.get(&next).copied() {
                None => {
                    map.insert(next, Entry { g, parent: current });
                    let f = (f64::from(heuristic(width, next, goal_index)) + f64::from(g)) as f32;
                    heap.push((next, f));
                }
                Some(known) => {
                    if known.g > g {
                        // TS3W lowers `f` in a copy of the heap and re-sifts
                        // the real entry with its old `f`.
                        if let Some(index) = heap.0.iter().position(|entry| entry.0 == next) {
                            heap.reheap(index);
                            map.insert(next, Entry { g, parent: current });
                        }
                    }
                }
            }
        }
    }
    out.clear();
    false
}

/// The lot grid object of `0x671930`.
pub(crate) struct LotGrid<'a> {
    /// `+0x04`: width for cell indices of the caller.
    pub(crate) cell_width: u32,
    /// `+0x0C`: number of cells; an index up to it passes the check.
    pub(crate) cell_count: u32,
    /// `+0x1C`: first byte of the 2-byte record of each cell (its region;
    /// 0 is none).
    pub(crate) regions: &'a [u8],
    /// `+0x7A0`, `+0x7A4`
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// `+0x7B0`: open grids by layer (16-byte records, `+0x00` the data).
    pub(crate) layers: &'a [&'a [u8]],
    /// `+0x7C0`: special grids by path class (`0x66D6E0`).
    pub(crate) classes: &'a [&'a [u8]],
}

/// `0x1158610`: the nine 64-bit masks of `0x66D6E0` (low, high).
const CLASS_MASKS: [(u32, u32); 9] = [
    (0, 0x804),
    (0, 0x8),
    (0, 0x10),
    (0, 0x600),
    (0, 0x1),
    (0, 0x180),
    (0xC000_0000, 0),
    (0, 0x40),
    (0, 0x2),
];

/// `0x66D6E0`: path class of a path type, `1 + ` the first mask that covers
/// the permission mask of the type, 0 for none (and for type 0).
pub(crate) fn path_class(path_type: u32) -> usize {
    for (index, &(low, high)) in CLASS_MASKS.iter().enumerate() {
        if low & high != u32::MAX && path_type == 0 {
            continue;
        }
        let mask = path_type_mask(path_type);
        let (mask_low, mask_high) = (mask as u32, (mask >> 32) as u32);
        if mask_low & low == mask_low && mask_high & high == mask_high {
            return index + 1;
        }
    }
    0
}

/// `0x671930(a1, context, start, start x, start z, goal, goal x, goal z,
/// out)`: the local path between two cells of a lot grid as cell indices.
///
/// `segments` stands for `0x66E2A0` with the grid, `a1` and the context.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_lot<S: SegmentCost>(
    grid: &LotGrid<'_>,
    segments: &S,
    path_type: u32,
    start: u32,
    start_position: [f32; 2],
    goal: u32,
    goal_position: [f32; 2],
    out: &mut Vec<u32>,
) -> bool {
    out.clear();
    if start > grid.cell_count || goal > grid.cell_count {
        return false;
    }
    let region = |cell: u32| grid.regions.get(cell as usize * 2).copied().unwrap_or(0);
    if region(start) == 0 || region(start) != region(goal) {
        return false;
    }
    let family = path_type & 0xCF00;
    let mut layer = match family {
        0x4100 => 2,
        0x4200 => 3,
        0x4300 => 4,
        _ if matches!(family, 0xC00 | 0xD00 | 0xE00 | 0xF00 | 0x4500 | 0x4600) => 1,
        _ => 0,
    };
    let class = path_class(path_type);
    let start_cell = (start % grid.cell_width, start / grid.cell_width);
    let goal_cell = (goal % grid.cell_width, goal / grid.cell_width);
    while layer > 0 {
        let row = grid.width.wrapping_mul(start_cell.1);
        let data = grid.layers.get(layer).copied().unwrap_or(&[]);
        let index = row.wrapping_add(start_cell.0) as usize;
        if data.get(index).copied().unwrap_or(0) != 0 {
            break;
        }
        layer -= 1;
    }
    let cost = EndpointCost {
        segments,
        start: start_cell,
        goal: goal_cell,
        start_position,
        goal_position,
    };
    let grids = Grids {
        open: grid.layers.get(layer).copied().unwrap_or(&[]),
        special: grid.classes.get(class).copied().unwrap_or(&[]),
        width: grid.width,
        height: grid.height,
    };
    let mut path = Vec::new();
    if !plan_cells(&grids, 40.0, start_cell, goal_cell, &mut path, Some(&cost)) {
        return false;
    }
    out.extend(
        path.iter()
            .map(|&(x, y)| y.wrapping_mul(grid.cell_width).wrapping_add(x)),
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cost object that never applies.
    struct NoCost;

    impl LocalCost for NoCost {
        fn applies(&self, _: Cell, _: Cell) -> bool {
            false
        }
        fn forced(&self, _: Cell) -> bool {
            false
        }
        fn cost(&self, _: Cell, _: Cell, _: f32) -> f64 {
            unreachable!()
        }
    }

    const NONE: Option<&NoCost> = None;

    fn grids<'a>(open: &'a [u8], special: &'a [u8], width: u32) -> Grids<'a> {
        Grids {
            open,
            special,
            width,
            height: open.len() as u32 / width,
        }
    }

    #[test]
    fn directions_and_steps_agree() {
        for direction in 0..8u8 {
            let next = step((5, 5), u32::from(direction));
            assert_eq!(super::direction((5, 5), next), direction);
            assert_eq!(
                step_index(10, 55, u32::from(direction)),
                next.1 * 10 + next.0
            );
        }
        assert_eq!(direction((5, 5), (5, 5)), 0xFF);
        assert_eq!(direction((5, 5), (9, 1)), 1);
        // Row ends wrap in the index form only.
        assert_eq!(step_index(10, 9, 2), 10);
        assert_eq!(step((9, 0), 2), (10, 0));
    }

    #[test]
    fn heuristic_and_step_costs() {
        assert_eq!(heuristic(10, 0, 37), 7.0);
        assert_eq!(heuristic(10, 37, 0), 7.0);
        let open = [1u8; 12];
        let mut special = [0u8; 12];
        special[5] = 1;
        let grids = grids(&open, &special, 4);
        // Straight steps add the axes, diagonal ones take the length.
        assert_eq!(step_cost(&grids, 0, 3, 40.0, NONE), 3.0);
        assert_eq!(step_cost(&grids, 0, 10, 40.0, NONE), 8.0_f64.sqrt());
        // A special end scales the step.
        assert_eq!(step_cost(&grids, 0, 5, 40.0, NONE), 2.0_f64.sqrt() * 40.0);
    }

    #[test]
    fn the_heap_keeps_the_smallest_on_top_and_reheaps_old_values() {
        let mut heap = Heap(Vec::new());
        for (cell, f) in [(1, 5.0), (2, 3.0), (3, 4.0), (4, 3.0), (5, 1.0)] {
            heap.push((cell, f));
        }
        assert_eq!(heap.0, [(5, 1.0), (2, 3.0), (3, 4.0), (1, 5.0), (4, 3.0)]);
        heap.pop();
        assert_eq!(heap.0, [(2, 3.0), (4, 3.0), (3, 4.0), (1, 5.0)]);
        heap.pop();
        // Equal keys: the later push surfaces after the first pops.
        assert_eq!(heap.0[0], (4, 3.0));
        // Reheap moves an entry without changing its key.
        heap.reheap(1);
        assert_eq!(heap.0, [(4, 3.0), (3, 4.0), (1, 5.0)]);
    }

    #[test]
    fn forced_directions_follow_blocked_corners_and_special_edges() {
        // 3x3, the cell above the middle is blocked.
        let open = [1, 0, 1, 1, 1, 1, 1, 1, 1];
        let special = [0u8; 9];
        let g = grids(&open, &special, 3);
        // Moving right (2) at (1,1): up-right (1) is open, up (0) is not.
        assert_eq!(forced(&g, (1, 1), 2, NONE), 1 << 1);
        // Moving down-right (3) from (0,0) to (1,1): up-right (1) open, up (0)
        // blocked.
        assert_eq!(forced(&g, (1, 1), 3, NONE), 1 << 1);
        assert_eq!(forced(&g, (1, 1), 0xFF, NONE), 0);
        // A special cell ahead forces the four side directions.
        let special = [0, 0, 0, 0, 0, 1, 0, 0, 0];
        let g = grids(&[1u8; 9], &special, 3);
        assert_eq!(
            forced(&g, (1, 1), 2, NONE),
            (1 << 0) | (1 << 4) | (1 << 1) | (1 << 3)
        );
    }

    #[test]
    fn a_row_is_planned_with_one_jump() {
        let g = grids(&[1u8; 5], &[0u8; 5], 5);
        let mut out = vec![(9, 9)];
        assert!(plan_cells(&g, 40.0, (0, 0), (4, 0), &mut out, NONE));
        assert_eq!(out, [(0, 0), (4, 0)]);
        assert!(plan_cells(&g, 40.0, (2, 0), (2, 0), &mut out, NONE));
        assert_eq!(out, [(2, 0)]);
        // Ends outside the grid leave the output alone.
        assert!(!plan_cells(&g, 40.0, (5, 0), (2, 0), &mut out, NONE));
        assert_eq!(out, [(2, 0)]);
    }

    #[test]
    fn walls_are_walked_around_and_closed_grids_fail() {
        // 3x3 with the middle column blocked but its bottom cell.
        let open = [1, 0, 1, 1, 0, 1, 1, 1, 1];
        let g = grids(&open, &[0u8; 9], 3);
        let mut out = Vec::new();
        assert!(plan_cells(&g, 40.0, (0, 0), (2, 0), &mut out, NONE));
        assert_eq!(out.first(), Some(&(0, 0)));
        assert_eq!(out.last(), Some(&(2, 0)));
        assert!(out.iter().all(|&cell| g.is_open(cell)));
        // A blocked column does not separate the halves: index steps wrap
        // rows, and the down-left step `+width-1` of (0,1) is (2,1).
        let open = [1, 0, 1, 1, 0, 1, 1, 0, 1];
        let g = grids(&open, &[0u8; 9], 3);
        assert!(plan_cells(&g, 40.0, (0, 1), (2, 1), &mut out, NONE));
        assert_eq!(out, [(0, 1), (2, 1)]);
        // A blocked goal is never reached: the search fails and clears the
        // output.
        let open = [1, 1, 1, 1, 1, 1, 1, 1, 0];
        let g = grids(&open, &[0u8; 9], 3);
        out.push((7, 7));
        assert!(!plan_cells(&g, 40.0, (0, 0), (2, 2), &mut out, NONE));
        assert!(out.is_empty());
    }

    #[test]
    fn a_blocked_start_escapes_through_blocked_cells() {
        let g = grids(&[0, 0, 1], &[0u8; 3], 3);
        let mut out = Vec::new();
        assert!(plan_cells(&g, 40.0, (0, 0), (2, 0), &mut out, NONE));
        // The wrapped step `+width-1` reaches the goal from the start.
        assert_eq!(out, [(0, 0), (2, 0)]);
    }

    struct Segments;

    impl SegmentCost for Segments {
        fn segment_cost(&self, from: [f32; 2], to: [f32; 2]) -> f64 {
            f64::from(from[0]) * 1000.0 + f64::from(to[0])
        }
    }

    #[test]
    fn the_endpoint_cost_uses_exact_ends_near_start_and_goal() {
        let cost = EndpointCost {
            segments: &Segments,
            start: (2, 2),
            goal: (20, 20),
            start_position: [9.5, 9.25],
            goal_position: [81.0, 82.0],
        };
        assert!(cost.forced((5, 5)));
        assert!(!cost.forced((6, 5)));
        assert!(cost.forced((17, 23)));
        assert!(cost.applies((2, 2), (4, 4)));
        assert!(!cost.applies((2, 2), (10, 4)));
        assert_eq!(cost.cost((2, 2), (20, 20), 0.0), 9500.0 + 81.0);
        assert_eq!(cost.cost((3, 2), (19, 20), 0.0), 14000.0 + 78.0);
    }

    #[test]
    fn path_classes_read_the_permission_masks() {
        assert_eq!(path_class(0), 0);
        // 0x4500 has the high mask bit 0x40 only: the eighth record.
        assert_eq!(path_class(0x4500), 8);
    }

    #[test]
    fn lot_plans_check_regions_and_return_cells() {
        let layer0 = [1u8; 8];
        let layer1 = [0u8; 8];
        let regions = [1, 0, 1, 0, 1, 0, 1, 0, 2, 0, 1, 0, 1, 0, 1, 0];
        let grid = LotGrid {
            cell_width: 4,
            cell_count: 8,
            regions: &regions,
            width: 4,
            height: 2,
            layers: &[&layer0, &layer1],
            classes: &[&[0u8; 8]],
        };
        let mut out = vec![99];
        // Cell 4 is in region 2.
        assert!(!plan_lot(
            &grid, &Segments, 0, 0, [0.0; 2], 4, [0.0; 2], &mut out
        ));
        assert!(out.is_empty());
        assert!(plan_lot(
            &grid, &Segments, 0, 0, [0.0; 2], 3, [0.0; 2], &mut out
        ));
        assert_eq!(out, [0, 3]);
        // Indices above the cell count fail before the regions.
        assert!(!plan_lot(
            &grid, &Segments, 0, 9, [0.0; 2], 3, [0.0; 2], &mut out
        ));
    }
}
