//! Number the directed regions of a decoded world graph.

use std::ops::Range;

use oh_formats::world_routing::Graph;

use crate::route_plan::Unsupported;

use super::super::path::Waypoint;

const UNVISITED: u8 = 0xFE;
const EXCLUDED: u8 = 0xFF;

/// Per-world tile ranges and connectivity labels, in decoded vertex order.
pub(crate) struct Components {
    starts: Vec<usize>,
    labels: Vec<u8>,
}

impl Components {
    /// The graph decoder has already verified tile order and edge targets.
    /// Build the labels before shore registration changes vertex usage.
    pub(crate) fn new(graph: &Graph) -> Self {
        let [columns, rows] = graph.dimensions.map(|n| n as usize);
        let mut starts = vec![0; columns * rows + 1];
        for node in &graph.nodes {
            let [x, z] = node.tile.map(|i| i as usize);
            starts[z * columns + x + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut labels = vec![UNVISITED; graph.nodes.len()];
        let mut stack = Vec::new();
        let mut label = 0;
        for (i, node) in graph.nodes.iter().enumerate() {
            if label == UNVISITED {
                break;
            }
            if labels[i] != UNVISITED {
                continue;
            }
            // Type 14 can be reached from an earlier seed but is never a seed.
            if node.usage & 0x1F == 14 {
                labels[i] = EXCLUDED;
                continue;
            }
            labels[i] = label;
            stack.push(i);
            while let Some(index) = stack.pop() {
                for edge in &graph.nodes[index].edges {
                    if labels[edge.target] == UNVISITED {
                        labels[edge.target] = label;
                        stack.push(edge.target);
                    }
                }
            }
            label += 1;
        }
        Self { starts, labels }
    }

    pub(crate) fn tile(&self, tile: u16) -> Result<Range<usize>, Unsupported> {
        let i = usize::from(tile);
        let end = self.starts.get(i + 1).ok_or(Unsupported)?;
        Ok(self.starts[i]..*end)
    }

    pub(crate) fn dense(&self, [tile, vertex]: Waypoint) -> Result<usize, Unsupported> {
        self.tile(tile)?.nth(usize::from(vertex)).ok_or(Unsupported)
    }

    pub(crate) fn key(&self, graph: &Graph, index: usize) -> Result<Waypoint, Unsupported> {
        let [x, z] = graph.nodes.get(index).ok_or(Unsupported)?.tile;
        let tile = u16::try_from(z * graph.dimensions[0] + x).map_err(|_| Unsupported)?;
        let range = self.tile(tile)?;
        if !range.contains(&index) {
            return Err(Unsupported);
        }
        let vertex = u16::try_from(index - range.start).map_err(|_| Unsupported)?;
        Ok([tile, vertex])
    }

    pub(crate) fn get(&self, key: Waypoint) -> Result<u8, Unsupported> {
        Ok(self.labels[self.dense(key)?])
    }
}

#[cfg(test)]
mod tests {
    use oh_formats::world_routing::{Edge, Node};

    use super::super::Components;
    use super::{Graph, Unsupported, EXCLUDED, UNVISITED};

    fn vertex(tile: u32, usage: u16, targets: &[usize]) -> Node {
        Node {
            tile: [tile % 2, tile / 2],
            point: [0; 2],
            usage,
            edges: targets
                .iter()
                .map(|&target| Edge { target, kind: 0xFF })
                .collect(),
        }
    }

    #[test]
    fn directed_components_include_reachable_exclusions_but_never_start_there() {
        let graph = Graph {
            dimensions: [2, 2],
            nodes: vec![
                vertex(0, 0x2E, &[1]),
                vertex(0, 1, &[2]),
                vertex(2, 14, &[0, 3]),
                vertex(2, 13, &[1]),
                vertex(3, 2, &[3]),
            ],
        };
        let regions = Components::new(&graph);
        assert_eq!(regions.get([0, 0]), Ok(EXCLUDED));
        assert_eq!(regions.get([0, 1]), Ok(0));
        assert_eq!(regions.tile(1), Ok(2..2));
        assert_eq!(regions.get([2, 0]), Ok(0));
        assert_eq!(regions.get([2, 1]), Ok(0));
        assert_eq!(regions.get([3, 0]), Ok(1));
        assert_eq!(regions.key(&graph, 3), Ok([2, 1]));
        assert_eq!(regions.dense([2, 1]), Ok(3));
        assert_eq!(regions.dense([0, 2]), Err(Unsupported));
        assert_eq!(regions.dense([1, 0]), Err(Unsupported));
        assert_eq!(regions.dense([4, 0]), Err(Unsupported));
        assert_eq!(regions.key(&graph, 5), Err(Unsupported));
    }

    #[test]
    fn reserved_labels_cannot_be_used_as_region_numbers() {
        let graph = Graph {
            dimensions: [1, 1],
            nodes: (0..256).map(|_| vertex(0, 0, &[])).collect(),
        };
        let regions = Components::new(&graph);
        assert_eq!(regions.get([0, 253]), Ok(253));
        assert_eq!(regions.get([0, 254]), Ok(UNVISITED));
        assert_eq!(regions.get([0, 255]), Ok(UNVISITED));
    }
}
