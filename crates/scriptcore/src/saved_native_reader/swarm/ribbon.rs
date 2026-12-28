//! Strips sampled from the local path of an effect.

use std::{collections::VecDeque, sync::Arc};

use anyhow::{ensure, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_formats::swarm::{ComponentPlacement, ParticleEffect, Ribbon};
use oh_world::particles::{ParticleDrawable, ParticlePose, ParticleRandom, RibbonQuad};

use super::emitter::dds;
use super::graph::{compose, View, IDENTITY};
use super::meta::{sample, sample_color, split, transform_point};

/// The two edges have a colour of their own; the middle keeps the base one.
const EDGE_COLOR: u32 = 1 << 1;
const EDGE_ALPHA: u32 = 1 << 2;
/// Without it the strip widens along one axis: [`ALONG_X`], [`ALONG_OWN_X`]
/// or the vertical one.
const CAMERA_STRIP: u32 = 1 << 3;
/// The curves over the length run along the strip.
const CURVE_SLIP: u32 = 1 << 4;
const ALONG_X: u32 = 1 << 5;
/// Each point keeps the X axis that the component had there.
const ALONG_OWN_X: u32 = 1 << 6;
/// Every segment turns to the camera. Without it only the first one does and
/// the others carry its side along the path without a twist.
const FACE_EACH: u32 = 1 << 7;
/// The points live in the world and not in the moving frame of the visual.
const IN_WORLD: u32 = 1 << 13;
const HOLD: u32 = 1 << 8;
/// The force carries the points along; they keep the length of a segment.
const FLOWS: u32 = 1 << 9;
const EXPLICIT_POINTS: u32 = 1;
const SUPPORTED: u32 = EXPLICIT_POINTS
    | EDGE_COLOR
    | EDGE_ALPHA
    | CAMERA_STRIP
    | CURVE_SLIP
    | ALONG_X
    | ALONG_OWN_X
    | FACE_EACH
    | HOLD
    | FLOWS
    | IN_WORLD;
/// The curves slip by one segment per tick instead of a rate of their own.
const SLIP_BY_SEGMENTS: f32 = -999.;

#[derive(Clone, Copy)]
struct Mark {
    center: [f32; 3],
    /// The X axis of the component when the point was laid.
    side: [f32; 3],
    alpha: f32,
}

impl Mark {
    fn mix(self, b: Self, t: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Self {
            center: std::array::from_fn(|i| lerp(self.center[i], b.center[i])),
            side: std::array::from_fn(|i| lerp(self.side[i], b.side[i])),
            alpha: lerp(self.alpha, b.alpha),
        }
    }
}

#[derive(Default)]
struct History {
    marks: VecDeque<Mark>,
    full: bool,
    fraction: f32,
    head: [f32; 3],
    side: [f32; 3],
}

impl History {
    fn replace(&mut self, row: &Ribbon, owner: &ParticlePose, points: &[f32]) {
        self.marks.clear();
        self.fraction = 0.;
        self.marks.extend(points.chunks_exact(3).map(|p| Mark {
            center: super::parameters::local_point(owner, [-p[0], p[2], p[1]]),
            side: self.side,
            alpha: 1.,
        }));
        let Some(head) = self.marks.front() else {
            return;
        };
        self.head = head.center;
        self.full =
            row.flags & EXPLICIT_POINTS != 0 || self.marks.len() > row.segment_count as usize;
        if !self.full {
            if let Some(tail) = self.marks.back().copied() {
                self.marks.push_back(tail);
            }
        }
    }

    fn update(&mut self, row: &Ribbon, center: [f32; 3], dt: f32) {
        self.lay(row, center, dt);
        if row.flags & FLOWS != 0 {
            self.flow(row, dt);
        }
    }

    /// The force moves every point; each one then follows the point before it
    /// at the length of a segment. The head stays with the component.
    fn flow(&mut self, row: &Ribbon, dt: f32) {
        let [x, y, z] = row.directional_force;
        let step = [-x, z, y].map(|v| v * dt);
        for mark in &mut self.marks {
            mark.center = std::array::from_fn(|i| mark.center[i] + step[i]);
        }
        // The last mark repeats the one before it until the strip is full.
        let laid = self.marks.len() - usize::from(!self.full);
        for i in 1..laid {
            let before = self.marks[i - 1].center;
            let away = sub(self.marks[i].center, before);
            let stretch = row.segment_length / (dot(away).sqrt() + 1e-6);
            self.marks[i].center = std::array::from_fn(|k| before[k] + away[k] * stretch);
        }
        if !self.full {
            self.marks[laid].center = self.marks[laid - 1].center;
        }
        let lead = dot(sub(self.head, self.marks[0].center)).sqrt();
        self.fraction = (lead / row.segment_length).min(1.);
    }

    fn lay(&mut self, row: &Ribbon, center: [f32; 3], dt: f32) {
        self.head = center;
        let current = Mark {
            center,
            side: self.side,
            alpha: 1.,
        };
        if self.marks.is_empty() {
            self.marks.extend([current; 2]);
            return;
        }
        for old in &mut self.marks {
            old.alpha = (old.alpha - row.alpha_decay * 30. * dt).max(0.);
        }
        let delta = sub(center, self.marks[0].center);
        let distance = dot(delta).sqrt();
        // One new sample per tick even when the source travels several
        // segment lengths. The last slot retains the initial duplicate.
        if distance >= row.segment_length {
            if self.marks.len() > row.segment_count as usize {
                self.marks.pop_back();
                self.full = true;
            }
            self.marks.push_front(current);
            self.fraction = 0.;
        } else {
            self.fraction = distance / row.segment_length;
        }
    }

    fn sample(&self, index: usize) -> Mark {
        if index == 0 {
            return Mark {
                center: self.head,
                side: self.side,
                alpha: 1.,
            };
        }
        self.marks[index].mix(self.marks[index - 1], self.fraction)
    }

    fn length_factor(&self, i: usize) -> f32 {
        let n = self.marks.len() - 1;
        if n == 1 || self.full {
            i as f32 / n as f32
        } else {
            (i as f32 / ((n - 1) as f32 + self.fraction)).min(1.)
        }
    }
}

pub(super) struct Trail {
    effect: Arc<ParticleEffect>,
    index: usize,
    controls: super::parameters::Controls,
    points: Option<Box<[f32]>>,
    history: History,
    active: bool,
    lifetime: Option<f32>,
    age: f32,
    slip: f32,
    curve_slip: f32,
    size: f32,
    alpha: f32,
    owner: ParticlePose,
    forward: [f32; 3],
    lod: [f32; 3],
}

/// The longest the row lasts, or `None` if only a stop ends it.
pub(super) fn lifespan(row: &oh_formats::swarm::Ribbon) -> Option<f32> {
    (row.flags & HOLD == 0).then_some(row.lifetime[1])
}

impl Trail {
    pub(super) fn new(
        effect: Arc<ParticleEffect>,
        index: usize,
        placement: &ComponentPlacement,
    ) -> Result<Self> {
        let row = &effect.ribbons[index];
        ensure!(
            row.flags & !SUPPORTED == 0
                && row.directional_force.iter().all(|v| v.is_finite())
                && row.wind == 0.
                && row.gravity == 0.
                && row.emit_color_map == u64::MAX
                && row.force_map == u64::MAX,
            "unsupported ribbon motion or maps"
        );
        ensure!(
            row.segment_count > 0
                && row.segment_length.is_finite()
                && row.segment_length > 0.
                && row.lifetime.iter().all(|v| v.is_finite() && *v > 0.),
            "invalid ribbon length or lifetime"
        );
        ensure!(
            placement.flags & !(8 | 16 | 32) == 0
                && placement.app_flags_mask == 0
                && placement.time_scale == 1.
                && placement.size_scale[0] == placement.size_scale[1]
                && placement.alpha_scale[0] == placement.alpha_scale[1],
            "unsupported ribbon placement modifiers"
        );
        Ok(Self {
            effect,
            index,
            controls: Default::default(),
            points: None,
            history: History::default(),
            active: false,
            lifetime: None,
            age: 0.,
            slip: 0.,
            curve_slip: 0.,
            size: placement.size_scale[0],
            alpha: placement.alpha_scale[0],
            owner: IDENTITY,
            forward: [0.; 3],
            lod: [1.; 3],
        })
    }

    pub(super) fn floats(&mut self, id: i32, values: &[f32]) {
        match (id, values) {
            (2, [scale, ..]) => self.controls.size = *scale,
            (5 | 6, _) => self.controls.floats(id, values, 0),
            (14, _) => self.points = Some(values.into()),
            _ => {}
        }
    }

    pub(super) fn start(&mut self, rng: &mut ParticleRandom) {
        self.lifetime
            .get_or_insert_with(|| rng.uniform(self.effect.ribbons[self.index].lifetime));
        self.active = true;
    }

    pub(super) fn stop(&mut self) {
        self.active = false;
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn advance(
        &mut self,
        seconds: f32,
        owner: ParticlePose,
        local: ParticlePose,
        view: View,
        lod: [f32; 3],
    ) {
        if !self.active {
            return;
        }
        let Some(lifetime) = self.lifetime else {
            return;
        };
        let row = &self.effect.ribbons[self.index];
        self.age += seconds;
        if self.age > lifetime {
            if row.flags & HOLD == 0 {
                self.stop();
                return;
            }
            self.age = lifetime;
        }
        let (owner, local) = if row.flags & IN_WORLD != 0 {
            (IDENTITY, compose(owner, local))
        } else {
            (owner, local)
        };
        self.owner = owner;
        self.forward = view.forward;
        self.lod = lod;
        // The own X axis of the component is taken as it is in the frame that
        // the points live in, even if that frame is turned.
        self.history.side = split(&local).0.map(|r| -r[0]);
        if row.flags & CURVE_SLIP != 0 && !self.history.marks.is_empty() {
            let rate = if row.slip_curve_speed == SLIP_BY_SEGMENTS {
                1. / self.history.marks.len() as f32
            } else {
                row.slip_curve_speed % 1.
            };
            self.curve_slip += rate * 30. * seconds;
            if self.curve_slip >= 1. {
                self.curve_slip %= 1.;
            }
        }
        self.slip += row.slip_uv_speed * 30. / row.segment_count as f32 * seconds;
        if let Some(points) = self.points.take() {
            self.history.replace(row, &owner, &points);
        } else if row.flags & EXPLICIT_POINTS == 0 {
            self.history.update(row, local.map(|r| r[3]), seconds);
        }
    }

    pub(super) fn visit<'a>(
        &'a self,
        source: &'a Arc<LoadedParticleEffect>,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        if !self.active || self.history.marks.len() < 2 {
            return;
        }
        let Some(lifetime) = self.lifetime else {
            return;
        };
        let row = &self.effect.ribbons[self.index];
        let phase = self.age / lifetime;
        let color = sample_color(&row.color, phase);
        let alpha = self.alpha * self.lod[2] * tint[3] * self.controls.alpha;
        let middle = sample(&row.alpha, phase, 1.);
        let split_edges = row.flags & (EDGE_COLOR | EDGE_ALPHA) != 0;
        let edge_color = if row.flags & EDGE_COLOR != 0 {
            sample_color(&row.edge_color, phase)
        } else {
            color
        };
        let edge_alpha = if row.flags & EDGE_ALPHA != 0 {
            sample(&row.edge_alpha, phase, 1.)
        } else {
            middle
        };
        let scale = split(&self.owner).1 * self.size * self.lod[1] * self.controls.size;
        let center = |i| transform_point(&self.owner, self.history.sample(i).center);
        let points = self
            .history
            .marks
            .iter()
            .map(|m| m.center)
            .chain([self.history.head]);
        let Some(bounds) = super::graph::bounds_center(points) else {
            return;
        };
        let sort_center = transform_point(&self.owner, bounds);
        let n = self.history.marks.len() - 1;
        let mut prev: Option<Rung> = None;
        let mut current = center(0);
        let mut side = [0.; 3];
        for i in 0..=n {
            let next = center((i + 1).min(n));
            if row.flags & CAMERA_STRIP == 0 {
                side = if row.flags & ALONG_X != 0 {
                    [-1., 0., 0.]
                } else if row.flags & ALONG_OWN_X != 0 {
                    self.history.sample(i).side
                } else {
                    [0., 1., 0.]
                };
            } else if i < n {
                let delta = sub(next, current);
                if dot(delta) > 0. {
                    side = if i == 0 || row.flags & FACE_EACH != 0 {
                        normalize(cross(
                            self.forward,
                            if i == 0 { delta } else { normalize(delta) },
                        ))
                    } else {
                        carried(side, normalize(delta))
                    };
                }
            }
            let t = self.history.length_factor(i);
            // Taper and fade keep the plain length.
            let slipped = slipped(t, self.curve_slip);
            let offset = sample(&row.offset, slipped, 0.);
            let half = 0.5 * scale * sample(&row.width, slipped, 1.) * (1. - row.taper * t);
            // The texture starts at the far edge of a strip along an axis.
            let half = if row.flags & CAMERA_STRIP == 0 {
                -half
            } else {
                half
            };
            let across = [offset - half, offset, offset + half]
                .map(|w| std::array::from_fn(|axis| current[axis] + w * side[axis]));
            let length_color = sample_color(&row.length_color, slipped);
            let end = match i {
                0 => sample(&row.start_edge_alpha, phase, 1.),
                _ if i == n => sample(&row.end_edge_alpha, phase, 1.),
                _ => 1.,
            };
            let length_alpha = alpha
                * end
                * self.history.sample(i).alpha
                * (1. - row.fade * t)
                * sample(&row.length_alpha, slipped, 1.);
            let rgba = |color: [f32; 3], alpha: f32| -> [f32; 4] {
                let channel =
                    |i: usize| tint[i] * color[i] * length_color[i] * self.controls.color[i];
                let alpha = (length_alpha * alpha).clamp(0., 1.);
                [channel(0), channel(1), channel(2), alpha]
            };
            let rung = Rung {
                center: current,
                across,
                middle: rgba(color, middle),
                edges: rgba(edge_color, edge_alpha),
            };
            if let Some(start) = &prev {
                if start.center != current {
                    let (u0, u1) = uv(row, i - 1, self.slip);
                    let mut quad = |[a, b]: [usize; 2], [v0, v1]: [f32; 2], colors| {
                        visit(
                            source,
                            ParticleDrawable {
                                batch_id: -1,
                                override_set: None,
                                sort_center,
                                position: std::array::from_fn(|axis| {
                                    (start.center[axis] + current[axis]) * 0.5
                                }),
                                rgba: start.middle,
                                size: [0.; 2],
                                rotation: 0.,
                                uv: [[u0, v0], [u1, v1]],
                                velocity: [0.; 3],
                                velocity_stretch: 0.,
                                emitter_axes: [[0.; 3]; 2],
                                align_mode: 0,
                                texture: dds(row.draw.primary),
                                model: None,
                                ribbon: Some(RibbonQuad {
                                    corners: [
                                        start.across[a],
                                        start.across[b],
                                        rung.across[a],
                                        rung.across[b],
                                    ],
                                    colors,
                                }),
                                draw: &row.draw,
                            },
                        );
                    };
                    if split_edges {
                        let [a, b, c, d] = [start.edges, start.middle, rung.edges, rung.middle];
                        quad([0, 1], [0., 0.5], [a, b, c, d]);
                        quad([1, 2], [0.5, 1.], [b, a, d, c]);
                    } else {
                        let [a, b] = [start.middle, rung.middle];
                        quad([0, 2], [0., 1.], [a, a, b, b]);
                    }
                }
            }
            prev = Some(rung);
            current = next;
        }
    }
}

