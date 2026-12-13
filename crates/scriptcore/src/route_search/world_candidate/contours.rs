//! World obstacle contours and their point tests.

use oh_formats::world_routing::Graph;

use crate::route_plan::Unsupported;

pub(super) type Outline = Vec<Vec<[f32; 2]>>;

/// The decoded graph is sorted by tile, then local vertex index. A
/// cross-tile contour consumes only the vertices on its starting tile.
pub(super) fn read_contours(
    graph: &Graph,
    origin: [f32; 2],
    index: u32,
) -> Result<Outline, Unsupported> {
    let [width, depth] = graph.dimensions;
    if index >= width.checked_mul(depth).ok_or(Unsupported)? {
        return Err(Unsupported);
    }
    let tile = [index % width, index / width];
    let nodes = &graph.nodes;
    let mut next = nodes.partition_point(|node| (node.tile[1], node.tile[0]) < (tile[1], tile[0]));
    let mut outlines = Vec::new();
    while let Some(node) = nodes.get(next).filter(|node| node.tile == tile) {
        if node.usage & 31 != 14 {
            next += 1;
            continue;
        }
        let mut contour = Vec::new();
        let start = next;
        let mut cursor = start;
        loop {
            let node = nodes.get(cursor).ok_or(Unsupported)?;
            if contour.len() == nodes.len() {
                return Err(Unsupported);
            }
            next += usize::from(node.tile == tile);
            contour.push(std::array::from_fn(|axis| {
                origin[axis] + (node.tile[axis] as f32 * 32.0 + f32::from(node.point[axis]) * 0.125)
            }));
            cursor = node.edges.first().ok_or(Unsupported)?.target;
            if cursor == start {
                break;
            }
        }
        outlines.push(contour);
    }
    Ok(outlines)
}

pub(super) fn edges(polygon: &[[f32; 2]]) -> impl Iterator<Item = ([f32; 2], [f32; 2])> + '_ {
    polygon
        .iter()
        .copied()
        .zip(polygon.last().into_iter().chain(polygon).copied())
}

/// Horizontal crossings use a half-open Z interval and strict X.
pub(crate) fn inside(polygon: &[[f32; 2]], [x, z]: [f32; 2]) -> bool {
    edges(polygon).fold(false, |odd, ([ax, az], [bx, bz])| {
        odd ^ ((az > z) != (bz > z) && ax + (z - az) * (bx - ax) / (bz - az) > x)
    })
}

fn project([x, z]: [f32; 2], [ax, az]: [f32; 2], [bx, bz]: [f32; 2]) -> (f32, [f32; 2]) {
    let (dx, dz) = (bx - ax, bz - az);
    let along = (x - ax) * dx + (z - az) * dz;
    let length = dx * dx + dz * dz;
    let (px, pz) = if along <= 0.0 {
        (ax, az)
    } else if along > length {
        (bx, bz)
    } else {
        let t = along / length;
        (ax + t * dx, az + t * dz)
    };
    let squared = (x - px) * (x - px) + (z - pz) * (z - pz);
    (squared, [px, pz])
}

pub(super) fn distance_squared(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    project(point, a, b).0
}

/// The first closest segment, starting at each contour's closing edge.
pub(in crate::route_search) fn nearest_contour_point(
    contours: &[Vec<[f32; 2]>],
    position: [f32; 2],
) -> [f32; 2] {
    let mut best = (f32::MAX, [0.0; 2]);
    for polygon in contours {
        for (end, start) in edges(polygon) {
            let projection = project(position, start, end);
            if projection.0 < best.0 {
                best = projection;
            }
        }
    }
    best.1
}

pub(crate) fn covers(polygon: &[[f32; 2]], point: [f32; 2], radius: f32) -> bool {
    inside(polygon, point)
        || edges(polygon).any(|(b, a)| distance_squared(point, a, b) <= radius * radius)
}

fn crossing([x, z]: [f32; 2], [u, v]: [f32; 2], [ax, az]: [f32; 2], [bx, bz]: [f32; 2]) -> bool {
    let (dx, dz) = (u - x, v - z);
    let (ex, ez) = (ax - bx, az - bz);
    let determinant = dx * ez - dz * ex;
    if determinant.abs() < 0.01 {
        return false;
    }
    let scale = 1.0 / determinant;
    let t = ((ax - x) * ez - (az - z) * ex) * scale;
    let s = ((az - z) * dx - (ax - x) * dz) * scale;
    (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&s)
}

/// Checks the part of an edge within the longitudinal extent of a rectangle.
fn overlaps_strip(
    [mut x, mut z]: [f32; 2],
    [mut u, mut v]: [f32; 2],
    [left, low, right, high]: [f32; 4],
) -> bool {
    if u < x {
        std::mem::swap(&mut x, &mut u);
        std::mem::swap(&mut z, &mut v);
    }
    if u < left || x > right {
        return false;
    }
    let height = |at: f32| z + (at - x) * (v - z) / (u - x);
    let a = if x < left { height(left) } else { z };
    let b = if u > right { height(right) } else { v };
    a.min(b) <= high && a.max(b) >= low
}

