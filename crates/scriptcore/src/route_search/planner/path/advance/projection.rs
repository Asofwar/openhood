//! Project a world point onto a path without changing the interpolation cursor.

use super::{Cursor, PathNode, RoutingPath, Unsupported, Vector};

const REPEAT: f32 = 0.001 * 0.001;
const ON_PATH: f32 = 0.0001;
const NEAR_PATH: f32 = 0.1 * 0.1;

fn squared(a: Vector, b: Vector) -> f32 {
    let [x, y, z] = std::array::from_fn(|i| a[i] - b[i]);
    z * z + y * y + x * x
}

fn start(node: &PathNode) -> Vector {
    let [x, y, z, _] = node.point;
    [x, y, z]
}

#[derive(Clone, Copy)]
struct Candidate {
    index: usize,
    along: f32,
    error: f32,
}

struct Query<'a> {
    nodes: &'a [PathNode],
    position: Vector,
}

impl Query<'_> {
    fn project(&self, index: usize) -> Candidate {
        let node = &self.nodes[index];
        let origin = start(node);
        let [x, y, z] = std::array::from_fn(|i| (self.position[i] - origin[i]) * node.direction[i]);
        let offset = (z + y + x).max(0.).min(node.length);
        let point = std::array::from_fn(|i| origin[i] + node.direction[i] * offset);
        Candidate {
            index,
            along: node.start_distance + offset,
            error: squared(self.position, point),
        }
    }

    fn nearby(&self, anchor: usize) -> Candidate {
        let mut best = self.project(anchor);
        if best.error < ON_PATH || best.error >= 1. {
            return best;
        }
        for i in (0..anchor).rev().take(8) {
            let hit = self.project(i);
            if hit.error >= best.error {
                break;
            }
            best = hit;
            if best.error < ON_PATH {
                return best;
            }
        }
        if best.index == anchor {
            for i in (anchor + 1..self.nodes.len()).take(8) {
                let hit = self.project(i);
                if hit.error >= best.error {
                    break;
                }
                best = hit;
                if best.error < ON_PATH {
                    break;
                }
            }
        }
        best
    }

    fn span(&self, first: usize, last: usize) -> Span {
        let middle = first + (last - first) / 2;
        let centre = &self.nodes[middle];
        let end = &self.nodes[last];
        let before = centre.start_distance - self.nodes[first].start_distance;
        let after = end.start_distance + end.length - centre.start_distance;
        let radius = before.max(after);
        Span {
            first,
            last,
            middle,
            radius_sq: radius * radius,
            distance_sq: squared(self.position, start(centre)),
        }
    }

    fn refine(&self, best: &mut Candidate) {
        let mut work = vec![self.span(0, self.nodes.len() - 1)];
        while let Some(span) = work.pop() {
            if !span.intersects(best.error) {
                continue;
            }
            if span.last - span.first < 4 {
                for i in span.first..=span.last {
                    let hit = self.project(i);
                    if hit.error < best.error {
                        *best = hit;
                    }
                }
                continue;
            }
            let hit = self.project(span.middle);
            if hit.error < best.error {
                *best = hit;
            }
            let split = span.first + (span.last - span.first).div_ceil(2);
            let left = self.span(span.first, split);
            let right = self.span(split + 1, span.last);
            if left.distance_sq > right.distance_sq {
                work.extend([left, right]);
            } else {
                work.extend([right, left]);
            }
        }
    }
}

/// A ball containing a contiguous, inclusive interval of path segments.
struct Span {
    first: usize,
    last: usize,
    middle: usize,
    radius_sq: f32,
    distance_sq: f32,
}

impl Span {
    fn intersects(&self, best_sq: f32) -> bool {
        let r = self.radius_sq;
        let d = self.distance_sq;
        if r + best_sq >= d {
            return true;
        }
        // Squared triangle inequality, retaining single-precision rounding.
        2. * ((d + best_sq) * r + d * best_sq) >= r * r + d * d + best_sq * best_sq
    }
}

impl Cursor {
    /// Return both the projected segment and the distance along this path.
    pub(crate) fn projection(
        &mut self,
        path: &RoutingPath,
        position: Vector,
    ) -> Option<(usize, f32)> {
        let end = path.end_point()?;
        self.validate(path.nodes.len());
        let (index, along) = if squared(position, end) < REPEAT {
            (path.nodes.len() - 1, path.length)
        } else if let Some((_, index, along)) = self
            .previous
            .filter(|(at, _, _)| squared(*at, position) < REPEAT)
        {
            (index, along)
        } else {
            let query = Query {
                nodes: &path.nodes,
                position,
            };
            let mut best = query.nearby(self.anchor);
            if best.error > NEAR_PATH {
                let prior = best.error;
                query.refine(&mut best);
                if best.error < prior {
                    self.anchor = best.index;
                }
            }
            (best.index, best.along)
        };
        self.previous = Some((position, index, along));
        Some((index, along))
    }

    pub(crate) fn distance_at(
        &mut self,
        path: &RoutingPath,
        position: Vector,
    ) -> Result<f32, Unsupported> {
        Ok(self
            .projection(path, position)
            .map_or(f32::MAX, |(_, distance)| distance))
    }

    pub(crate) fn event_distance(
        &mut self,
        path: &RoutingPath,
        position: Vector,
    ) -> Result<f32, Unsupported> {
        Ok(self
            .projection(path, position)
            .map_or(0., |(_, distance)| distance))
    }
}
