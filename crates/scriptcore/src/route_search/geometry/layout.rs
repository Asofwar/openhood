//! The squares of a floor and the squares beside each, for all searches on it.

use std::{
    mem::size_of,
    ops::Range,
    sync::{Arc, Mutex, Weak},
};

use super::{
    quadtree::{sides, Cell},
    Leaf, Level, LotGeometry, NodePoint, Sample, Square, Unsupported,
};

/// No number yet.
const NONE: u32 = u32::MAX;
/// What the layouts between the searches may take together.
const KEPT_BYTES: usize = 16 << 20;

/// The layouts that no search uses now, the last used at the end.
static KEPT: Mutex<Vec<Layout>> = Mutex::new(Vec::new());

/// The shape of a floor's tree, as far as searches have met it. It knows no
/// class, owner or filter. An [`Arc<Level>`] with a [`Weak`] is never changed in
/// place, so the shape holds as long as the floor is the same allocation: an
/// edit, a moved object or a passage of a route makes another one.
pub(super) struct Layout {
    level: Weak<Level>,
    root: Square,
    /// Where the leaves of each tree node begin in `leaves`: a branch has four
    /// places, for its empty quarters.
    nodes: Vec<u32>,
    leaves: Vec<u32>,
    met: Vec<Met>,
    /// The numbers of the squares of the leaves.
    parts: Vec<u32>,
    squares: Vec<Place>,
    links: Vec<u32>,
    /// The number that a search gave each square, plus the `base` of the
    /// search. Lower values are of earlier searches.
    marks: Vec<u32>,
    base: u32,
    /// The base of the next search, above all marks.
    next: u32,
}

/// A leaf that a search has met.
struct Met {
    leaf: Leaf,
    /// Its first place in [`Layout::parts`].
    parts: u32,
    /// The leaf last met beyond each side.
    beside: [u32; 4],
}

struct Place {
    square: Square,
    /// Its leaf in [`Layout::met`] and the bit of the leaf's masks.
    leaf: u32,
    bit: Option<u8>,
    /// The number of squares beside it, once asked, and the first in
    /// [`Layout::links`].
    around: Option<u16>,
    first: u32,
}

/// The layout of the floor for a new search, which gives it back to [`keep`].
pub(super) fn take(level: &Arc<Level>, root: Square) -> Layout {
    let mut kept = KEPT.lock().unwrap_or_else(|poison| poison.into_inner());
    let same = |layout: &Layout| {
        std::ptr::eq(layout.level.as_ptr(), Arc::as_ptr(level)) && layout.root == root
    };
    if let Some(index) = kept.iter().position(same) {
        let mut layout = kept.remove(index);
        layout.base = layout.next;
        if layout.base < u32::MAX / 2 {
            return layout;
        }
    }
    drop(kept);
    Layout {
        level: Arc::downgrade(level),
        root,
        nodes: vec![NONE; level.nodes.len().max(1)],
        leaves: Vec::new(),
        met: Vec::new(),
        parts: Vec::new(),
        squares: Vec::new(),
        links: Vec::new(),
        marks: Vec::new(),
        base: 1,
        next: 1,
    }
}

pub(super) fn keep(layout: Layout) {
    let mut kept = KEPT.lock().unwrap_or_else(|poison| poison.into_inner());
    kept.retain(|other| other.level.strong_count() > 0);
    kept.push(layout);
    let mut bytes = 0;
    let within = kept.iter().rev().take_while(|layout| {
        bytes += layout.bytes();
        bytes <= KEPT_BYTES
    });
    let surplus = kept.len() - within.count();
    kept.drain(..surplus);
}

/// Whether the square is what the tree has at the point.
fn holds(square: Square, point: NodePoint) -> bool {
    let half = square.size * 0.5;
    let within = |at: f32, middle: f32| middle - half <= at && at < middle + half;
    within(point.x, square.x) && within(point.z, square.z)
}

impl Layout {
    fn bytes(&self) -> usize {
        let numbers = [
            &self.nodes,
            &self.leaves,
            &self.parts,
            &self.links,
            &self.marks,
        ];
        numbers.map(Vec::capacity).iter().sum::<usize>() * size_of::<u32>()
            + self.met.capacity() * size_of::<Met>()
            + self.squares.capacity() * size_of::<Place>()
    }

    /// The number of squares that searches have met.
    #[cfg(test)]
    pub(super) fn known(&self) -> usize {
        self.squares.len()
    }

    /// The number that this search gave the square.
    pub(super) fn mark(&self, square: u32) -> Option<u32> {
        self.marks[square as usize].checked_sub(self.base)
    }

