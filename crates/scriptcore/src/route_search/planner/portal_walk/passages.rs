//! Recognize passages crossed by an otherwise ordinary cell path.

use super::{
    mark, transform, ComponentWorld, LotConnectivity, NodePoint, PlanNode, PlanPoint,
    PortalCheckCache, PortalObject, Unsupported,
};
use crate::route_search::planner::connectivity::Area;

const NARROW: u8 = 4;
type Point = [f32; 2];

fn xz(p: NodePoint) -> Point {
    [p.x, p.z]
}

fn point(node: &PlanNode) -> NodePoint {
    NodePoint {
        x: node.position[0],
        z: node.position[2],
        level: i32::from(node.level),
    }
}

fn center(door: &PortalObject) -> Point {
    let [a, b] = door.ends;
    [(a.x + b.x) * 0.5, (a.z + b.z) * 0.5]
}

fn squared(a: Point, b: Point) -> f32 {
    let x = a[0] - b[0];
    let z = a[1] - b[1];
    x * x + z * z
}

fn distance(a: Point, b: Point) -> f64 {
    let x = f64::from(a[0]) - f64::from(b[0]);
    let z = f64::from(a[1]) - f64::from(b[1]);
    (x * x + z * z).sqrt()
}

/// Distance to the finite centerline of an ordinary passage.
fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let x = b[0] - a[0];
    let z = b[1] - a[1];
    let dot = |q: Point| q[1] * z + q[0] * x;
    let t = (dot(p) - dot(a)) / (z * z + x * x);
    if (0.0..=1.0).contains(&t) {
        distance(p, [a[0] + x * t, a[1] + z * t])
    } else {
        f64::from(squared(p, a).min(squared(p, b))).sqrt()
    }
}

/// Trimming instead uses the infinite line through the selected ends.
fn line_distance(p: Point, a: Point, b: Point) -> f32 {
    let dx = b[0] - a[0];
    let dz = b[1] - a[1];
    let c = f64::from(a[1] * dx - a[0] * dz);
    let [dx, dz] = [dx, dz].map(f64::from);
    let projection = f64::from(p[0]) * dz - f64::from(p[1]) * dx + c;
    (projection.abs() / (dx * dx + dz * dz).sqrt()) as f32
}

struct Crossing<'a> {
    index: usize,
    door: &'a PortalObject,
}

struct Trace<'a> {
    lot: &'a LotConnectivity,
    cache: &'a PortalCheckCache,
    nodes: &'a [PlanNode],
    world_space: bool,
}

impl<'a> Trace<'a> {
    fn local(&self, i: usize) -> NodePoint {
        let p = point(&self.nodes[i]);
        if !self.world_space {
            return p;
        }
        self.lot.local(PlanPoint {
            x: p.x,
            z: p.z,
            level: p.level,
        })
    }

    fn matching(&self, area: &'a Area, p: NodePoint) -> Option<&'a PortalObject> {
        let member = self.cache.params.map_or(0, |q| q.path_type & 0x7f);
        area.internal
            .iter()
            .map(AsRef::as_ref)
            .find(|door: &&PortalObject| {
                if p.level != door.ends[0].level
                    || (self.cache.params.is_some() && self.cache.ignored.contains(&door.owner))
                {
                    return false;
                }
                let radius = if door.flags & NARROW == 0 {
                    0.25
                } else if member & 2 != 0 {
                    0.14
                } else {
                    0.15
                };
                let [x, z] = center(door);
                (p.x - x).abs() <= radius && (p.z - z).abs() <= radius
            })
    }

    fn crossings<W: ComponentWorld>(
        &self,
        world: &W,
    ) -> Result<Vec<Option<Crossing<'a>>>, Unsupported> {
        // The room query takes the path's own coordinates. Only the
        // geometric comparisons below transform world-space samples.
        let area_at = |index| -> Result<Option<&Area>, Unsupported> {
            let room = world.area(point(&self.nodes[index]))?;
            Ok(self.lot.areas.get(usize::from(room)))
        };
        let Some(mut area) = area_at(0)? else {
            return Ok(Vec::new());
        };
        let mut hits: Vec<Option<Crossing<'a>>> = Vec::new();
        let mut active = false;
        for (index, node) in self.nodes.iter().enumerate().skip(1) {
            if node.kind == 3 {
                let Some(next) = area_at(index)? else {
                    return Ok(Vec::new());
                };
                area = next;
            }
            if node.kind != 0 || area.internal.is_empty() {
                continue;
            }
            let Some(door) = self.matching(area, self.local(index)) else {
                active = false;
                continue;
            };
            let hit = Crossing { index, door };
            if !active {
                hits.push(Some(hit));
            } else if let Some(Some(previous)) = hits.last_mut() {
                if previous.door.cost > door.cost {
                    *previous = hit;
                }
            }
            active = true;
        }
        // A suppressed crossing still separates its two neighbors when
        // deciding how far a run of ordinary nodes can be trimmed.
        for item in &mut hits {
            let Some(hit) = item else {
                continue;
            };
            if hit.door.flags & NARROW == 0 {
                continue;
            }
            let p = center(hit.door);
            if area.internal.iter().any(|other| {
                other.flags & NARROW == 0
                    && segment_distance(p, xz(other.ends[0]), xz(other.ends[1])) < 0.25
            }) {
                *item = None;
            }
        }
        Ok(hits)
    }

