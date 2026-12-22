//! In-place edits on a route's private copy of a floor.

use super::{Level, LevelMaskRef, Node, Square, LEAF};
use oh_formats::lot_routing::ShapeGroup;

const HOMOGENEOUS: u32 = 0x00ff_fff8;

/// One bit per homogeneous square of the three coarsest resolutions.
fn homogeneous(mask: u64) -> u32 {
    if mask == 0 || mask == u64::MAX {
        return HOMOGENEOUS;
    }
    let mut header = 0;
    for (width, start, pattern) in [(2, 4, 0x0f0f_0f0f_u64), (4, 8, 0x0303)] {
        for z in 0..width {
            for x in 0..width {
                let region = pattern << ((x + 8 * z) * (8 / width));
                let bits = mask & region;
                if bits == 0 || bits == region {
                    header |= 1 << (start + x + width * z);
                }
            }
        }
    }
    header
}

/// The mask at half the resolution, in the first quarter of a leaf. A cell
/// is set when any of the four it replaces was.
fn halved(mask: u64) -> u64 {
    (0..16)
        .filter(|cell| mask & (0x0303 << (2 * (cell % 4) + 16 * (cell / 4))) != 0)
        .fold(0, |quarter, cell| {
            quarter | 1 << (cell % 4 + 8 * (cell / 4))
        })
}

pub(super) fn group(contours: Vec<Vec<[f32; 2]>>) -> ShapeGroup {
    ShapeGroup::new(contours)
}

struct Insert<'a> {
    group: &'a ShapeGroup,
    padding: f32,
    index: u32,
}

/// The contours of a group that reach into a square, unless all may do so.
/// A lot's walls are one group, and most of them are far from any one cell.
fn part_in(group: &ShapeGroup, square: Square, padding: f32) -> Option<ShapeGroup> {
    if group.contours.len() < 8 {
        return None;
    }
    let reach = square.size * 0.5 + padding;
    let near = |contour: &&Vec<[f32; 2]>| {
        [square.x, square.z].iter().enumerate().all(|(axis, at)| {
            let values = contour.iter().map(|point| point[axis] - at);
            let (low, high) = values.fold((f32::MAX, f32::MIN), |(low, high), value| {
                (low.min(value), high.max(value))
            });
            low <= reach && high >= -reach
        })
    };
    let near: Vec<_> = group.contours.iter().filter(near).cloned().collect();
    (near.len() < group.contours.len()).then(|| ShapeGroup {
        cached: group.cached,
        ..self::group(near)
    })
}

impl Insert<'_> {
    fn mask(&self, square: Square) -> u64 {
        let size = square.size * 0.125;
        let x = square.x - square.size * 0.5;
        let z = square.z - square.size * 0.5;
        let mut mask = 0;
        for i in 0..64 {
            let sub = Square {
                x: x + ((i & 7) as f32 + 0.5) * size,
                z: z + ((i >> 3) as f32 + 0.5) * size,
                size,
            };
            if sub.overlaps_group(self.group, self.padding) {
                mask |= 1 << i;
            }
        }
        mask
    }
}

#[derive(PartialEq)]
enum Change {
    Same,
    Modified,
    Empty,
}

impl Level {
    pub(super) fn add_group(
        &mut self,
        square: Square,
        index: u32,
        group: &ShapeGroup,
        padding: f32,
    ) {
        let edit = Insert {
            index,
            group,
            padding,
        };
        if group.bounds[2] <= group.bounds[0]
            || group.bounds[3] <= group.bounds[1]
            || !square.overlaps_group(group, padding)
        {
            return;
        }
        if self.nodes.is_empty() {
            self.nodes.push(Node::Leaf {
                header: HOMOGENEOUS,
                range: 0..0,
            });
        }
        self.insert(0, square, &edit);
    }

