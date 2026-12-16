//! Commands on segment numbers and on the nodes that delimit them.
use super::{group_start, RoutingPath, SavedRoute};
use crate::route_search::planner::path::{segments, PathNode};
use std::sync::Arc;

pub(crate) enum Edit {
    Split(u32),
    Append([f32; 3]),
    Merge(u32, u32),
    Truncate(u32),
    Tessellate(f32),
}

impl SavedRoute {
    pub(crate) fn edit_segment(&mut self, edit: Edit) -> u32 {
        let plan = &mut self.plan;
        let Some(index) = plan.current_index() else {
            return 0;
        };
        if let Some(progress) = plan.progress.get_mut(index) {
            *progress = Default::default();
        }
        let path = &mut Arc::make_mut(&mut plan.subpaths)[index];
        match edit {
            Edit::Split(i) => {
                let i = i as usize;
                if i == 0 || i >= path.nodes.len() {
                    return 0;
                }
                if path.starts_group(i) {
                    path.nodes[i].segment
                } else {
                    path.split_group(i)
                }
            }
            Edit::Append(point) => append(path, point),
            Edit::Merge(first, last) => {
                for node in &mut path.nodes {
                    if node.segment > last {
                        node.segment = node.segment.wrapping_sub(last.wrapping_sub(first));
                    } else if node.segment >= first {
                        node.segment = first;
                    }
                }
                path.interests.sort_by_key(|point| point.segment);
                0
            }
            Edit::Truncate(group) => {
                let cut = group_start(path, group);
                path.nodes.truncate(cut);
                path.finalize();
                path.interests.retain(|point| point.segment < group);
                0
            }
            Edit::Tessellate(limit) => {
                tessellate(path, limit);
                0
            }
        }
    }
}

/// Preserve the unrounded length separately from the refined reciprocal
/// used for the direction. A coincident end produces no segment.
fn append(path: &mut RoutingPath, [x, y, z]: [f32; 3]) -> u32 {
    let Some(last) = path.nodes.last() else {
        return 0;
    };
    let point = std::array::from_fn(|i| last.point[i] + last.direction[i] * last.length);
    let end = [x, y, z, x];
    let delta = std::array::from_fn(|i| end[i] - point[i]);
    let [dx, dy, dz, _] = delta;
    let length = (dz * dz + dy * dy + dx * dx).sqrt();
    if length <= 0. || length.is_nan() {
        return 0;
    }
    let segment = last.segment.wrapping_add(1);
    path.nodes.push(PathNode {
        point,
        direction: segments::normalize(delta).0,
        length,
        start_distance: path.length,
        segment,
        flags: 8,
    });
    path.finalize();
    path.mark_end_groups();
    path.interests.sort_by_key(|point| point.segment);
    segment
}

/// Split only at existing vertices. A long edge remains a single edge.
/// The first edge of each original group starts a fresh length counter.
fn tessellate(path: &mut RoutingPath, limit: f32) {
    let mut offset = 0u32;
    let mut group = 0u32;
    let mut accumulated = 0.;
    for (index, node) in path.nodes.iter_mut().enumerate() {
        node.segment = node.segment.wrapping_add(offset);
        if node.segment > group {
            accumulated = node.length;
            group = group.wrapping_add(1);
            continue;
        }
        accumulated += node.length;
        if index > 0 && accumulated >= limit {
            node.segment = node.segment.wrapping_add(1);
            for point in &mut path.interests {
                if point.segment > group {
                    point.segment = point.segment.wrapping_add(1);
                }
            }
            offset = offset.wrapping_add(1);
            group = group.wrapping_add(1);
            accumulated = node.length;
        }
    }
    path.mark_end_groups();
    path.interests.sort_by_key(|point| point.segment);
}