    pub(super) fn set_mark(&mut self, square: u32, number: u32) {
        let mark = self.base + number;
        self.marks[square as usize] = mark;
        self.next = self.next.max(mark + 1);
    }

    pub(super) fn sample<'a>(&self, level: &'a Level, square: u32) -> Sample<'a> {
        let place = &self.squares[square as usize];
        let point = NodePoint {
            x: place.square.x,
            z: place.square.z,
            level: level.floor,
        };
        let bit = place.bit.map(|bit| 1 << bit);
        let leaf = &self.met[place.leaf as usize].leaf;
        leaf.sample(level, point, place.square, bit)
    }

    fn meet(&mut self, leaf: Leaf) -> u32 {
        let first = &mut self.nodes[leaf.node as usize];
        if *first == NONE {
            *first = self.leaves.len() as u32;
            let places = if leaf.quarter.is_some() { 4 } else { 1 };
            self.leaves.resize(self.leaves.len() + places, NONE);
        }
        let place = &mut self.leaves[*first as usize + usize::from(leaf.quarter.unwrap_or(0))];
        if *place == NONE {
            *place = self.met.len() as u32;
            self.met.push(Met {
                leaf,
                parts: self.parts.len() as u32,
                beside: [NONE; 4],
            });
            let parts = if leaf.header & 8 != 0 { 1 } else { 64 };
            self.parts.resize(self.parts.len() + parts, NONE);
        }
        *place
    }

    /// The square of a leaf at a point inside it.
    pub(super) fn square_at(&mut self, leaf: Leaf, point: NodePoint) -> u32 {
        let leaf = self.meet(leaf);
        self.part(leaf, point)
    }

    fn part(&mut self, leaf: u32, point: NodePoint) -> u32 {
        let met = &self.met[leaf as usize];
        let (square, bit) = met.leaf.square.sample(point, met.leaf.header);
        let bit = bit.map(|bit| bit.trailing_zeros() as u8);
        let number = &mut self.parts[met.parts as usize + usize::from(bit.unwrap_or(0))];
        if *number == NONE {
            *number = self.squares.len() as u32;
            self.squares.push(Place {
                square,
                leaf,
                bit,
                around: None,
                first: 0,
            });
            self.marks.push(0);
        }
        *number
    }

    /// Nearly all points beside a square lie in its leaf or in the leaf that
    /// was beyond the same side the last time.
    fn beside(
        &mut self,
        geometry: &LotGeometry,
        level: &Level,
        home: u32,
        point: NodePoint,
    ) -> Result<u32, Unsupported> {
        let Met { leaf, beside, .. } = &self.met[home as usize];
        let square = leaf.square;
        if holds(square, point) {
            return Ok(self.part(home, point));
        }
        let half = square.size * 0.5;
        let side = if point.x < square.x - half {
            0
        } else if point.x >= square.x + half {
            1
        } else if point.z < square.z {
            2
        } else {
            3
        };
        let last = beside[side];
        if last != NONE && holds(self.met[last as usize].leaf.square, point) {
            return Ok(self.part(last, point));
        }
        let leaf = geometry.leaf(level, point, false).ok_or(Unsupported)?;
        let next = self.meet(leaf);
        self.met[home as usize].beside[side] = next;
        Ok(self.part(next, point))
    }

    /// Where the squares around one are, for [`Self::link`].
    pub(super) fn around(
        &mut self,
        geometry: &LotGeometry,
        level: &Level,
        square: u32,
    ) -> Result<Range<u32>, Unsupported> {
        let place = &self.squares[square as usize];
        if let Some(count) = place.around {
            return Ok(place.first..place.first + u32::from(count));
        }
        let (home, first) = (place.leaf, self.links.len());
        let cell = |square: Square| Cell {
            x: square.x,
            z: square.z,
            size: square.size,
            level: level.floor,
            ..Cell::default()
        };
        let [x, z] = geometry.min;
        let found = sides([x, z, geometry.side], cell(place.square), |point| {
            let next = self.beside(geometry, level, home, point)?;
            self.links.push(next);
            Ok(cell(self.squares[next as usize].square))
        });
        let count =
            found.and_then(|()| u16::try_from(self.links.len() - first).map_err(|_| Unsupported));
        if count.is_err() {
            self.links.truncate(first);
        }
        let place = &mut self.squares[square as usize];
        (place.first, place.around) = (first as u32, Some(count?));
        Ok(place.first..self.links.len() as u32)
    }

    pub(super) fn link(&self, index: u32) -> u32 {
        self.links[index as usize]
    }
}
