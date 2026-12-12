//! Adjust walking nodes at lot edges.

use super::{
    delta, dot, intersection, offset, set_xz, unit, xz, LotView, PlanNode, Unsupported, Xz,
};

const MARGIN: f32 = 0.499;

pub(super) trait BoundaryWorld {
    fn near(&self, p: Xz, margin: f32) -> Result<Option<&LotView>, Unsupported>;
    fn sidewalk(&self, point: Xz) -> Result<bool, Unsupported>;
    fn probe(&self, from: Xz, to: Xz) -> Result<bool, Unsupported>;
    fn clear_edge(&self, lot: Option<u64>, from: Xz, to: Xz) -> Result<bool, Unsupported>;
}

pub(super) fn within(lot: &LotView, [x, z]: Xz, margin: f32) -> bool {
    let p = lot.local([x, 0.0, z]);
    if margin == 0.0 {
        return lot.contains(p);
    }
    let [width, depth] = lot.dimensions();
    p.x > -margin && p.z > -margin && p.x < width + margin && p.z < depth + margin
}

fn crossing(lot: &LotView, inside: &PlanNode, outside: &PlanNode) -> Option<PlanNode> {
    let corners = lot.corners();
    let mut last = corners[3];
    for corner in corners {
        if let Some(hit) = intersection(xz(inside), xz(outside), last, corner) {
            let v = delta(hit, xz(outside));
            if dot(v, v) > 0.05 * 0.05 {
                let mut inserted = *outside;
                set_xz(&mut inserted, offset(hit, unit(v), 0.05));
                inserted.flags |= 0x10;
                inserted.kind = 0;
                return Some(inserted);
            }
        }
        last = corner;
    }
    None
}

fn ordinary(n: &PlanNode) -> bool {
    matches!(n.kind, 0 | 8 | 9)
}

fn insert_crossings(
    world: &impl BoundaryWorld,
    nodes: &mut Vec<PlanNode>,
) -> Result<(), Unsupported> {
    let mut previous = world.near(xz(&nodes[0]), 0.0)?;
    let mut i = 1;
    while i < nodes.len() {
        let a = &nodes[i - 1];
        let b = &nodes[i];
        let current = world.near(xz(b), 0.0)?;
        if ordinary(a) && ordinary(b) {
            let extra = match (previous, current) {
                (Some(lot), None) => crossing(lot, a, b),
                (None, Some(lot)) => crossing(lot, b, a),
                _ => None,
            };
            if let Some(extra) = extra {
                nodes.insert(i, extra);
                i += 1;
            }
        }
        previous = current;
        i += 1;
    }
    Ok(())
}

fn adjust(
    world: &impl BoundaryWorld,
    lot: &LotView,
    at: Xz,
    neighbors: Option<[Xz; 2]>,
) -> Result<Xz, Unsupported> {
    let local = lot.local([at[0], 0.0, at[1]]);
    let p = [local.x, local.z];
    let [w, d] = lot.dimensions();
    let outside = |v: f32, size: f32, shift: f32| {
        if v < 0.1 {
            -shift
        } else if v > size - 0.1 {
            size + shift
        } else {
            v
        }
    };
    let target = |shift| lot.world_xz([outside(p[0], w, shift), outside(p[1], d, shift)]);
    let (id, shift) = if let Some([prev, next]) = neighbors {
        let [dx, dz] = delta(lot.world_xz(prev), lot.world_xz(next));
        let forward = if p[1] < 0.1 {
            dx < 0.0
        } else if p[1] > d - 0.1 {
            dx > 0.0
        } else if p[0] < 0.1 {
            dz > 0.0
        } else {
            p[0] > w - 0.1 && dz < 0.0
        };
        let open = world.probe(target(0.5), target(1.5))?;
        let shift = match (forward, open) {
            (true, true) => 1.25,
            (false, true) => 0.5,
            (true, false) => 0.75,
            (false, false) => 0.25,
        };
        (None, shift)
    } else {
        (Some(lot.id), 0.25)
    };
    let moved = target(shift);
    Ok(if world.clear_edge(id, at, moved)? {
        moved
    } else {
        at
    })
}

pub(super) fn prepare(
    world: &impl BoundaryWorld,
    nodes: &mut Vec<PlanNode>,
) -> Result<(), Unsupported> {
    if nodes.is_empty() {
        return Ok(());
    }
    insert_crossings(world, nodes)?;
    let mut active = world.near(xz(&nodes[0]), MARGIN)?;
    for i in 1..nodes.len() - 1 {
        let p = xz(&nodes[i]);
        let pavement = nodes[i - 1..=i + 1].iter().all(ordinary) && world.sidewalk(p)?;
        if active.is_none() {
            active = world.near(p, MARGIN)?;
            if active.is_some() && pavement {
                nodes[i].kind = 10;
            }
        }
        let Some(lot) = active.filter(|_| nodes[i].level == 0) else {
            continue;
        };
        let local = lot.local(nodes[i].position);
        let limit = lot.dimensions();
        if local.x < -MARGIN
            || local.z < -MARGIN
            || local.x > limit[0] + MARGIN
            || local.z > limit[1] + MARGIN
        {
            active = None;
            if pavement {
                nodes[i - 1].kind = 10;
            }
            continue;
        }
        let neighbors = pavement.then(|| [xz(&nodes[i - 1]), xz(&nodes[i + 1])]);
        set_xz(&mut nodes[i], adjust(world, lot, p, neighbors)?);
    }
    Ok(())
}