/// The strip at one of its points.
struct Rung {
    center: [f32; 3],
    /// One edge, the middle and the other edge.
    across: [[f32; 3]; 3],
    middle: [f32; 4],
    edges: [f32; 4],
}

/// The place on the curves over the length once they have slipped.
fn slipped(t: f32, slip: f32) -> f32 {
    let t = t - slip;
    if t < 0. {
        t + 1.
    } else if t > 1. {
        t - 1.
    } else {
        t
    }
}

fn uv(row: &Ribbon, index: usize, slip: f32) -> (f32, f32) {
    let count = if row.tile_uv > 0 {
        row.tile_uv
    } else {
        row.segment_count
    };
    let step = row.uv_repeat / count as f32;
    let start = (index % count as usize) as f32 * step + slip;
    (start, start + step)
}

fn dot(v: [f32; 3]) -> f32 {
    v.iter().map(|x| x * x).sum()
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

/// The part of `side` across a segment that runs along `ahead`.
fn carried(side: [f32; 3], ahead: [f32; 3]) -> [f32; 3] {
    normalize(cross(normalize(cross(ahead, side)), ahead))
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let inv = 1. / (dot(v) + 1e-8).sqrt();
    v.map(|x| x * inv)
}

fn cross([x, y, z]: [f32; 3], [a, b, c]: [f32; 3]) -> [f32; 3] {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

#[cfg(test)]
mod tests;
