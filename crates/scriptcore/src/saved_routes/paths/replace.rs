//! Replace one segment with the relevant suffix of a second path.
use super::{group_start, segments as count, RoutingPath, SavedRoute};
use crate::{
    route_plan::RouteEnd,
    route_search::planner::path::{advance::Cursor, segments, PathNode},
};
use std::sync::Arc;

fn tip(node: &PathNode) -> [f32; 3] {
    std::array::from_fn(|i| node.point[i] + node.length * node.direction[i])
}

/// The splice turns the previous edge. Lengths are rebuilt separately
/// when the final endpoint has to move.
fn turn(last: &mut PathNode, at: [f32; 4]) {
    if tip(last)
        .iter()
        .zip(at)
        .all(|(a, b)| (*a - b).abs() <= 1. / 65536.)
    {
        return;
    }
    let delta: [f32; 4] = std::array::from_fn(|i| at[i] - last.point[i]);
    last.direction = if delta[..3].iter().all(|v| v.abs() <= f32::EPSILON) {
        delta
    } else {
        segments::normalize(delta).0
    };
}

fn replace(dst: &mut RoutingPath, group: u32, src: &RoutingPath, cursor: &mut Cursor) {
    if src.nodes.is_empty() {
        return;
    }
    if dst.nodes.last().map_or(true, |last| last.segment == group)
        && !src.rotation.iter().all(|v| v.abs() <= 1. / 65536.)
    {
        dst.rotation = src.rotation;
    }
    let first = group_start(dst, group);
    let after = first
        + dst.nodes[first..]
            .iter()
            .enumerate()
            .take_while(|(i, node)| *i == 0 || node.segment == group)
            .count();
    let flags = dst.nodes.get(first).map_or(0, |n| n.flags);
    let mut nodes = dst.nodes[..first].to_vec();
    let point = nodes
        .last()
        .map(tip)
        .or_else(|| src.start_point())
        .unwrap_or_default();
    let from = cursor.projection(src, point).map_or(0, |(i, _)| i);
    if let Some(node) = nodes.last_mut() {
        turn(node, src.nodes[from].point);
    }
    nodes.extend(src.nodes[from..].iter().map(|node| PathNode {
        segment: group,
        flags,
        ..*node
    }));
    let mut original = Cursor::default();
    let resume = src
        .end_point()
        .and_then(|end| original.projection(dst, end))
        .map_or(after, |(i, _)| after.max(i));
    if let (Some(last), Some(next)) = (nodes.last_mut(), dst.nodes.get(resume)) {
        turn(last, next.point);
    }
    nodes.extend_from_slice(&dst.nodes[resume..]);
    dst.nodes = nodes;
    dst.finalize();
    dst.interests.sort_by_key(|point| point.segment);
}

impl SavedRoute {
    pub(crate) fn replacement(
        &mut self,
        group: u32,
        mut path: RoutingPath,
    ) -> Option<(RoutingPath, Option<RouteEnd>)> {
        let index = self.plan.current_index()?;
        let paths = Arc::clone(&self.plan.subpaths);
        let cursor = &mut self.path_progress_mut(&paths, index)?.cursor;
        replace(&mut path, group, &paths[index], cursor);
        let groups = count(&path);
        let end = self.plan.end.filter(|_| groups == 0 || group == groups - 1);
        Some((path, end))
    }

    pub(crate) fn install_current(&mut self, path: RoutingPath) {
        if let Some(index) = self.plan.current_index() {
            Arc::make_mut(&mut self.plan.subpaths)[index] = path;
            if let Some(progress) = self.plan.progress.get_mut(index) {
                *progress = Default::default();
            }
        }
    }
}
