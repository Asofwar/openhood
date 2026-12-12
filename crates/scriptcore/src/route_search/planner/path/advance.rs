//! Sampling and projection on one follower's current path.
//! See docs/scriptcore/RouteMotion.md.

use super::{segments, PathNode, RoutingPath, Unsupported};

mod projection;

type Vector = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub(crate) position: Vector,
    pub(crate) direction: Vector,
    pub(crate) rotation: [f32; 4],
    pub(crate) index: usize,
}

/// The two lookups share a lifetime but have independent preferred segments.
/// Replace this cursor when the follower switches to a new subpath.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cursor {
    index: usize,
    anchor: usize,
    previous: Option<(Vector, usize, f32)>,
}

impl Cursor {
    fn validate(&mut self, len: usize) {
        if self.index >= len
            || self.anchor >= len
            || self.previous.is_some_and(|(_, i, _)| i >= len)
        {
            *self = Self::default();
        }
    }

    fn locate(&mut self, nodes: &[PathNode], distance: f32) -> usize {
        let node = &nodes[self.index];
        let end = |n: &PathNode| n.start_distance + n.length;
        if distance >= node.start_distance {
            if distance <= end(node) {
                return self.index;
            }
            if distance < end(node) + 2. {
                if let Some(offset) = nodes[self.index + 1..]
                    .iter()
                    .position(|n| end(n) >= distance)
                {
                    self.index += 1 + offset;
                    return self.index;
                }
            }
        } else if distance > node.start_distance - 2. && self.index > 1 {
            if let Some(i) = nodes[1..self.index]
                .iter()
                .rposition(|n| n.start_distance <= distance)
            {
                self.index = 1 + i;
                return self.index;
            }
        }
        self.index = nodes[..nodes.len() - 1].partition_point(|n| end(n) <= distance);
        self.index
    }

    pub(crate) fn pose_at(
        &mut self,
        path: &RoutingPath,
        distance: f32,
    ) -> Result<Pose, Unsupported> {
        let nodes = &path.nodes;
        self.validate(nodes.len());
        if nodes.is_empty() {
            return Ok(Pose {
                position: [0.; 3],
                direction: [0.; 3],
                rotation: [0.; 4],
                index: usize::MAX,
            });
        }
        let end = distance >= path.length;
        let index = if distance < 0. {
            0
        } else if end {
            nodes.len() - 1
        } else {
            self.locate(nodes, distance)
        };
        let node = &nodes[index];
        let offset = if distance < 0. {
            0.
        } else if end {
            node.length
        } else if node.length > 0.00001 {
            node.length * ((distance - node.start_distance) / node.length)
        } else {
            0.
        };
        let rotation = if end && path.rotation.iter().any(|v| v.abs() > 1.0 / 65536.) {
            path.rotation
        } else {
            segments::orientation(node.direction).unwrap_or_default()
        };
        let [dx, dy, dz, _] = node.direction;
        Ok(Pose {
            position: std::array::from_fn(|i| node.point[i] + node.direction[i] * offset),
            direction: [dx, dy, dz],
            rotation,
            index,
        })
    }
}

impl RoutingPath {
    /// Sample a path without a previous lookup.
    pub(crate) fn pose_at(&self, distance: f32) -> Result<Pose, Unsupported> {
        Cursor::default().pose_at(self, distance)
    }

    pub(crate) fn distance_at(&self, position: Vector) -> Result<f32, Unsupported> {
        Cursor::default().distance_at(self, position)
    }

