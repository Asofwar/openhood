//! Geometry of a run of plan points. See docs/scriptcore/RoutePath.md.

use super::super::{job::SubPathRecord, RoutingJob};
use super::{PathNode, PathPlan, PlanNode, RoutingPath};
use crate::route_plan::Unsupported;

const SAME_POINT: f32 = 1.0 / 65536.0;

impl PlanNode {
    pub(super) fn vector(self) -> [f32; 4] {
        let [x, y, z] = self.position;
        [x, y, z, x]
    }

    fn same_position(self, other: Self) -> bool {
        self.position
            .into_iter()
            .zip(other.position)
            .all(|(a, b)| (a - b).abs() <= SAME_POINT)
    }
}

fn direction(from: PlanNode, to: PlanNode) -> ([f32; 4], f32) {
    let start = from.vector();
    let end = to.vector();
    normalize(std::array::from_fn(|i| end[i] - start[i]))
}

pub(crate) fn normalize(v: [f32; 4]) -> ([f32; 4], f32) {
    let [x, y, z, _] = v;
    let squared = z * z + y * y + x * x;
    if squared == 0.0 {
        return ([0.0; 4], 0.0);
    }
    // A unit fourth lane returns the precise scale used by all three axes.
    let [dx, dy, dz, inverse] = crate::route_search::radial::normalize([x, y, z, 1.]);
    ([dx, dy, dz, v[3] * inverse], squared * inverse)
}

fn tangent(plan: &[PlanNode], index: usize) -> ([f32; 4], f32) {
    let point = plan[index];
    for (skip, &next) in plan[index + 1..].iter().enumerate() {
        if !point.same_position(next) {
            let (dir, len) = direction(point, next);
            return (dir, if skip == 0 { len } else { 0.0 });
        }
    }
    for &prev in plan[..index].iter().rev() {
        if !point.same_position(prev) {
            return (direction(prev, point).0, 0.0);
        }
    }
    ([0.0, 0.0, 1.0, 0.0], 0.0)
}

/// The first index of the plan vector.
pub(crate) fn first_node<W>(_: &W, _: &PathPlan) -> usize {
    0
}

/// End of the unsplit vector, including the terminal point.
pub(crate) fn node_end<W>(_: &W, plan: &PathPlan) -> usize {
    plan.nodes.len()
}

/// Convert the horizontal forward vector to a rotation about Y. Near the
/// negative Z axis the Y component is the stable one to recover first.
pub(crate) fn orientation(direction: [f32; 4]) -> Option<[f32; 4]> {
    let horizontal = [direction[0], 0.0, direction[2], 0.0];
    let (forward, length) = normalize(horizontal);
    if length == 0.0 {
        return None;
    }
    let ([x, _, z, _], _) = normalize(forward);
    let up = x * x + z * z;
    let trace = (z + up) + z;
    let (y, w) = if trace > 0.0 {
        let root = (1.0 + trace).sqrt();
        ((x + x) * (0.5 / root), 0.5 * root)
    } else {
        let root = (1.0 + (up - (z + z))).sqrt();
        (0.5 * root, (x + x) * (0.5 / root))
    };
    Some([0.0, y, 0.0, w])
}

/// Materialize one half-open interval. Tangents may look outside it.
pub(crate) fn fill_subpath<W>(
    _: &W,
    _: &RoutingJob<'_>,
    plan: &PathPlan,
    previous: usize,
    record: &SubPathRecord,
    _: usize,
    path: &mut RoutingPath,
) -> Result<bool, Unsupported> {
    path.hash = record.hash;
    path.fields = record.fields;
    path.vector = record.vector;
    let run = plan.nodes.get(previous..record.end).ok_or(Unsupported)?;
    if run.is_empty() {
        return Ok(false);
    }
    path.nodes.reserve(run.len());
    let mut distance = 0.0;
    for (offset, &point) in run.iter().enumerate() {
        let index = previous + offset;
        let last = index + 1 == record.end;
        let (direction, length) = if last {
            let (direction, length) = tangent(&plan.nodes, index);
            if let Some(rotation) = orientation(direction) {
                path.rotation = rotation;
            }
            (direction, if record.keep_value { length } else { 0.0 })
        } else if point.same_position(run[offset + 1]) {
            (tangent(&plan.nodes, index + 1).0, 0.0)
        } else {
            direction(point, run[offset + 1])
        };
        path.nodes.push(PathNode {
            point: point.vector(),
            direction,
            length,
            start_distance: distance,
            segment: 0,
            flags: u32::from(point.flags & 3) << 4,
        });
        distance += length;
    }
    path.length = distance;
    Ok(true)
}

impl RoutingPath {
    /// Count whole edges backwards, starting immediately before the anchor.
    /// In particular the terminal node's own extension is never counted.
    pub(crate) fn node_before(&self, anchor: usize, distance: f32) -> usize {
        let mut total = 0.;
        for index in (1..anchor).rev() {
            total += self.nodes[index].length;
            if total >= distance {
                return index;
            }
        }
        0
    }

    pub(crate) fn starts_group(&self, index: usize) -> bool {
        index == 0 || self.nodes[index - 1].segment != self.nodes[index].segment
    }

    /// Start a new group at an interior node. The incoming edge stays with
    /// the original group, including any interest points bound to that group.
    pub(crate) fn split_group(&mut self, index: usize) -> u32 {
        debug_assert!(!self.starts_group(index));
        let group = self.nodes[index].segment;
        for node in &mut self.nodes[index..] {
            node.segment = node.segment.wrapping_add(1);
        }
        for point in &mut self.interests {
            if point.segment > group {
                point.segment = point.segment.wrapping_add(1);
            }
        }
        self.mark_end_groups();
        self.interests.sort_by_key(|point| point.segment);
        self.nodes[index].segment
    }

    pub(crate) fn mark_end_groups(&mut self) {
        let mut current = self.nodes.last().map(|node| node.segment);
        let mut flags = 8;
        for node in self.nodes.iter_mut().rev() {
            if current != Some(node.segment) {
                current = Some(node.segment);
                flags = if flags == 8 { 4 } else { 0 };
            }
            node.flags = (node.flags & !12) | flags;
        }
    }
}

/// Mark the final three metres of the last subpath and its preceding group.
pub(crate) fn close_route<W>(_: &W, path: &mut RoutingPath) -> Result<(), Unsupported> {
    if let Some(last) = path.nodes.len().checked_sub(1) {
        let index = path.node_before(last, 3.);
        if path.starts_group(index) {
            path.mark_end_groups();
        } else {
            path.split_group(index);
        }
    }
    Ok(())
}
