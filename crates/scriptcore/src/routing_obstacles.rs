//! Obstacle outlines of the world routing tiles.
//!
//! A vertex whose usage has kind 14 in its low five bits starts an outline
//! in its tile. The outline follows each vertex's first link until it comes
//! back to the start, and closes from the last vertex to the first. Points
//! within 0.001337 m of an outline's edge count as inside it.

#![cfg_attr(not(native_stubs), allow(dead_code))]

// The independent graph walker now serves as a reference for the world
// blocker geometry. Live queries use the planner's mounted register.
#[cfg(test)]
mod reference {
    use super::outline_holds;
    use oh_formats::world_routing::Graph;

    /// Tile side in metres.
    const TILE_SIZE: f32 = 32.;
    /// Quantization of a vertex position inside its tile.
    const VERTEX_STEP: f32 = 0.125;
    /// Vertex kind that starts an obstacle outline.
    const OBSTACLE_KIND: u16 = 0x0E;
    /// Distance from an outline's edge that still counts as inside.
    pub(super) const EDGE_TOLERANCE: f32 = 0.001_337;
    /// Longest outline accepted before the data counts as malformed.
    const MAX_OUTLINE: usize = 4096;

    /// Obstacle outlines by tile, built from the routing graph.
    pub(crate) struct Obstacles<'a> {
        graph: &'a Graph,
        origin: [f32; 2],
        /// First node of each tile in the graph's tile order, and the end.
        starts: Vec<usize>,
    }

    impl<'a> Obstacles<'a> {
        /// `origin` is the world's minimum X and Z, where tile (0, 0) starts.
        pub(crate) fn new(graph: &'a Graph, origin: [f32; 2]) -> Option<Self> {
            let [columns, rows] = graph.dimensions.map(|value| value as usize);
            let tiles = columns.checked_mul(rows)?;
            let mut starts = Vec::with_capacity(tiles + 1);
            let mut node = 0;
            for tile in 0..tiles {
                starts.push(node);
                while graph
                    .nodes
                    .get(node)
                    .is_some_and(|vertex| tile_index(vertex.tile, columns) == Some(tile))
                {
                    node += 1;
                }
            }
            starts.push(node);
            (node == graph.nodes.len()).then_some(Self {
                graph,
                origin,
                starts,
            })
        }

        fn vertex(&self, node: usize) -> [f32; 2] {
            let vertex = &self.graph.nodes[node];
            [0, 1].map(|axis| {
                self.origin[axis]
                    + TILE_SIZE * vertex.tile[axis] as f32
                    + VERTEX_STEP * f32::from(vertex.point[axis])
            })
        }

        /// The outlines of one tile in vertex order; `None` when an outline
        /// does not close.
        pub(crate) fn tile(&self, tile: usize) -> Option<Vec<Vec<[f32; 2]>>> {
            let (first, end) = (*self.starts.get(tile)?, *self.starts.get(tile + 1)?);
            let mut outlines = Vec::new();
            let mut node = first;
            while node < end {
                if self.graph.nodes[node].usage & 0x1F != OBSTACLE_KIND {
                    node += 1;
                    continue;
                }
                let start_tile = self.graph.nodes[node].tile;
                let mut outline = vec![self.vertex(node)];
                let mut same_tile = 0;
                let mut current = node;
                loop {
                    let next = self.graph.nodes[current].edges.first()?.target;
                    if next == node {
                        break;
                    }
                    if outline.len() >= MAX_OUTLINE {
                        return None;
                    }
                    if self.graph.nodes[next].tile == start_tile {
                        same_tile += 1;
                    }
                    outline.push(self.vertex(next));
                    current = next;
                }
                outlines.push(outline);
                // Vertices of the same tile are taken as used by this outline.
                node += 1 + same_tile;
            }
            Some(outlines)
        }

        /// Whether an obstacle of the point's tile or of its neighbours along X
        /// holds the point; `None` when an outline is malformed.
        pub(crate) fn blocks(&self, [x, z]: [f32; 2]) -> Option<bool> {
            let [columns, rows] = self.graph.dimensions.map(i64::from);
            let column = ((x - self.origin[0]) / TILE_SIZE).trunc() as i64;
            let row = ((z - self.origin[1]) / TILE_SIZE).trunc() as i64;
            let index = column + row * columns;
            for tile in [index, index - 1, index + 1] {
                if tile < 0 || tile >= columns * rows {
                    continue;
                }
                for outline in self.tile(tile as usize)? {
                    if outline_holds(&outline, [x, z]) {
                        return Some(true);
                    }
                }
            }
            Some(false)
        }
    }

    fn tile_index([column, row]: [u32; 2], columns: usize) -> Option<usize> {
        (row as usize)
            .checked_mul(columns)?
            .checked_add(column as usize)
    }
}