    pub(crate) fn event_distance(&self, position: Vector) -> Result<f32, Unsupported> {
        Cursor::default().event_distance(self, position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::planner::path::{PathNode, RoutingPath};

    fn node(point: [f32; 3], direction: [f32; 3], length: f32) -> PathNode {
        let wide = |[x, y, z]: [f32; 3]| [x, y, z, x];
        PathNode {
            point: wide(point),
            direction: wide(direction),
            length,
            ..Default::default()
        }
    }

    fn path() -> RoutingPath {
        let mut path = RoutingPath {
            nodes: vec![
                node([0.; 3], [1., 0., 0.], 3.),
                node([3., 0., 0.], [0., 0., 1.], 4.),
                node([3., 0., 4.], [0., 1., 0.], 2.),
            ],
            rotation: [0., 1., 0., 0.],
            ..Default::default()
        };
        path.finalize();
        path
    }

    #[test]
    fn a_joint_uses_the_last_segment_and_bounds_preserve_the_cursor() {
        let mut cursor = Cursor::default();
        let path = path();
        let left = cursor.pose_at(&path, 3.).unwrap();
        assert_eq!((left.index, left.direction), (0, [1., 0., 0.]));
        assert_eq!(cursor.pose_at(&path, 4.).unwrap().position, [3., 0., 1.]);
        let end = cursor.pose_at(&path, 9.).unwrap();
        assert_eq!((end.position, end.index), ([3., 2., 4.], 2));
        assert_eq!(end.rotation, path.rotation);
        assert_eq!(cursor.pose_at(&path, -1.).unwrap().index, 0);
        let right = cursor.pose_at(&path, 3.).unwrap();
        assert_eq!((right.index, right.direction), (1, [0., 0., 1.]));
        assert_eq!(left.position, right.position);
        assert_eq!(cursor.pose_at(&path, 7.).unwrap().index, 1);
        assert_eq!(path.pose_at(7.).unwrap().index, 2);
        assert_eq!(cursor.pose_at(&path, 8.).unwrap().index, 2);
        assert_eq!(cursor.pose_at(&path, 6.).unwrap().index, 1);
    }

    #[test]
    fn the_fraction_rounds_before_the_position_is_reconstructed() {
        let mut path = path();
        path.nodes.truncate(1);
        path.nodes[0].length = 7.;
        path.finalize();
        let distance = 0.23f32;
        let reconstructed = path.pose_at(distance).unwrap().position[0];
        assert_eq!(reconstructed.to_bits(), distance.to_bits() - 1);
        path.nodes[0].length = 0.00001;
        path.finalize();
        assert_eq!(path.pose_at(0.000009).unwrap().position, [0.; 3]);
        assert_eq!(path.pose_at(1.).unwrap().position[0], path.length);
    }

    #[test]
    fn empty_queries_have_distinct_distance_and_position_sentinels() {
        let path = RoutingPath::default();
        let pose = path.pose_at(1.).unwrap();
        assert_eq!(
            (pose.position, pose.direction, pose.index),
            ([0.; 3], [0.; 3], usize::MAX)
        );
        assert_eq!(path.distance_at([1., 0., 0.]).unwrap(), f32::MAX);
        assert_eq!(path.event_distance([1., 0., 0.]).unwrap(), 0.);
    }

    #[test]
    fn projection_clamps_the_parameter_and_remembers_submillimetre_queries() {
        let path = path();
        let mut cursor = Cursor::default();
        assert_eq!(cursor.distance_at(&path, [-1., 0., 0.]).unwrap(), 0.);
        assert_eq!(cursor.distance_at(&path, [3., 1., 4.]).unwrap(), 8.);
        assert_eq!(cursor.distance_at(&path, [3., 1.0005, 4.]).unwrap(), 8.);
        assert_eq!(cursor.event_distance(&path, [3., 1.001, 4.]).unwrap(), 8.);
        assert_eq!(path.distance_at([3., 1.0005, 4.]).unwrap(), 8.0005);
        assert_eq!(cursor.distance_at(&path, [3., 1.9988, 4.]).unwrap(), 8.9988);
        assert_eq!(cursor.distance_at(&path, [3., 1.9995, 4.]).unwrap(), 9.);
        assert_eq!(cursor.distance_at(&path, [3., 4., 4.]).unwrap(), 9.);
    }

    #[test]
    fn global_projection_changes_the_anchor_but_nearby_improvements_do_not() {
        let mut path = RoutingPath {
            nodes: (0..20)
                .map(|n| node([n as f32, 0., 0.], [1., 0., 0.], 1.))
                .collect(),
            ..Default::default()
        };
        path.finalize();
        let mut cursor = Cursor::default();
        assert_eq!(cursor.distance_at(&path, [16.25, 1., 0.]).unwrap(), 16.25);
        assert_eq!(cursor.anchor, 16);
        assert_eq!(cursor.distance_at(&path, [15.25, 0., 0.]).unwrap(), 15.25);
        assert_eq!(cursor.anchor, 16);
        assert_eq!(cursor.distance_at(&path, [17.25, 0., 0.]).unwrap(), 17.25);
        assert_eq!(cursor.anchor, 16);
        let short = super::tests::path();
        assert_eq!(cursor.distance_at(&short, [0.5, 0., 0.]).unwrap(), 0.5);
        assert_eq!(cursor.anchor, 0);
    }
}
