//! Queries of the assembled route and of segment groups on the current path.

use super::SavedRoute;
use crate::{
    route_plan::Unsupported,
    route_search::planner::path::{advance::Pose, route_length, RoutingPath},
};
use oh_world::native_objects::rotate_vector;

mod append;
mod edits;
mod replace;
pub(crate) use edits::Edit;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(crate) enum Vector {
    PathStart,
    PathEnd,
    PathStartDirection,
    PathEndDirection,
    SegmentStart,
    SegmentEnd,
    SegmentStartDirection,
    SegmentEndDirection,
}

impl Vector {
    /// Missing path queries write a zero vector. Segment queries instead
    /// return false without modifying the caller's output.
    pub(crate) fn clears_missing(self) -> bool {
        matches!(
            self,
            Self::PathStart | Self::PathEnd | Self::PathStartDirection | Self::PathEndDirection
        )
    }
}

fn xyz([x, y, z, _]: [f32; 4]) -> [f32; 3] {
    [x, y, z]
}

fn segments(path: &RoutingPath) -> u32 {
    if path.nodes.is_empty() {
        return 0;
    }
    1 + path
        .nodes
        .windows(2)
        .filter(|pair| pair[0].segment != pair[1].segment)
        .count() as u32
}

fn group_start(path: &RoutingPath, group: u32) -> usize {
    path.nodes
        .iter()
        .position(|n| n.segment == group)
        .unwrap_or(0)
}

impl SavedRoute {
    fn current_path(&self) -> Option<&RoutingPath> {
        self.plan.subpaths.get(self.plan.current_index()?)
    }

    pub(crate) fn route_length(&self) -> f32 {
        route_length(&self.plan.subpaths)
    }

    pub(crate) fn path_length(&self, index: u32) -> f32 {
        self.plan
            .subpaths
            .get(index as usize)
            .map_or(0., |p| p.length)
    }

    /// PathData stores a type, an aligned 64-bit owner, and the portal
    /// position. Its padding is excluded from both the object and the vector.
    pub(crate) fn path_data(&self, index: u32) -> [u8; 32] {
        let mut data = [0; 32];
        if let Some(path) = self.plan.subpaths.get(index as usize) {
            data[0..4].copy_from_slice(&path.hash.to_le_bytes());
            data[8..12].copy_from_slice(&path.fields[0].to_le_bytes());
            data[12..16].copy_from_slice(&path.fields[1].to_le_bytes());
            for (out, v) in data[16..28].chunks_exact_mut(4).zip(path.vector) {
                out.copy_from_slice(&v.to_le_bytes());
            }
        }
        data
    }

    pub(crate) fn set_profile(&mut self, profile: u32) -> std::sync::Arc<[RoutingPath]> {
        self.plan.path_type = profile;
        std::sync::Arc::clone(&self.plan.subpaths)
    }

    pub(crate) fn set_profile_obstacles(&mut self, owners: Vec<Vec<u64>>) {
        for (path, refreshed) in std::sync::Arc::make_mut(&mut self.plan.subpaths)
            .iter_mut()
            .zip(owners)
        {
            path.profile_obstacles = refreshed;
        }
    }

    pub(crate) fn set_path_data(&mut self, hash: u32, owner: [u32; 2], [x, y, z]: [f32; 3]) {
        for path in std::sync::Arc::make_mut(&mut self.plan.subpaths) {
            path.hash = hash;
            path.fields = owner;
            path.vector = [x, y, z, x];
        }
    }

    pub(crate) fn set_path_end_orientation(&mut self, index: u32, rotation: [f32; 4]) {
        let i = index as usize;
        if i < self.plan.subpaths.len() {
            std::sync::Arc::make_mut(&mut self.plan.subpaths)[i].rotation = rotation;
        }
    }

    pub(crate) fn interest_count(&self) -> u32 {
        self.current_path()
            .map_or(0, |path| path.interests.len() as u32)
    }

    /// RouteInterestPoint uses three packed XYZ vectors. No SIMD padding
    /// separates them, and the object GUID begins at byte 40.
    pub(crate) fn interest_point(&self, index: u32) -> [u8; 64] {
        let mut bytes = [0; 64];
        let Some(point) = self
            .current_path()
            .and_then(|path| path.interests.get(index as usize))
        else {
            return bytes;
        };
        bytes[..4].copy_from_slice(&point.kind.to_le_bytes());
        for (out, xyz) in
            bytes[4..40]
                .chunks_exact_mut(12)
                .zip([point.location, point.source, point.direction])
        {
            out.copy_from_slice(&crate::native::write_vector3(xyz));
        }
        bytes[40..48].copy_from_slice(&point.object.to_le_bytes());
        bytes[48..52].copy_from_slice(&point.data[0].to_le_bytes());
        bytes[52..56].copy_from_slice(&point.data[1].to_le_bytes());
        bytes[56..60].copy_from_slice(&point.segment.to_le_bytes());
        bytes[60..].copy_from_slice(&point.distance.to_le_bytes());
        bytes
    }

    pub(crate) fn num_segments(&self) -> u32 {
        self.current_path().map_or(0, segments)
    }

    pub(crate) fn num_nodes(&self) -> u32 {
        self.current_path().map_or(0, |p| p.nodes.len() as u32)
    }

