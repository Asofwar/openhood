//! Sample the route surface and retain significant changes in elevation.

use super::water::{self, WaterWorld};
use super::{point, xz, PlanNode, PlanPoint, Unsupported};

#[cfg(test)]
mod tests;

const MAX_PROBES: usize = 2048;
const TOLERANCE: f32 = 1.0 / 65536.0;
const HEIGHT_ERROR: f32 = 0.0625;

pub(crate) trait SurfaceWorld: WaterWorld {
    fn basement(&self, p: PlanPoint) -> Result<bool, Unsupported>;
    fn special_lot(&self, p: PlanPoint) -> Result<bool, Unsupported>;
}

struct Query<'a, W> {
    world: &'a W,
    sea: f32,
    depth: f32,
    ponds: bool,
}

impl<W: SurfaceWorld> Query<'_, W> {
    fn original(&mut self, node: &PlanNode, adjust: bool) -> Result<f32, Unsupported> {
        let p = point(xz(node), i32::from(node.level));
        if node.flags & 0x1080 != 0 {
            let floor = self.world.water_floor(p, true, false)?;
            return Ok(floor.max(self.sea - self.depth));
        }
        if node.flags & 0x600 != 0 {
            self.ponds = true;
            return Ok(self
                .world
                .water_surface(p, node.flags & 0x100 == 0, true)?
                .0);
        }
        if !adjust || (p.level < 0 && self.world.basement(p)?) {
            return self.world.water_floor(p, true, false);
        }
        let (height, pond) = self.world.water_surface(p, node.flags & 0x900 == 0, true)?;
        self.ponds |= pond;
        Ok(height)
    }

    fn between(&self, p: PlanPoint, flags: u16, long: bool) -> Result<f32, Unsupported> {
        if long && flags & 0x600 != 0 {
            water::pond_kind(self.world, p)?;
        }
        let (height, _) = self
            .world
            .water_surface(p, flags & 0x900 == 0, self.ponds)?;
        if flags & 0x1080 != 0 {
            let mut ground = 0.0;
            let class = water::water_kind(
                self.world,
                p,
                self.depth,
                self.sea,
                false,
                Some(&mut ground),
                false,
            )?;
            if class & 0x1980 != 0 {
                return Ok(ground);
            }
        }
        Ok(height)
    }
}

#[derive(Clone, Copy)]
struct Sample {
    owner: usize,
    position: [f32; 3],
    kind: u32,
    keep: bool,
    original: bool,
}

impl Sample {
    fn node(index: usize, node: &PlanNode) -> Self {
        Self {
            owner: index,
            position: node.position,
            kind: node.kind,
            keep: true,
            original: true,
        }
    }

    fn emit(&self, original: &[PlanNode], out: &mut Vec<PlanNode>) {
        if !self.keep {
            return;
        }
        let source = original[self.owner];
        out.push(if self.original {
            source
        } else {
            PlanNode {
                position: self.position,
                kind: self.kind,
                level: source.level,
                flags: source.flags & 0x1f80 | 2,
                height: source.height,
                cost: source.cost,
                weight: source.weight,
                tag: source.tag,
                ..PlanNode::default()
            }
        });
    }

    fn incoming_kind(&self, from: u32) -> u32 {
        match self.kind {
            2 | 7 | 8 | 9 => 0,
            1 if from != 1 => 0,
            kind => kind,
        }
    }
}

/// Pending spans are consumed from left to right. Each inserted sample keeps
/// the index of the original endpoint whose movement metadata it inherits.
struct Refinement<'a> {
    original: &'a [PlanNode],
    pending: Vec<Sample>,
    probes: usize,
}

impl Refinement<'_> {
    fn divide(
        &mut self,
        query: &Query<'_, impl SurfaceWorld>,
        a: &mut Sample,
        b: Sample,
    ) -> Result<bool, Unsupported> {
        let from = &self.original[a.owner];
        let to = &self.original[b.owner];
        if a.kind == 2 || b.kind == 3 || from.level != to.level {
            return Ok(false);
        }
        let diff = std::array::from_fn::<_, 3, _>(|i| b.position[i] - a.position[i]);
        let [dx, dy, dz] = diff.map(|v| v * v);
        let sq = dz + dy + dx;
        if sq <= 1.0 + TOLERANCE || dx + dz < 0.05 * 0.05 {
            return Ok(false);
        }
        if !sq.is_finite() {
            return Err(Unsupported);
        }
        let at = |p: [f32; 3]| point([p[0], p[2]], i32::from(to.level));
        if query.world.special_lot(at(a.position))? || (from.flags ^ to.flags) & 0x800 != 0 {
            return Ok(false);
        }
        let long = sq > 4.0 + TOLERANCE;
        let length = sq.sqrt();
        let mut step = length * 0.5;
        if long {
            while step >= 2.0 - TOLERANCE {
                step *= 0.5;
            }
        }
        let increment = diff.map(|v| v * (step / length));
        let mut pos = std::array::from_fn(|i| a.position[i] + increment[i]);
        let mut distance = step;
        let start = self.pending.len();
        let kind = b.incoming_kind(a.kind);
        let flags = if long { to.flags } else { from.flags };
        loop {
            let y = query.between(at(pos), flags, long)?;
            let keep = (pos[1] - y).abs() > HEIGHT_ERROR;
            if !long && !keep {
                return Ok(false);
            }
            self.probes += 1;
            if self.probes > MAX_PROBES {
                return Ok(false);
            }
            if !long && (!matches!(a.kind, 6 | 7) || (!b.keep && !matches!(b.kind, 6 | 7))) {
                a.keep = true;
            }
            self.pending.push(Sample {
                owner: b.owner,
                position: [pos[0], y, pos[2]],
                kind,
                keep,
                original: false,
            });
            distance += step;
            if !long || distance >= length - 1.0 {
                break;
            }
            for i in 0..3 {
                pos[i] += increment[i];
            }
        }
        self.pending.push(b);
        self.pending[start..].reverse();
        Ok(true)
    }
}

/// The probe limit is a failed postprocessing pass, not an unavailable query.
pub(super) fn apply(
    world: &impl SurfaceWorld,
    nodes: &mut Vec<PlanNode>,
    sea: f32,
    depth: f32,
    adjust: bool,
) -> Result<bool, Unsupported> {
    let mut query = Query {
        world,
        sea,
        depth,
        ponds: false,
    };
    for node in nodes.iter_mut() {
        node.position[1] = query.original(node, adjust)?;
    }
    if nodes.len() < 2 {
        return Ok(true);
    }
    let mut search = Refinement {
        original: nodes,
        pending: Vec::new(),
        probes: 0,
    };
    let mut out = Vec::with_capacity(nodes.len());
    let mut left = Sample::node(0, &nodes[0]);
    for (i, node) in nodes.iter().enumerate().skip(1) {
        search.pending.push(Sample::node(i, node));
        while let Some(right) = search.pending.pop() {
            if search.divide(&query, &mut left, right)? {
                continue;
            }
            if search.probes > MAX_PROBES {
                return Ok(false);
            }
            left.emit(nodes, &mut out);
            left = right;
        }
    }
    left.emit(nodes, &mut out);
    *nodes = out;
    Ok(true)
}