/// Odd number of crossings to the right, edges taken half-open in Z.
pub(crate) fn outline_contains(outline: &[[f32; 2]], [x, z]: [f32; 2]) -> bool {
    let Some(&last) = outline.last() else {
        return false;
    };
    let mut inside = false;
    let mut a = last;
    for &b in outline {
        if (a[1] <= z && z < b[1]) || (b[1] <= z && z < a[1]) {
            let cross = (z - b[1]) * (a[0] - b[0]) / (a[1] - b[1]) + b[0];
            if cross > x {
                inside = !inside;
            }
        }
        a = b;
    }
    inside
}

#[cfg(test)]
/// Whether the point is inside the outline or within tolerance of an edge.
pub(crate) fn outline_holds(outline: &[[f32; 2]], [x, z]: [f32; 2]) -> bool {
    outline_within_radius(outline, [x, z], reference::EDGE_TOLERANCE)
}

/// The radius includes the circle boundary and both ends of every edge.
pub(crate) fn outline_within_radius(outline: &[[f32; 2]], [x, z]: [f32; 2], radius: f32) -> bool {
    if outline_contains(outline, [x, z]) {
        return true;
    }
    let Some(&last) = outline.last() else {
        return false;
    };
    let mut a = last;
    for &b in outline {
        let edge = [b[0] - a[0], b[1] - a[1]];
        let d = (x - a[0]) * edge[0] + (z - a[1]) * edge[1];
        let length = edge[0] * edge[0] + edge[1] * edge[1];
        let near = if d <= 0. {
            a
        } else if d > length {
            b
        } else {
            let k = d / length;
            [a[0] + k * edge[0], a[1] + k * edge[1]]
        };
        let offset = [x - near[0], z - near[1]];
        if offset[0] * offset[0] + offset[1] * offset[1] <= radius * radius {
            return true;
        }
        a = b;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::reference::Obstacles;
    use super::*;
    use oh_formats::world_routing::{Edge, Graph, Node};

    fn node(tile: [u32; 2], point: [u8; 2], usage: u16, next: usize) -> Node {
        Node {
            tile,
            point,
            usage,
            edges: vec![Edge {
                target: next,
                kind: 0,
            }],
        }
    }

    #[test]
    fn outlines_hold_their_inside_and_their_edges() {
        let square = [[0., 0.], [4., 0.], [4., 4.], [0., 4.]];
        assert!(outline_holds(&square, [2., 2.]));
        assert!(!outline_holds(&square, [5., 2.]));
        assert!(outline_holds(&square, [4.001, 2.]));
        assert!(!outline_holds(&square, [4.002, 2.]));
        assert!(outline_holds(&square, [0., 0.]));
        assert!(!outline_holds(&[], [0., 0.]));
    }

    #[test]
    fn obstacle_vertices_chain_into_outlines_per_tile() {
        // Tile (1, 0) of a 2 by 1 grid holds a triangle from node 1 and a
        // plain vertex; node 4 in tile (0, 0) is skipped as a path vertex.
        let graph = Graph {
            dimensions: [2, 1],
            nodes: vec![
                node([0, 0], [0, 0], 0x03, 0),
                node([1, 0], [8, 8], 0x0E, 2),
                node([1, 0], [80, 8], 0x0E, 3),
                node([1, 0], [8, 80], 0x0E, 1),
                node([1, 0], [0, 0], 0x0105, 4),
            ],
        };
        let obstacles = Obstacles::new(&graph, [100., 200.]).unwrap();
        let outlines = obstacles.tile(1).unwrap();
        assert_eq!(outlines.len(), 1);
        assert_eq!(outlines[0], [[133., 201.], [142., 201.], [133., 210.]]);
        assert!(obstacles.tile(0).unwrap().is_empty());
        assert_eq!(obstacles.blocks([135., 203.]), Some(true));
        // The neighbour along X is checked too.
        assert_eq!(obstacles.blocks([120., 203.]), Some(false));
        assert_eq!(obstacles.blocks([141., 209.]), Some(false));
    }
}
