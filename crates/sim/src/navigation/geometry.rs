use glam::Vec2;
use oh_world::lot::{LotSpec, WallSpec};

use super::{Agent, Footprint};

#[derive(Clone, Copy)]
pub(super) struct Segment(pub Vec2, pub Vec2);

impl Segment {
    pub fn bounds(self, expand: f32) -> [Vec2; 2] {
        [self.0.min(self.1) - expand, self.0.max(self.1) + expand]
    }

    fn distance_to_point(self, point: Vec2) -> f32 {
        let line = self.1 - self.0;
        let length_squared = line.length_squared();
        if length_squared == 0. {
            return point.distance_squared(self.0);
        }
        let t = ((point - self.0).dot(line) / length_squared).clamp(0., 1.);
        point.distance_squared(self.0 + line * t)
    }

    fn distance(self, other: Self) -> f32 {
        let direction = self.1 - self.0;
        let other_direction = other.1 - other.0;
        let denom = direction.perp_dot(other_direction);
        if denom != 0. {
            let delta = other.0 - self.0;
            let t = delta.perp_dot(other_direction) / denom;
            let u = delta.perp_dot(direction) / denom;
            if (0. ..=1.).contains(&t) && (0. ..=1.).contains(&u) {
                return 0.;
            }
        }
        self.distance_to_point(other.0)
            .min(self.distance_to_point(other.1))
            .min(other.distance_to_point(self.0))
            .min(other.distance_to_point(self.1))
    }

    pub fn near(self, other: Self, radius: f32) -> bool {
        let bounds = self.bounds(radius);
        let other_bounds = other.bounds(0.);
        bounds[0].cmple(other_bounds[1]).all()
            && other_bounds[0].cmple(bounds[1]).all()
            && self.distance(other) <= radius * radius
    }

    pub fn intersects(self, footprint: Footprint, radius: f32) -> bool {
        let min = Vec2::from_array(footprint.min);
        let max = Vec2::from_array(footprint.max);
        let bounds = self.bounds(radius);
        if !bounds[0].cmple(max).all() || !min.cmple(bounds[1]).all() {
            return false;
        }
        if self.0.cmpge(min).all() && self.0.cmple(max).all() {
            return true;
        }
        let a = Vec2::new(min.x, max.y);
        let b = Vec2::new(max.x, min.y);
        [Self(min, a), Self(a, max), Self(max, b), Self(b, min)]
            .into_iter()
            .any(|edge| self.near(edge, radius))
    }
}

/// A floor-crossing gap, with only its width relaxed for the diagnostic search.
pub(super) struct Wall {
    pub solid: Vec<Segment>,
    pub relaxed: Vec<Segment>,
    pub openings: Vec<Segment>,
}

impl Wall {
    pub fn new(wall: &WallSpec, cell: f32, agent: Agent, spacing: f32) -> Self {
        let metres = |vertex: [u32; 2]| Vec2::new(vertex[0] as f32, vertex[1] as f32) * cell;
        let a = metres(wall.from);
        let b = metres(wall.to);
        let length = a.distance(b);
        let mut gaps = walkable_gaps(wall, agent.height.min(wall.height));
        let spans = |gaps: &[[f32; 2]]| {
            let mut end = 0.;
            let mut solid = Vec::with_capacity(gaps.len() + 1);
            for &[left, right] in gaps {
                if left > end {
                    solid.push(Segment(a.lerp(b, end), a.lerp(b, left)));
                }
                end = end.max(right);
            }
            if end < 1. {
                solid.push(Segment(a.lerp(b, end), b));
            }
            solid
        };
        let solid = spans(&gaps);
        let openings = gaps
            .iter()
            .map(|&[left, right]| Segment(a.lerp(b, left), a.lerp(b, right)))
            .collect();
        let mut changed = false;
        for gap in &mut gaps {
            if (gap[1] - gap[0]) * length <= 2. * agent.radius {
                let center = (gap[0] + gap[1]) * 0.5;
                let half_width = (agent.radius + spacing) / length;
                *gap = [(center - half_width).max(0.), (center + half_width).min(1.)];
                changed = true;
            }
        }
        Self {
            relaxed: if changed { spans(&gaps) } else { solid.clone() },
            solid,
            openings,
        }
    }
}

fn walkable_gaps(wall: &WallSpec, clearance: f32) -> Vec<[f32; 2]> {
    let mut cuts: Vec<_> = wall.openings.iter().flat_map(|hole| hole.along).collect();
    cuts.sort_by(f32::total_cmp);
    cuts.dedup();
    let mut holes: Vec<_> = wall.openings.iter().collect();
    holes.sort_by(|a, b| a.vertical[0].total_cmp(&b.vertical[0]));
    let mut gaps: Vec<[f32; 2]> = Vec::new();
    for span in cuts.windows(2) {
        let [left, right] = [span[0], span[1]];
        let mut open_height = 0f32;
        for hole in holes.iter().take_while(|hole| hole.vertical[0] < clearance) {
            if hole.along[0] <= left && hole.along[1] >= right {
                if hole.vertical[0] > open_height {
                    break;
                }
                open_height = open_height.max(hole.vertical[1]);
            }
        }
        if open_height >= clearance {
            if let Some(previous) = gaps.last_mut().filter(|gap| gap[1] == left) {
                previous[1] = right;
            } else {
                gaps.push([left, right]);
            }
        }
    }
    gaps
}

/// Samples the same two planar triangles per cell that the terrain renderer uses.
pub(super) fn terrain(lot: &LotSpec, point: Vec2, max_slope: f32) -> Option<f32> {
    let grid = point / lot.cell_size;
    let floor = grid.floor();
    let x = (floor.x as usize).min(lot.size[0] as usize - 1);
    let z = (floor.y as usize).min(lot.size[1] as usize - 1);
    let uv = grid - Vec2::new(x as f32, z as f32);
    let stride = lot.size[0] as usize + 1;
    let i = z * stride + x;
    let heights = &lot.terrain.heights;
    let [a, b, c, d] = [
        heights[i],
        heights[i + 1],
        heights[i + stride],
        heights[i + stride + 1],
    ];
    let (height, gradient) = if uv.x + uv.y <= 1. {
        (a, Vec2::new(b - a, c - a))
    } else {
        (b + c - d, Vec2::new(d - c, d - b))
    };
    (gradient.length() <= max_slope * lot.cell_size).then(|| height + gradient.dot(uv))
}
