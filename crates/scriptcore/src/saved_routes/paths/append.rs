//! Join the current legs without replacing either route's other paths.
use super::{RoutingPath, SavedRoute};
use crate::{
    route_plan::RouteEnd,
    route_search::planner::path::{segments, PathNode},
};
use std::sync::Arc;

pub(crate) struct Continuation {
    path: RoutingPath,
    start: usize,
    end: Option<RouteEnd>,
}

fn end(node: &PathNode) -> [f32; 4] {
    std::array::from_fn(|i| node.point[i] + node.direction[i] * node.length)
}

fn same(a: [f32; 4], b: [f32; 4]) -> bool {
    let [x, y, z, _] = std::array::from_fn(|i| a[i] - b[i]);
    z * z + y * y + x * x <= f32::EPSILON
}

/// The first retained edge keeps its old tip. Discard duplicate starts
/// and tips before deciding whether the two paths need a connecting edge.
fn connect(previous: &PathNode, next: &mut PathNode) -> bool {
    let join = end(previous);
    let tip = end(next);
    if next.length == 0. || same(join, tip) || same(previous.point, next.point) {
        return false;
    }
    if same(join, next.point) {
        return true;
    }
    let delta = std::array::from_fn(|i| tip[i] - join[i]);
    let [x, y, z, _] = delta;
    let length = (z * z + y * y + x * x).sqrt();
    if length <= f32::EPSILON {
        return false;
    }
    next.point = join;
    next.direction = segments::normalize(delta).0;
    next.length = length;
    true
}

fn extend(path: &mut RoutingPath, source: &Continuation, preserve: bool) -> u32 {
    let last = path.nodes.last().map_or(u32::MAX, |node| node.segment);
    let incoming = &source.path;
    if incoming.nodes.is_empty() {
        return last;
    }
    let first = last.wrapping_add(1);
    let mut base = 0;
    let mut joining = path.nodes.last().copied();
    path.nodes.reserve(incoming.nodes.len() - source.start);
    for mut node in incoming.nodes[source.start..].iter().copied() {
        if let Some(previous) = joining {
            base = node.segment;
            if !connect(&previous, &mut node) {
                continue;
            }
            joining = None;
        }
        node.segment = if preserve {
            first.wrapping_add(node.segment.wrapping_sub(base))
        } else {
            first
        };
        path.nodes.push(node);
    }
    for mut point in incoming
        .interests
        .iter()
        .copied()
        .filter(|p| p.segment >= base)
    {
        point.segment = if preserve {
            first.wrapping_add(point.segment)
        } else {
            first
        };
        path.interests.push(point);
    }
    path.finalize();
    path.mark_end_groups();
    path.interests.sort_by_key(|point| point.segment);
    if !incoming.rotation.iter().all(|v| v.abs() <= 1. / 65536.) {
        path.rotation = incoming.rotation;
    }
    first
}

impl SavedRoute {
    pub(crate) fn continuation(&mut self, join: Option<[f32; 3]>) -> Option<Continuation> {
        let index = self.plan.current_index()?;
        let paths = Arc::clone(&self.plan.subpaths);
        let path = &paths[index];
        let start = if let Some(position) = join.filter(|_| !path.nodes.is_empty()) {
            self.path_progress_mut(&paths, index)?
                .cursor
                .projection(path, position)?
                .0
        } else {
            0
        };
        Some(Continuation {
            path: path.clone(),
            start,
            end: self.plan.end,
        })
    }

    pub(crate) fn append_path(
        &mut self,
        source: &Continuation,
        preserve: bool,
        position: Option<[f32; 3]>,
    ) -> bool {
        let plan = &mut self.plan;
        let Some(index) = plan.current_index() else {
            return false;
        };
        let path = &mut Arc::make_mut(&mut plan.subpaths)[index];
        let group = extend(path, source, preserve);
        if !source.path.nodes.is_empty() {
            if let Some(p) = plan.progress.get_mut(index) {
                *p = Default::default();
            }
        }
        if group == 0 {
            return false;
        }
        plan.end = source.end;
        let total = super::route_length(&plan.subpaths);
        self.route.routing_words[1] = total.to_bits();
        if let Some(pos) = position {
            let paths = Arc::clone(&plan.subpaths);
            let projected = self
                .path_progress_mut(&paths, index)
                .and_then(|p| p.cursor.projection(&paths[index], pos));
            self.route.routing_words[2] =
                (total - projected.map_or(0., |(_, along)| along)).to_bits();
        }
        true
    }
}
