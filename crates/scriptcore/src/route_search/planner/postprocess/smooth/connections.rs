//! Smooth an already assembled route. A path node owns the start of an
//! edge. Only the last edge has an implicit tip, which must survive editing.
use super::super::{saved::Checks, PlanParams, PlanPoint, Ray, Unsupported};
use super::{corridor, delta, dot, line_distance, point, tiny, unit, ShortcutWorld, Xz};
use crate::route_search::{
    planner::path::{segments, PathNode, RoutingPath},
    world::SavedSearchWorld,
};

type Position = [f32; 4];
type World<'a, 'b> = Checks<'a, SavedSearchWorld<'b>>;
const ROAD: u32 = 0xF00E_2192;
const WALK: u32 = 0xC660_0B67;

fn flat(p: Position) -> Xz {
    [p[0], p[2]]
}
fn tip(node: &PathNode) -> Position {
    std::array::from_fn(|i| node.point[i] + node.direction[i] * node.length)
}

fn redundant(a: &PathNode, b: &PathNode, c: &PathNode) -> bool {
    let [u, v] = [a.direction, b.direction];
    let aligned = u[2] * v[2] + u[1] * v[1] + u[0] * v[0];
    (a.point[1] - b.point[1]).abs() <= 0.0001
        && (b.point[1] - c.point[1]).abs() <= 0.0001
        && (aligned - 1.).abs() <= 0.005
        && line_distance(flat(b.point), flat(a.point), flat(c.point)) < 0.005
}

fn simplify(nodes: &mut Vec<PathNode>) {
    let mut used = 0;
    for i in 0..nodes.len() {
        let next = nodes[i];
        if used >= 2 && redundant(&nodes[used - 2], &nodes[used - 1], &next) {
            used -= 1;
            let first = &mut nodes[used - 1];
            let [x, y, z, _] = std::array::from_fn(|j| next.point[j] - first.point[j]);
            first.length = (z * z + y * y + x * x).sqrt();
        }
        nodes[used] = next;
        used += 1;
    }
    nodes.truncate(used);
}

/// A near reversal needs a perpendicular tangent, with the turn side
/// selected using the outgoing direction.
fn bend(before: Xz, after: Xz) -> Xz {
    if tiny(after) {
        return if tiny(before) { [0.; 2] } else { unit(before) };
    }
    let next = unit(after);
    if tiny(before) {
        return next;
    }
    let old = unit(before);
    if dot(old, next) + 1. >= 0.1 {
        return next;
    }
    let right = [old[1], -old[0]];
    if dot(next, right) >= 0. {
        right
    } else {
        right.map(|c| -c)
    }
}

fn level(checks: &World<'_, '_>, p: Position) -> Result<PlanPoint, Unsupported> {
    let [x, y, z, _] = p;
    let floor = match checks.world.lot_containing(x, z)? {
        Some(lot) => lot.nearest_level(lot.local([x, y, z]), true)?,
        None => 0,
    };
    Ok(point([x, z], floor))
}

fn sample(a: Xz, b: Xz, [start, end]: [Xz; 2], length: f32, t: f32) -> Xz {
    let u = 1. - t;
    let from = (2. * t + 1.) * u * u;
    let to = (3. - 2. * t) * t * t;
    let incoming = t * u * u;
    let outgoing = (t - 1.) * t * t;
    std::array::from_fn(|i| {
        a[i] * from + b[i] * to + (incoming * start[i] + outgoing * end[i]) * length
    })
}

fn interpolate(
    checks: &World<'_, '_>,
    out: &mut Vec<PathNode>,
    edge: PathNode,
    end: Position,
    tangents: [Xz; 2],
) -> Result<(), Unsupported> {
    let [a, b] = [flat(edge.point), flat(end)];
    let v = delta(a, b);
    let length = dot(v, v).sqrt();
    if tiny(v) || !length.is_finite() {
        return Ok(());
    }
    let lots = [checks.lot(a)?, checks.lot(b)?];
    let spacing = if lots == [None, None] { 2. } else { 0.2 };
    if length < spacing {
        return Ok(());
    }
    let count = ((length + spacing) / spacing) as u32;
    let scale = 1. / count as f32;
    let [p, q] = [level(checks, edge.point)?, level(checks, end)?];
    let radius = corridor(checks, p, q, lots)?;
    let mut last = p;
    let mut current = lots[0];
    let mut stride = if current.is_none() && lots[1].is_some() {
        10
    } else {
        1
    };
    let base = out.len();
    let mut j = 1;
    while j < count {
        // For long edges the centre is left straight. Jump over the
        // omitted iterations without changing the stride's phase.
        if count >= 161 && j >= 81 && j < count - 80 {
            j += (count - 80 - j).div_ceil(stride) * stride;
            continue;
        }
        let xz = sample(a, b, tangents, length, j as f32 * scale);
        if current != lots[1] {
            current = checks.lot(xz)?;
            stride = if current.is_none() && spacing == 0.2 {
                10
            } else {
                1
            };
        }
        let point = [xz[0], edge.point[1], xz[1], xz[0]];
        let at = level(checks, point)?;
        let inside = radius > 0. && line_distance(xz, a, b) <= f64::from(radius);
        if inside || checks.passable(at, q)? && checks.passable(last, at)? {
            let n = out.len();
            if n > base
                && n >= 2
                && line_distance(flat(out[n - 1].point), flat(out[n - 2].point), xz) < 0.005
            {
                out.pop();
            }
            out.push(PathNode { point, ..edge });
            last = at;
        }
        j = j.saturating_add(stride);
    }
    Ok(())
}

