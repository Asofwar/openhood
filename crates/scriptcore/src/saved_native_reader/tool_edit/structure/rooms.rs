//! Rebuild connected floor sectors on the edited levels. A diagonal wall
//! crosses two radii of a tile and must not disconnect its other two radii.

use super::{bytes, ensure, lot, BTreeMap, BTreeSet, Context, Result, Workspace};

type Point = [i32; 2];
pub(in crate::saved_native_reader) type Edge = [Point; 2];

pub(super) fn ordered(a: Point, b: Point) -> Edge {
    if a < b {
        [a, b]
    } else {
        [b, a]
    }
}

pub(super) fn barriers(graph: &lot::Walls, level: i32) -> BTreeSet<Edge> {
    let mut blocked = BTreeSet::new();
    for edge in &graph.edges {
        let [a, b] = edge.vertices.map(|id| &graph.vertices[&id]);
        if a.floor != level || b.floor != level {
            continue;
        }
        let [a, b] = [a, b].map(|vertex| vertex.position.map(|x| (2. * x).round() as i32));
        if [a, b].into_iter().any(|p| {
            p.into_iter()
                .zip(graph.grid_size)
                .any(|(v, n)| v < 0 || v as u32 > n.saturating_mul(2))
        }) {
            continue;
        }
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        if dx != 0 && dz != 0 && dx.abs() != dz.abs() {
            continue;
        }
        let step = [dx.signum(), dz.signum()];
        let mut start = a;
        while start != b {
            let next = [start[0] + step[0], start[1] + step[1]];
            blocked.insert(ordered(start, next));
            start = next;
        }
    }
    blocked
}

struct Sectors {
    root: Vec<usize>,
}

impl Sectors {
    fn root(&mut self, mut n: usize) -> usize {
        while self.root[n] != n {
            self.root[n] = self.root[self.root[n]];
            n = self.root[n];
        }
        n
    }

    fn join(&mut self, lhs: usize, rhs: usize) {
        let (a, b) = (self.root(lhs), self.root(rhs));
        self.root[a.max(b)] = a.min(b);
    }
}

fn groups(size: [u32; 2], blocked: &BTreeSet<Edge>) -> Vec<usize> {
    let [width, depth] = size.map(|n| n as i32);
    let outside = width as usize * depth as usize * 4;
    let mut grid = Sectors {
        root: (0..=outside).collect(),
    };
    let offset = |x: i32, z: i32| 4 * (x as usize * depth as usize + z as usize);
    for x in 0..width {
        for z in 0..depth {
            let base = offset(x, z);
            let [i, j] = [x * 2, z * 2];
            let centre = [i + 1, j + 1];
            let corners = [[i, j], [i + 2, j], [i + 2, j + 2], [i, j + 2]];
            for (side, [dx, dz]) in [[0, -1], [1, 0], [0, 1], [-1, 0]].into_iter().enumerate() {
                let corner = corners[side];
                if !blocked.contains(&ordered(corner, centre)) {
                    grid.join(base + side, base + ((side + 3) % 4));
                }
                let middle = [centre[0] + dx, centre[1] + dz];
                if blocked.contains(&ordered(corner, middle))
                    || blocked.contains(&ordered(middle, corners[(side + 1) % 4]))
                {
                    continue;
                }
                let neighbor = if (0..width).contains(&(x + dx)) && (0..depth).contains(&(z + dz)) {
                    offset(x + dx, z + dz) + (side + 2) % 4
                } else {
                    outside
                };
                grid.join(base + side, neighbor);
            }
        }
    }
    let exterior = grid.root(outside);
    (0..outside)
        .map(|i| {
            let root = grid.root(i);
            if root == exterior {
                outside
            } else {
                root
            }
        })
        .collect()
}

fn relabel(
    data: &mut [u8],
    component: &[usize],
    occupied: &mut BTreeSet<u16>,
    changed: &mut BTreeSet<i32>,
) -> Result<()> {
    let mut overlaps = BTreeMap::<(usize, u16), usize>::new();
    let mut assigned = BTreeMap::from([(component.len(), 0u16)]);
    let mut taken = BTreeSet::new();
    for (pair, &root) in data.chunks_exact(2).zip(component) {
        let old = u16::from_le_bytes([pair[0], pair[1]]);
        if old != 0 && root != component.len() {
            *overlaps.entry((root, old)).or_default() += 1;
        }
    }
    let mut priority = overlaps.into_iter().collect::<Vec<_>>();
    priority.sort_by_key(|&(_, area)| std::cmp::Reverse(area));
    for ((root, room), _) in priority {
        if !assigned.contains_key(&root) && taken.insert(room) {
            assigned.insert(root, room);
        }
    }
    let mut free = 1..=i16::MAX as u16;
    for (pair, &root) in data.chunks_exact_mut(2).zip(component) {
        let old = u16::from_le_bytes([pair[0], pair[1]]);
        let next = if let Some(&id) = assigned.get(&root) {
            id
        } else {
            let id = free
                .find(|id| !occupied.contains(id))
                .context("room IDs exhausted")?;
            occupied.insert(id);
            assigned.insert(root, id);
            id
        };
        if next != old {
            changed.extend([i32::from(old), i32::from(next)]);
            pair.copy_from_slice(&next.to_le_bytes());
        }
    }
    Ok(())
}

