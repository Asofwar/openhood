//! Subpaths the planner produces (`RoutingPathImp`, vtable `0x10214D8`) and
//! the route length of `0x750260`.
//!
//! Only the parts the replan frame reads are modelled: the node vector
//! `+0x98`/`+0x9C` (48-byte nodes), the length `+0x8C` (vslot `0x12C`,
//! `0x641360`), the status `+0x94` (vslot `0x20`, `0x60EE40`) and the
//! segment of each interest point (`+0x58` of the records in the list
//! `+0x170`). The following state that `0x81EEB0` resets (`+0xE0`, `+0x104`,
//! `+0x108`, `+0x120`, `+0x130`, `+0x140`, `+0x144`, `+0x160`) belongs to route
//! following, which OpenHood never starts.

/// A 48-byte path node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PathNode {
    /// `+0x00`: segment start.
    pub(crate) point: [f32; 4],
    /// `+0x10`: unit direction of the segment.
    pub(crate) direction: [f32; 4],
    /// `+0x20`: segment length; the end is `point + direction·length`.
    pub(crate) length: f32,
    /// `+0x24`: distance from the path start, written by [`RoutingPath::finalize`].
    pub(crate) start_distance: f32,
    /// `+0x28`: segment group, renumbered by [`RoutingPath::finalize`].
    pub(crate) segment: u32,
}

/// A 0x28-byte record of the obstacle vector `+0xD0` (vslot `0x164`,
/// `0x81D990`; filled from the obstacle object of `0x661B50` by `0x64E570`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PathObstacle {
    /// `+0x00`: internal blocker kind of the planner.
    pub(crate) kind: u32,
    /// `+0x08`: the blocking object; `0x752620` skips the follower.
    pub(crate) object: u64,
    /// `+0x10`: a second id that `0x752620` does not read.
    pub(crate) other: u64,
    /// `+0x18`, `+0x1C`: world X and Z.
    pub(crate) x: f32,
    pub(crate) z: f32,
    /// `+0x20`
    pub(crate) level: i32,
}

/// One subpath of the route list `+0xE0`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RoutingPath {
    pub(crate) nodes: Vec<PathNode>,
    /// `+0xD0`: obstacles of a failed plan.
    pub(crate) obstacles: Vec<PathObstacle>,
    /// `+0x58` of each interest point, in list order.
    pub(crate) interest_segments: Vec<u32>,
    /// `+0x8C`
    pub(crate) length: f32,
    /// `+0x94`: planner status of the subpath.
    pub(crate) status: u32,
}

impl RoutingPath {
    /// `0x81EEB0` (vslot `0x44`): number the segment groups `0, 1, ...` in
    /// node order, accumulate the start distances and store the length.
    ///
    /// A node starts a new group when its group differs from the new number
    /// of the previous node (the first node compares with 0); interest points
    /// of a renumbered group follow it.
    pub(crate) fn finalize(&mut self) {
        let mut total = 0.0f32;
        let mut previous = 0u32;
        let mut number = 0u32;
        for index in 0..self.nodes.len() {
            let old = self.nodes[index].segment;
            if old != previous {
                if index > 0 {
                    number = number.wrapping_add(1);
                }
                if old != number {
                    for segment in &mut self.interest_segments {
                        if *segment == old {
                            *segment = number;
                        }
                    }
                }
            }
            let node = &mut self.nodes[index];
            node.start_distance = total;
            node.segment = number;
            total += node.length;
            previous = number;
        }
        self.length = total;
    }
}

impl RoutingPath {
    /// World points of the subpath: the start of every node and the end of
    /// the last one.
    pub(crate) fn points(&self) -> Vec<[f32; 3]> {
        let mut points: Vec<[f32; 3]> = self
            .nodes
            .iter()
            .map(|node| [node.point[0], node.point[1], node.point[2]])
            .collect();
        if let Some(last) = self.nodes.last() {
            points.push(std::array::from_fn(|axis| {
                last.direction[axis] * last.length + last.point[axis]
            }));
        }
        points
    }
}

/// `0x74FEF0`: the route length `+0xA4`, the sum of the subpath lengths
/// (vslot `0x12C`) in list order, each step rounded to `f32`.
pub(crate) fn route_length(subpaths: &[RoutingPath]) -> f32 {
    subpaths.iter().fold(0.0f32, |sum, path| path.length + sum)
}

/// `0x82C6E0` result: true when the first subpath exists and its status is
/// below 3.
pub(crate) fn planned(subpaths: &[RoutingPath]) -> bool {
    subpaths.first().is_some_and(|path| path.status < 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(length: f32, segment: u32) -> PathNode {
        PathNode {
            length,
            segment,
            ..PathNode::default()
        }
    }

    #[test]
    fn finalize_numbers_groups_and_accumulates() {
        let mut path = RoutingPath {
            nodes: vec![
                node(1.5, 0),
                node(2.0, 0),
                node(0.25, 7),
                node(1.0, 7),
                node(3.0, 2),
            ],
            interest_segments: vec![7, 2, 9],
            ..RoutingPath::default()
        };
        path.finalize();
        let segments: Vec<u32> = path.nodes.iter().map(|n| n.segment).collect();
        // Node 3 compares its old 7 with the new 1 of node 2 and opens group
        // 2; node 4 (old 2) then matches and stays in it.
        assert_eq!(segments, [0, 0, 1, 2, 2]);
        let starts: Vec<f32> = path.nodes.iter().map(|n| n.start_distance).collect();
        assert_eq!(starts, [0.0, 1.5, 3.5, 3.75, 4.75]);
        assert_eq!(path.length, 7.75);
        // Group 7 became 1 at node 2; nothing else was renamed.
        assert_eq!(path.interest_segments, [1, 2, 9]);
    }

    #[test]
    fn a_first_node_outside_group_zero_keeps_number_zero() {
        let mut path = RoutingPath {
            nodes: vec![node(1.0, 4), node(1.0, 4), node(1.0, 0)],
            interest_segments: vec![4, 0],
            ..RoutingPath::default()
        };
        path.finalize();
        let segments: Vec<u32> = path.nodes.iter().map(|n| n.segment).collect();
        // Node 0 renames 4 -> 0; node 1 compares its old 4 with the new 0 of
        // node 0 and opens group 1; node 2 (old 0) differs from 1 and opens
        // group 2, renaming every 0 — including the former 4 — to 2.
        assert_eq!(segments, [0, 1, 2]);
        assert_eq!(path.interest_segments, [2, 2]);
    }

    #[test]
    fn route_length_sums_in_order_and_plan_reads_the_first_status() {
        let paths = [
            RoutingPath {
                length: 1.0e8,
                status: 2,
                ..RoutingPath::default()
            },
            RoutingPath {
                length: 3.0,
                status: 5,
                ..RoutingPath::default()
            },
        ];
        // 3 + 1e8 rounds back to 1e8 in f32.
        assert_eq!(route_length(&paths), 1.0e8);
        assert!(planned(&paths));
        assert!(!planned(&paths[1..]));
        assert!(!planned(&[]));
    }
}