fn refine(
    checks: &World<'_, '_>,
    path: &RoutingPath,
    prev: Option<&RoutingPath>,
    next: Option<&RoutingPath>,
) -> Result<Vec<PathNode>, Unsupported> {
    let nodes = &path.nodes;
    let mut out = Vec::with_capacity(nodes.len());
    let end = tip(nodes.last().ok_or(Unsupported)?);
    let adjacent = next.and_then(|p| p.nodes.first());
    for (i, &edge) in nodes.iter().enumerate() {
        out.push(edge);
        let Some(to) = nodes.get(i + 1).or(adjacent) else {
            break;
        };
        if path.hash == WALK
            && (i == 0 && prev.is_some_and(|p| p.hash == ROAD)
                || i + 1 == nodes.len() && next.is_some_and(|p| p.hash == ROAD))
        {
            continue;
        }
        let a = flat(edge.point);
        let b = flat(to.point);
        let direction = delta(a, b);
        let before = if i == 0 {
            prev.and_then(|p| p.nodes.last())
        } else {
            Some(&nodes[i - 1])
        };
        let after = if i + 1 < nodes.len() {
            nodes.get(i + 2).or(adjacent)
        } else {
            next.and_then(|p| p.nodes.get(1))
        };
        let incoming = before.map_or_else(
            || flat(edge.direction),
            |p| bend(delta(flat(p.point), a), direction),
        );
        let outgoing = if let Some(n) = after {
            bend(direction, delta(b, flat(n.point)))
        } else if path.rotation.iter().any(|v| v.abs() > 1. / 65536.) {
            let [x, _, z] = oh_world::native_objects::rotate_vector(path.rotation, [0., 0., 1.]);
            [x, z]
        } else {
            bend(direction, delta(b, flat(end)))
        };
        interpolate(checks, &mut out, edge, to.point, [incoming, outgoing])?;
    }
    let mut to = end;
    for node in out.iter_mut().rev() {
        let v = std::array::from_fn(|k| to[k] - node.point[k]);
        (node.direction, node.length) = segments::normalize(v);
        to = node.point;
    }
    Ok(out)
}

pub(crate) fn smooth_connections(
    world: &SavedSearchWorld<'_>,
    paths: &mut [RoutingPath],
    params: &PlanParams,
) -> Result<(), Unsupported> {
    let checks = Checks {
        world,
        params,
        ray: Ray {
            mask: 0x59,
            permit_obstacles: true,
        },
    };
    for path in paths.iter_mut() {
        simplify(&mut path.nodes);
    }
    for i in 0..paths.len() {
        let path = &paths[i];
        if path.nodes.len() > 1 && !matches!(path.hash, 0x5066_0D52 | 0x443F_45CE | ROAD) {
            let prev = i.checked_sub(1).map(|i| &paths[i]);
            paths[i].nodes = refine(&checks, path, prev, paths.get(i + 1))?;
        }
        paths[i].finalize();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn near_reversal_chooses_the_turn_side() {
        assert_eq!(bend([1., 0.], [-1., 0.1]), [0., 1.]);
        assert_eq!(bend([1., 0.], [-1., -0.1]), [0., -1.]);
        assert_eq!(bend([1., 0.], [0., 2.]), [0., 1.]);
    }
    #[test]
    fn collapse_keeps_the_start_of_the_last_edge_and_respects_stairs() {
        let mut v: Vec<_> = (0..4)
            .map(|i| PathNode {
                point: [i as f32, 0., 0., i as f32],
                direction: [1., 0., 0., 1.],
                length: 1.,
                ..PathNode::default()
            })
            .collect();
        let mut stairs = v.clone();
        stairs[1].point[1] = 0.5;
        simplify(&mut v);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].length, 3.);
        assert_eq!(tip(&v[1]), [4., 0., 0., 4.]);
        simplify(&mut stairs);
        assert_eq!(stairs.len(), 4);
    }
}