    pub(crate) fn distance_between(&self, start: u32, end: u32) -> f32 {
        let Some(path) = self.current_path() else {
            return 0.;
        };
        let range = group_start(path, start)..group_start(path, end);
        path.nodes
            .get(range)
            .unwrap_or_default()
            .iter()
            .fold(0., |total, node| node.length + total)
    }

    /// The route query caps the request at the length of the entire list.
    /// A cyclic walk starts at the explicit cursor and follows the back edge.
    fn sample_target(&self, distance: f32, whole: bool) -> Option<(usize, f32)> {
        let mut index = self.plan.current_index()?;
        if !whole {
            return Some((index, distance));
        }
        let mut remaining = distance.min(self.route_length());
        let paths = &self.plan.subpaths;
        // Bound cycles that contain only zero-length transitions.
        let limit = if self.is_loop() { 100_000 } else { paths.len() };
        for _ in 0..limit {
            let path = paths.get(index)?;
            let next = remaining - path.length;
            if remaining < path.length || next.abs() <= 1. / 65536. {
                return Some((index, remaining));
            }
            remaining = next;
            index += 1;
            if index == paths.len() {
                index = self.plan.loop_start?;
            }
        }
        None
    }

    pub(crate) fn sample_at(
        &mut self,
        distance: f32,
        whole: bool,
    ) -> Result<Option<Pose>, Unsupported> {
        let Some((index, local)) = self.sample_target(distance, whole) else {
            return Ok(None);
        };
        let plan = &mut self.plan;
        if plan.progress.len() <= index {
            plan.progress.resize(index + 1, Default::default());
        }
        plan.progress[index]
            .cursor
            .pose_at(&plan.subpaths[index], local)
            .map(Some)
    }

    /// Walking back from the route end always uses the stored order, even
    /// when the controller is following a different leg of a loop.
    pub(crate) fn create_segment_before_route_end(&mut self, distance: f32) {
        let mut consumed = 0.;
        for index in (0..self.plan.subpaths.len()).rev() {
            let remaining = distance - consumed;
            let length = self.plan.subpaths[index].length;
            if length >= remaining {
                self.segment_before_on(index, None, remaining, true);
                return;
            }
            consumed += length;
        }
    }

    pub(crate) fn segment_before(
        &mut self,
        begin: Option<u32>,
        distance: f32,
        create: bool,
    ) -> u32 {
        let Some(index) = self.plan.current_index() else {
            return 0;
        };
        self.segment_before_on(index, begin, distance, create)
    }

    fn segment_before_on(
        &mut self,
        index: usize,
        begin: Option<u32>,
        distance: f32,
        create: bool,
    ) -> u32 {
        let path = &self.plan.subpaths[index];
        let Some(last) = path.nodes.len().checked_sub(1) else {
            return if begin.is_some() { u32::MAX } else { 0 };
        };
        let anchor = begin.map_or(last, |group| group_start(path, group));
        let at = path.node_before(anchor, distance);
        if create {
            if let Some(progress) = self.plan.progress.get_mut(index) {
                progress.cursor = Default::default();
            }
        }
        if !create || path.starts_group(at) {
            return path.nodes[at].segment;
        }
        std::sync::Arc::make_mut(&mut self.plan.subpaths)[index].split_group(at)
    }

    fn segment_id(&self, index: u32) -> Result<u32, Unsupported> {
        let Some(path) = self.current_path() else {
            return Ok(0);
        };
        Ok(path.nodes.get(index as usize).ok_or(Unsupported)?.segment)
    }

    pub(crate) fn vector(&self, query: Vector, index: u32) -> Option<[f32; 3]> {
        use Vector::*;
        let path = self.plan.subpaths.get(index as usize);
        let group = || {
            let path = self.current_path()?;
            let nodes = &path.nodes;
            // The group search falls back to node zero for an unknown group.
            let first = group_start(path, index);
            let node = nodes.get(first)?;
            // A turn belongs to the first node after this group.
            let next = nodes[first + 1..].iter().find(|n| n.segment != index);
            Some((node, next))
        };
        match query {
            PathStart => Some(self.path_start(index)),
            PathEnd => path?.end_point(),
            PathStartDirection => Some(xyz(path?.nodes.first()?.direction)),
            PathEndDirection => {
                let rotation = path?.rotation;
                if rotation.iter().any(|v| v.abs() > 1. / 65536.) {
                    Some(rotate_vector(rotation, [0., 0., 1.]))
                } else {
                    Some(xyz(path?.nodes.last()?.direction))
                }
            }
            SegmentStart => Some(xyz(group()?.0.point)),
            SegmentEnd => group()?
                .1
                .map(|n| xyz(n.point))
                .or_else(|| self.current_path()?.end_point()),
            SegmentStartDirection => Some(xyz(group()?.0.direction)),
            SegmentEndDirection => Some(xyz(group()?
                .1
                .or_else(|| self.current_path()?.nodes.last())?
                .direction)),
        }
    }
}

pub(crate) fn segment_id(handle: u32, index: u32) -> u32 {
    use crate::saved_native_reader::{record_unimplemented, with_route};
    match with_route(handle, |route| route.segment_id(index)) {
        Some(Ok(id)) => id,
        None => 0,
        Some(Err(Unsupported)) => {
            record_unimplemented("Route_GetSegmentIdAtIndex");
            0
        }
    }
}