    fn ends(&self, hit: &Crossing<'_>) -> [Point; 2] {
        let door = hit.door;
        let path_type = self.cache.params.map(|p| p.path_type);
        if matches!(
            path_type.unwrap_or(0) & 0xcf00,
            0 | 0x100 | 0x900 | 0xa00 | 0xb00
        ) {
            return door.ends.map(xz);
        }
        let [a, b] = door.ends;
        let prev = self.local(hit.index - 1);
        let next = self.local(hit.index);
        let forward = (next.z - prev.z) * (b.z - a.z) + (next.x - prev.x) * (b.x - a.x) >= 0.0;
        [
            xz(door.end(path_type, forward, false)),
            xz(door.end(path_type, !forward, true)),
        ]
    }

    fn insert(
        &self,
        hit: &Crossing<'_>,
        cursor: usize,
        limit: usize,
        out: &mut Vec<PlanNode>,
    ) -> usize {
        let [a, b] = self.ends(hit);
        let center = center(hit.door);
        let width = if (a[0] - b[0]).abs() > 1.0 || (a[1] - b[1]).abs() > 1.0 {
            0.5
        } else {
            0.25
        };
        let retain = |i: usize, radius: f32| {
            let p = xz(self.local(i));
            self.nodes[i].kind != 0
                || distance(p, center) >= f64::from(radius)
                || line_distance(p, a, b) >= width
        };
        let left_radius = distance(center, a) as f32;
        let right_radius = distance(center, b) as f32;
        let left = (cursor + 1..hit.index)
            .rev()
            .find(|&i| retain(i, left_radius))
            .unwrap_or(cursor);
        let right = (hit.index + 1..limit)
            .find(|&i| retain(i, right_radius))
            .unwrap_or(limit);
        out.extend_from_slice(&self.nodes[cursor..=left]);
        let before = xz(self.local(left));
        let ends = if squared(before, b) > squared(before, a) {
            [a, b]
        } else {
            [b, a]
        };
        let mut pair = [self.nodes[left], self.nodes[right]];
        for (i, (node, p)) in pair.iter_mut().zip(ends).enumerate() {
            let [x, z] = if self.world_space {
                transform(&self.lot.matrices[1], p)
            } else {
                p
            };
            node.position[0] = x;
            node.position[2] = z;
            node.cost = if i == 0 { 0.0 } else { hit.door.cost };
            mark(node, hit.door, 2 + i as u32);
        }
        out.extend(pair);
        right
    }
}

/// Convert internal passage runs to explicit entry and exit pairs. The
/// original path is unchanged on a failed area query.
pub(crate) fn internal_passages<W: ComponentWorld>(
    world: &W,
    lot: &LotConnectivity,
    cache: &PortalCheckCache,
    nodes: &mut Vec<PlanNode>,
    world_space: bool,
) -> Result<(), Unsupported> {
    if lot.internal_count == 0 || nodes.len() < 2 {
        return Ok(());
    }
    let trace = Trace {
        lot,
        cache,
        nodes,
        world_space,
    };
    let hits = trace.crossings(world)?;
    if hits.is_empty() {
        return Ok(());
    }
    let mut result = Vec::with_capacity(nodes.len() + hits.len());
    let mut cursor = 0;
    for (i, entry) in hits.iter().enumerate() {
        let Some(hit) = entry else {
            continue;
        };
        let limit = hits
            .get(i + 1)
            .and_then(Option::as_ref)
            .map_or(nodes.len() - 1, |next| next.index - 1);
        cursor = trace.insert(hit, cursor, limit, &mut result);
    }
    result.extend_from_slice(&nodes[cursor..]);
    *nodes = result;
    Ok(())
}