pub(super) fn intersects(
    polygon: &[[f32; 2]],
    start: [f32; 2],
    end: [f32; 2],
    radius: f32,
) -> bool {
    if covers(polygon, start, radius) {
        return true;
    }
    if start == end {
        return false;
    }
    if covers(polygon, end, radius) {
        return true;
    }
    if radius <= 0.001 {
        return edges(polygon).any(|(b, a)| crossing(start, end, a, b));
    }
    let dx = f64::from(end[0] - start[0]);
    let dz = f64::from(end[1]) - f64::from(start[1]);
    let scale = (1.0 / (dx * dx + dz * dz).sqrt()) as f32;
    let (cos, sin) = (dx as f32 * scale, dz as f32 * scale);
    let project = |[x, z]: [f32; 2]| [x * cos + z * sin, z * cos - x * sin];
    let [first, center] = project(start);
    let last = project(end)[0];
    let rect = [
        first.min(last),
        center - radius,
        first.max(last),
        center + radius,
    ];
    edges(polygon).any(|(a, b)| overlaps_strip(project(a), project(b), rect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::world_routing::{Edge, Graph, Node};

    #[test]
    fn segment_hits_the_closing_edge_and_honors_width_and_determinant_threshold() {
        let area = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert!(intersects(&area, [-1.0, 1.0], [3.0, 1.0], 0.0));
        assert!(!intersects(&area, [-1.0, -0.1], [3.0, -0.1], 0.09));
        assert!(intersects(&area, [-1.0, -0.1], [3.0, -0.1], 0.1));
        assert!(intersects(&area, [-0.1, 1.0], [-0.1, 1.0], 0.1));
        assert!(!intersects(&area, [-0.2, 1.0], [-0.2, 1.0], 0.1));
        let short = [[0.0, 0.0], [0.0, 0.001]];
        assert!(!intersects(&short, [-1.0, 0.0005], [1.0, 0.0005], 0.0));
        assert!(intersects(&short, [-5.0, 0.0005], [5.0, 0.0005], 0.0));
    }

    fn graph() -> Graph {
        let node = |column, point, usage, target| Node {
            tile: [column, 0],
            point,
            usage,
            edges: vec![Edge { target, kind: 7 }],
        };
        Graph {
            dimensions: [2, 1],
            nodes: vec![
                node(0, [240, 0], 0x2e, 3),
                node(0, [240, 16], 14, 0),
                node(0, [20, 20], 14, 2),
                node(1, [8, 0], 7, 4),
                node(1, [8, 16], 7, 1),
            ],
        }
    }

    #[test]
    fn world_contours_follow_first_edges_and_count_only_vertices_on_the_home_tile() {
        let mut graph = graph();
        graph.nodes[0].edges.push(Edge { target: 0, kind: 0 });
        let contours = read_contours(&graph, [10.0, -1.0], 0).unwrap();
        assert_eq!(
            contours,
            [
                vec![[40.0, -1.0], [43.0, -1.0], [43.0, 1.0], [40.0, 1.0]],
                vec![[12.5, 1.5]],
            ]
        );
        assert_eq!(read_contours(&graph, [0.0; 2], 1), Ok(vec![]));
        graph.nodes[4].edges[0].target = 3;
        assert_eq!(read_contours(&graph, [0.0; 2], 0), Err(Unsupported));
        graph.nodes[0].edges.clear();
        assert_eq!(read_contours(&graph, [0.0; 2], 0), Err(Unsupported));
    }

    #[test]
    fn slot_projection_favors_the_first_edge_and_handles_degenerate_contours() {
        let mut contours = vec![vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]];
        assert_eq!(nearest_contour_point(&contours, [1.0, 1.0]), [0.0, 1.0]);
        assert_eq!(nearest_contour_point(&contours, [3.0, -0.5]), [2.0, 0.0]);
        contours.push(vec![]);
        contours.push(vec![[4.0, 1.0]]);
        assert_eq!(nearest_contour_point(&contours, [3.0, 1.0]), [2.0, 1.0]);
        assert_eq!(nearest_contour_point(&contours, [5.0, 1.0]), [4.0, 1.0]);
    }

    #[test]
    fn polygon_test_includes_the_closing_edge_and_nearest_endpoints() {
        let area = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        assert!(covers(&area, [1.0, 1.0], 0.0));
        assert!(covers(&area, [-0.125, 1.0], 0.125));
        assert!(!covers(&area, [-0.126, 1.0], 0.125));
        assert!(covers(&area, [2.0, 2.0], 0.0));
        assert!(!covers(&area, [2.1, 2.1], 0.125));
        assert!(!covers(&[], [0.0, 0.0], 1.0));
        assert!(covers(&[[1.0, 2.0]], [1.0, 2.0], 0.0));
    }
}
