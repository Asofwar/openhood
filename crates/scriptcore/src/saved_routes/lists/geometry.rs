//! Geometry created by scripts, independent of a planner pass.
use super::{Arc, EndPolicy, Incoming, PathProgress, RoutingPath};
use crate::route_search::planner::path::PathNode;
use oh_world::native_objects::rotate_vector;

impl Incoming {
    fn single(path: RoutingPath, cyclic: bool, update: bool) -> Self {
        Self {
            paths: Arc::from([path]),
            progress: vec![PathProgress::default()],
            shares: vec![None],
            end: EndPolicy::Geometry { cyclic, update },
        }
    }

    /// Keep the final node even for an open path. Only a closed path has
    /// a displacement from that node to the first point.
    pub(crate) fn custom(values: &[f32], hash: u32, cyclic: bool, update: bool) -> Option<Self> {
        let count = values.len() / 3;
        if count < 2 {
            return None;
        }
        let point = |i: usize| {
            let j = 3 * i;
            [values[j], values[j + 1], values[j + 2], values[j]]
        };
        let mut nodes = Vec::with_capacity(count);
        let mut total = 0.;
        for i in 0..count {
            let start = point(i);
            let end = if i + 1 == count && !cyclic {
                start
            } else {
                point((i + 1) % count)
            };
            let delta = std::array::from_fn(|j| end[j] - start[j]);
            let [x, y, z, _] = delta;
            let length = (z * z + y * y + x * x).sqrt();
            let direction = if length > 0. {
                let inverse = 1. / length;
                delta.map(|d| d * inverse)
            } else {
                [0.; 4]
            };
            nodes.push(PathNode {
                point: start,
                direction,
                length,
                start_distance: total,
                ..Default::default()
            });
            total += length;
        }
        Some(Self::single(
            RoutingPath {
                nodes,
                hash,
                length: total,
                ..Default::default()
            },
            cyclic,
            update,
        ))
    }

    pub(crate) fn portal(id: u64, [x, y, z]: [f32; 3], rotation: [f32; 4]) -> Self {
        let [dx, dy, dz] = rotate_vector(rotation, [0., 0., 1.]);
        let point = [x, y, z, x];
        let path = RoutingPath {
            nodes: vec![PathNode {
                point,
                direction: [dx, dy, dz, 0.],
                ..Default::default()
            }],
            hash: 0x5066_0d52,
            fields: [id as u32, (id >> 32) as u32],
            vector: point,
            ..Default::default()
        };
        Self::single(path, false, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_routes::SavedRoute;

    #[test]
    fn a_repeated_vertex_is_kept_and_the_open_terminal_node_has_no_length() {
        assert!(Incoming::custom(&[0.; 5], 8, false, true).is_none());
        let incoming =
            Incoming::custom(&[1., 0., 4., 1., 0., 4., 4., 4., 4., 9.], 8, false, true).unwrap();
        let path = &incoming.paths[0];
        assert_eq!(path.nodes.len(), 3);
        assert_eq!(path.nodes[0].direction, [0.; 4]);
        assert_eq!(path.nodes[1].point, [1., 0., 4., 1.]);
        assert_eq!(path.nodes[1].length, 5.);
        assert_eq!(path.nodes[2].start_distance, 5.);
        assert_eq!(path.nodes[2].length, 0.);
        assert_eq!(path.hash, 8);
    }

    #[test]
    fn closed_custom_leg_returns_to_the_first_point_and_selects_its_loop() {
        let mut route = SavedRoute::create(1, 0);
        let make = |cyclic, update| {
            Incoming::custom(&[1., 0., 0., 4., 0., 0.], 11, cyclic, update).unwrap()
        };
        route.insert_paths(0, make(false, true), None).unwrap();
        route.insert_paths(99, make(true, false), None).unwrap();
        let plan = route.plan_state();
        assert_eq!(plan.loop_start, Some(1));
        assert_eq!(plan.following, Some(0));
        assert_eq!(plan.end.unwrap().position, [4., 0., 0.]);
        assert_eq!(plan.subpaths[1].length, 6.);
        assert_eq!(plan.subpaths[1].end_point(), Some([1., 0., 0.]));
    }

    #[test]
    fn a_portal_is_a_single_stationary_marker_with_the_complete_guid() {
        let leg = Incoming::portal(0xaffe_0102_4444_3210, [1., 2., 3.], [0., 1., 0., 0.]);
        let p = &leg.paths[0];
        assert_eq!(p.fields, [0x4444_3210, 0xaffe_0102]);
        assert_eq!(p.length, 0.);
        assert_eq!(p.nodes[0].direction, [0., 0., -1., 0.]);
        assert_eq!(p.end_point(), Some([1., 2., 3.]));
    }
}