fn classification(raw: &[u8], grid: &[u8]) -> Result<Vec<u8>> {
    let index = lot::room_grid::parse_index(raw)?;
    let mut counts = BTreeMap::<u16, usize>::new();
    for cell in grid[16..].chunks_exact(8) {
        let distinct = cell
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<BTreeSet<_>>();
        for id in distinct {
            *counts.entry(id).or_default() += 1;
        }
    }
    let mut exterior = index.exterior;
    exterior.retain(|id| *id == 0 || counts.contains_key(id));
    if !exterior.contains(&0) {
        exterior.insert(0, 0);
    }
    let large = counts
        .into_iter()
        .filter(|&(id, tiles)| id != 0 && tiles > 3)
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    let mut updated = raw[..2].to_vec();
    for ids in [exterior, large] {
        updated.extend(u32::try_from(ids.len())?.to_le_bytes());
        for id in ids {
            updated.extend(id.to_le_bytes());
        }
    }
    Ok(updated)
}

impl Workspace {
    pub(super) fn update_rooms(
        &mut self,
        definition: i32,
        graph: &mut lot::Walls,
        levels: &BTreeSet<i32>,
    ) -> Result<()> {
        let key = lot::rooms::definition_key(self.lot, definition);
        let Some(mut grid) = bytes(&self.package, key)? else {
            return Ok(());
        };
        let [width, depth, layers] = lot::rooms::parse(&grid)?.dimensions();
        ensure!([width, depth] == self.size, "room grid size");
        let mut occupied = grid[16..]
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<BTreeSet<_>>();
        let plane = 8 * width as usize * depth as usize;
        for &level in levels {
            let layer = self.layer(level)?;
            ensure!(layer < layers, "missing room level");
            let start = 16 + layer as usize * plane;
            let components = groups(self.size, &barriers(graph, level));
            relabel(
                &mut grid[start..start + plane],
                &components,
                &mut occupied,
                &mut self.rooms,
            )?;
        }
        let rooms = lot::rooms::parse(&grid)?;
        let mut labels = BTreeSet::from([0u32]);
        for edge in &mut graph.edges {
            let [a, b] = edge.vertices.map(|id| &graph.vertices[&id]);
            if a.floor == b.floor && levels.contains(&a.floor) {
                let [x, z] = a.position;
                let [dx, dz] = [b.position[0] - x, b.position[1] - z];
                let length = dx.hypot(dz);
                if length > 0. {
                    let layer = self.layer(a.floor)?;
                    edge.labels = [0.125, -0.125].map(|side| {
                        let p = [
                            x + dx * 0.5 - side * dz / length,
                            z + dz * 0.5 + side * dx / length,
                        ];
                        u32::from(rooms.room(p, layer).unwrap_or(0) as u16)
                    });
                }
            }
            labels.extend(edge.labels);
        }
        graph.labels = labels.into_iter().collect();
        if definition == 0 {
            let index = lot::rooms::classification_key(self.lot);
            if let Some(raw) = bytes(&self.package, index)? {
                self.streams.insert(index, classification(&raw, &grid)?);
            }
        }
        self.streams.insert(key, grid);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(blocked: &mut BTreeSet<Edge>, a: Point, b: Point) {
        let mid = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
        blocked.insert(ordered(a, mid));
        blocked.insert(ordered(mid, b));
    }

    #[test]
    fn closed_cell_can_split_into_two_rooms_with_a_diagonal() {
        let mut blocked = BTreeSet::new();
        let corners = [[0, 0], [2, 0], [2, 2], [0, 2]];
        for i in 0..4 {
            wall(&mut blocked, corners[i], corners[(i + 1) % 4]);
        }
        let g = groups([1, 1], &blocked);
        assert_eq!(g, [0; 4]);
        wall(&mut blocked, [0, 0], [2, 2]);
        let g = groups([1, 1], &blocked);
        assert_eq!(g[0], g[1]);
        assert_eq!(g[2], g[3]);
        assert_ne!(g[0], g[2]);
    }
}