    /// Insert at a node known to intersect the footprint. A leaf coarser than
    /// [`LEAF`] gets whole masks only, but one that was merged can have
    /// partial ones. When it becomes a branch, every old mask covers every
    /// child: a mask from a merge has cells in all four of them. The smallest
    /// leaf keeps its partial masks.
    fn insert(&mut self, node: usize, square: Square, edit: &Insert<'_>) {
        let mut children = match self.nodes[node].clone() {
            Node::Branch(children) => children,
            Node::Leaf { header, range } => {
                let mask = if square.size <= LEAF {
                    edit.mask(square)
                } else if square.covered_by(edit.group, edit.padding) {
                    u64::MAX
                } else {
                    0
                };
                if mask != 0 {
                    let start = self.masks.len();
                    self.masks.extend_from_within(range);
                    self.masks.push(LevelMaskRef {
                        level_index: edit.index,
                        mask,
                    });
                    self.nodes[node] = Node::Leaf {
                        header: header & homogeneous(mask),
                        range: start..self.masks.len(),
                    };
                    return;
                }
                if square.size <= LEAF {
                    return;
                }
                if range.is_empty() {
                    [0; 4]
                } else {
                    let start = self.masks.len();
                    for i in range {
                        self.masks.push(LevelMaskRef {
                            level_index: self.masks[i].level_index,
                            mask: u64::MAX,
                        });
                    }
                    std::array::from_fn(|_| {
                        let index = self.nodes.len() as u32;
                        self.nodes.push(Node::Leaf {
                            header: HOMOGENEOUS,
                            range: start..self.masks.len(),
                        });
                        index
                    })
                }
            }
        };
        for (quadrant, child) in children.iter_mut().enumerate() {
            let sub = square.child(quadrant);
            if sub.overlaps_group(edit.group, edit.padding) {
                if *child == 0 {
                    *child = self.nodes.len() as u32;
                    self.nodes.push(Node::Leaf {
                        header: HOMOGENEOUS,
                        range: 0..0,
                    });
                }
                let part = part_in(edit.group, sub, edit.padding);
                let edit = Insert {
                    group: part.as_ref().unwrap_or(edit.group),
                    ..*edit
                };
                self.insert(*child as usize, sub, &edit);
            }
        }
        self.nodes[node] = Node::Branch(children);
    }

    pub(super) fn remove_groups(&mut self, removed: &[bool]) {
        if !self.nodes.is_empty() && self.remove(0, removed) == Change::Empty {
            self.nodes.clear();
            self.masks.clear();
        }
    }

    fn remove(&mut self, node: usize, removed: &[bool]) -> Change {
        match self.nodes[node].clone() {
            Node::Leaf { header: old, range } => {
                let drop =
                    |item: &LevelMaskRef| removed.get(item.level_index as usize) == Some(&true);
                if !self.masks[range.clone()].iter().any(drop) {
                    return Change::Same;
                }
                let start = self.masks.len();
                // Only squares that are not homogeneous yet are looked at again.
                // In a merged leaf the others may be so by its first quarter.
                let mut header = HOMOGENEOUS;
                for index in range {
                    let item = self.masks[index];
                    if !drop(&item) {
                        self.masks.push(item);
                        header &= homogeneous(item.mask);
                    }
                }
                self.nodes[node] = Node::Leaf {
                    header: old | header,
                    range: start..self.masks.len(),
                };
                if start == self.masks.len() {
                    Change::Empty
                } else {
                    Change::Modified
                }
            }
            Node::Branch(mut children) => {
                let mut changed = false;
                for child in &mut children {
                    if *child != 0 {
                        match self.remove(*child as usize, removed) {
                            Change::Same => continue,
                            Change::Empty => *child = 0,
                            Change::Modified => {}
                        }
                        changed = true;
                    }
                }
                if !changed {
                    return Change::Same;
                }
                if children == [0; 4] {
                    return Change::Empty;
                }
                self.nodes[node] = self.merge(children).unwrap_or(Node::Branch(children));
                Change::Modified
            }
        }
    }

    /// Join four leaves with equal entries. The first quarter alone settles
    /// which squares of the joined leaf count as homogeneous.
    fn merge(&mut self, children: [u32; 4]) -> Option<Node> {
        if children.contains(&0) {
            return None;
        }
        let first = &self.nodes[children[0] as usize];
        let Node::Leaf { range, .. } = first.clone() else {
            return None;
        };
        for i in children {
            let Node::Leaf {
                header,
                range: other,
            } = &self.nodes[i as usize]
            else {
                return None;
            };
            if header & 0xffff00 != 0xffff00
                || self.masks[range.clone()] != self.masks[other.clone()]
            {
                return None;
            }
        }
        let start = self.masks.len();
        let mut header = HOMOGENEOUS;
        for index in range {
            let LevelMaskRef { level_index, mask } = self.masks[index];
            let quarter = halved(mask);
            header &= homogeneous(quarter);
            self.masks.push(LevelMaskRef {
                level_index,
                mask: quarter * 0x0000_0011_0000_0011,
            });
        }
        Some(Node::Leaf {
            header,
            range: start..self.masks.len(),
        })
    }
}
