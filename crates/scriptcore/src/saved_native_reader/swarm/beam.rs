//! Kind 15 draws a strip along a cubic between two independent frames.

use std::sync::Arc;

use anyhow::{ensure, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_formats::swarm::{ComponentPlacement, ParticleEffect, Sprite};
use oh_world::particles::{ParticleDrawable, ParticlePose, ParticleRandom, RibbonQuad};

use super::{
    emitter::dds,
    graph::{View, IDENTITY},
    meta::{rotate, sample, sample_color, split, transform_point},
    parameters::{local_point, Controls},
};

type Point = [f32; 3];

fn world([x, y, z]: Point) -> Point {
    [-x, z, y]
}

fn cross([x, y, z]: Point, [u, v, w]: Point) -> Point {
    [y * w - z * v, z * u - x * w, x * v - y * u]
}

fn unit(v: Point) -> (Point, f32) {
    let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length == 0. {
        return ([0.; 3], 0.);
    }
    (v.map(|x| x / length), length)
}

struct Curve {
    start: Point,
    end: Point,
    direction: Point,
    tangents: [Point; 2],
}

impl Curve {
    fn new(start: Point, end: Point, row: &Sprite, roll: [f32; 2]) -> Option<Self> {
        let (direction, length) = unit(std::array::from_fn(|i| end[i] - start[i]));
        if length == 0. || !length.is_finite() {
            return None;
        }
        let (mut right, width) = unit(cross(direction, [0., 1., 0.]));
        if width == 0. {
            right = [-1., 0., 0.];
        }
        let up = cross(right, direction);
        let p = &row.parameters;
        let tangents = std::array::from_fn(|end| {
            let (sin, cos) = p[end].sin_cos();
            let (roll_sin, roll_cos) = roll[end].sin_cos();
            std::array::from_fn(|i| {
                let transverse = roll_cos * up[i] + roll_sin * right[i];
                length * p[2 + end] * (cos * direction[i] + sin * transverse)
            })
        });
        Some(Self {
            start,
            end,
            direction,
            tangents,
        })
    }

    fn at(&self, t: f32) -> Point {
        let a = t * (1. - t) * (1. - t);
        let b = t * t * (t - 1.);
        let blend = t * t * (3. - 2. * t);
        std::array::from_fn(|i| {
            self.start[i] * (1. - blend)
                + self.end[i] * blend
                + a * self.tangents[0][i]
                + b * self.tangents[1][i]
        })
    }
}

pub(super) struct Beam {
    effect: Arc<ParticleEffect>,
    index: usize,
    active: bool,
    fading: bool,
    age: f32,
    fade: f32,
    owner: ParticlePose,
    placement: ParticlePose,
    forward: Point,
    roll: [f32; 2],
    twist: [f32; 2],
    roll_timer: f32,
    noise_timer: f32,
    noise: ParticleRandom,
    start: Option<Point>,
    target: Option<Point>,
    size: f32,
    alpha: f32,
    lod: [f32; 3],
    controls: Controls,
}

/// How long the row lasts at its own speed, or `None` if only a stop ends it.
pub(super) fn lifespan(row: &oh_formats::swarm::Sprite) -> Option<f32> {
    let fade = if row.scalars[3] > 0. {
        row.scalars[3].recip()
    } else {
        0.
    };
    (row.short != 0 && row.flags & 1 == 0).then(|| f32::from(row.short) * row.value + fade)
}

impl Beam {
    pub(super) fn new(
        effect: Arc<ParticleEffect>,
        index: usize,
        placement: &ComponentPlacement,
    ) -> Result<Self> {
        let row = &effect.beams[index];
        ensure!(
            (1..=u32::from(u16::MAX)).contains(&row.words[0])
                && row.value.is_finite()
                && row.value > 0.,
            "invalid beam subdivision or duration"
        );
        ensure!(
            row.words[1] == 0 && row.flags & !1 == 0,
            "unsupported beam flags or subdivision"
        );
        ensure!(
            placement.flags & !(8 | 16 | 32) == 0
                && placement.app_flags_mask == 0
                && placement.selection_group == 0
                && placement.size_scale[0] == placement.size_scale[1]
                && placement.alpha_scale[0] == placement.alpha_scale[1],
            "unsupported beam placement modifiers"
        );
        Ok(Self {
            effect,
            index,
            active: false,
            fading: false,
            age: 0.,
            fade: 0.,
            owner: IDENTITY,
            placement: IDENTITY,
            forward: [0.; 3],
            roll: [0.; 2],
            twist: [0.; 2],
            roll_timer: 1.,
            noise_timer: 1.,
            noise: ParticleRandom::new(1),
            start: None,
            target: None,
            size: placement.size_scale[0],
            alpha: placement.alpha_scale[0],
            lod: [1.; 3],
            controls: Controls::default(),
        })
    }

    pub(super) fn floats(&mut self, id: i32, values: &[f32]) {
        match (id, values) {
            (2, [scale, ..]) => self.controls.size = *scale,
            (5 | 6, _) => self.controls.floats(id, values, 0),
            (8, [x, y, z, ..]) => self.set_target(world([*x, *y, *z])),
            (14, [x, y, z, u, v, w, ..]) => {
                self.start = Some(world([*x, *y, *z]));
                self.set_target(world([*u, *v, *w]));
            }
            _ => {}
        }
    }

    pub(super) fn set_target(&mut self, target: Point) {
        self.target = Some(target);
    }

    pub(super) fn start(&mut self) {
        self.age = 0.;
        self.twist = [0.; 2];
        self.roll = [0.; 2];
        self.roll_timer = 1.;
        self.noise_timer = 1.;
        self.noise = ParticleRandom::new(1);
        self.active = true;
        self.fading = false;
        self.fade = if self.effect.beams[self.index].scalars[2] > 0. {
            0.
        } else {
            1.
        };
    }

    /// A hard start shows the full beam at once, unless its cycles would be
    /// over by then.
    pub(super) fn start_hard(&mut self) {
        let row = &self.effect.beams[self.index];
        if row.short != 0 && row.flags & 1 == 0 {
            return;
        }
        self.start();
        self.fade = 1.;
    }

    pub(super) fn stop(&mut self, hard: bool) {
        self.fading = self.active && !hard && self.effect.beams[self.index].scalars[3] > 0.;
        self.active = self.fading;
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn advance(
        &mut self,
        dt: f32,
        owner: ParticlePose,
        placement: ParticlePose,
        view: View,
        lod: [f32; 3],
        rng: &mut ParticleRandom,
    ) {
        if !self.active || dt < 0. {
            return;
        }
        let row = &self.effect.beams[self.index];
        self.owner = owner;
        self.placement = placement;
        self.forward = view.forward;
        self.lod = lod;
        if self.fading {
            self.fade = (self.fade - dt * row.scalars[3]).max(0.);
            if self.fade == 0. {
                self.active = false;
                return;
            }
        } else {
            self.fade = (self.fade + dt * row.scalars[2]).min(1.);
        }
        let p = &row.parameters;
        self.roll_timer -= dt * p[10];
        if self.roll_timer < 0. {
            self.roll[0] = rng.uniform([0., p[11]]);
            self.roll[1] = if p[12] < 0. {
                self.roll[0]
            } else {
                rng.uniform([0., p[12]])
            };
            self.roll_timer = self.roll_timer.rem_euclid(1.);
        }
        self.noise_timer -= dt * p[14];
        if self.noise_timer < 0. {
            self.noise.signed();
            self.noise_timer = self.noise_timer.rem_euclid(1.);
        }
        for (i, phase) in self.twist.iter_mut().enumerate() {
            *phase = (*phase + dt * p[5 + 3 * i]).rem_euclid(1.);
        }
        self.age += dt;
        let total = f32::from(row.short) * row.value;
        if row.short != 0 && self.age >= total {
            if row.flags & 1 != 0 {
                self.age = total;
            } else if !self.fading {
                self.stop(false);
            }
        }
    }

    pub(super) fn visit<'a>(
        &'a self,
        source: &'a Arc<LoadedParticleEffect>,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        if !self.active {
            return;
        }
        let row = &self.effect.beams[self.index];
        let [a, b] = row
            .vectors
            .map(|p| transform_point(&self.placement, world(p)));
        let start = self.start.map_or(a, |p| local_point(&self.owner, p));
        let end = self.target.map_or(b, |p| local_point(&self.owner, p));
        let roll = std::array::from_fn(|i| {
            self.roll[i] + row.parameters[4 + 3 * i] + self.twist[i] * row.parameters[6 + 3 * i]
        });
        let Some(curve) = Curve::new(start, end, row, roll) else {
            return;
        };
        let phase = if row.short > 0
            && row.flags & 1 != 0
            && self.age >= f32::from(row.short) * row.value
        {
            1.
        } else {
            (self.age / row.value).fract()
        };
        let color = sample_color(&row.color, phase);
        let [r, g, b] = std::array::from_fn(|i| tint[i] * self.controls.color[i] * color[i]);
        let alpha = tint[3]
            * self.alpha
            * self.controls.alpha
            * self.lod[2]
            * self.fade
            * sample(&row.second_curve, phase, 1.);
        let rgba = [r, g, b, alpha];
        let half = 0.5
            * self.size
            * self.controls.size
            * self.lod[1]
            * split(&self.owner).1
            * sample(&row.curve, phase, 1.);
        let side = unit(cross(
            self.forward,
            rotate(&split(&self.owner).0, curve.direction),
        ))
        .0;
        let edge =
            |point: Point| [-half, half].map(|w| std::array::from_fn(|i| point[i] + w * side[i]));
        let midpoint = |a: Point, b: Point| std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
        let sort_center = transform_point(&self.owner, midpoint(start, end));
        // A frame can be visited repeatedly. Noise advances on ticks only.
        let mut noise = self.noise.clone();
        let mut point = |t| {
            let p = curve.at(t);
            let offset = world(std::array::from_fn(|_| noise.signed() * row.parameters[13]));
            transform_point(&self.owner, std::array::from_fn(|i| p[i] + offset[i]))
        };
        let mut previous = point(0.);
        let mut u = -phase * row.scalars[0];
        for i in 1..=row.words[0] {
            let t = i as f32 / row.words[0] as f32;
            let current = point(t);
            let [a, b] = edge(previous);
            let [c, d] = edge(current);
            let next_u = t * row.scalars[1] - phase * row.scalars[0];
            visit(
                source,
                ParticleDrawable {
                    decal: false,
                    batch_id: -1,
                    override_set: Some(row.trailing),
                    sort_center,
                    position: midpoint(previous, current),
                    rgba,
                    size: [0.; 2],
                    rotation: 0.,
                    uv: [[u, 0.], [next_u, 1.]],
                    velocity: [0.; 3],
                    velocity_stretch: 0.,
                    emitter_axes: [[0.; 3]; 2],
                    align_mode: 0,
                    texture: dds(row.draw.primary),
                    model: None,
                    ribbon: Some(RibbonQuad {
                        corners: [a, b, c, d],
                        colors: [rgba; 4],
                    }),
                    draw: &row.draw,
                },
            );
            previous = current;
            u = next_u;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        graph::{tests::TestHost, Graph},
        meta::tests::{effect_with, placement},
    };
    use super::*;
    use oh_audio::ObjectSounds;
    use oh_formats::swarm::{CommandTarget, ParticleDraw, VisualCommand};

    fn source() -> Arc<LoadedParticleEffect> {
        let mut effect = effect_with(Vec::new(), Vec::new());
        let mut parameters = [0.; 15];
        parameters[..4].copy_from_slice(&[-1., 1., 1., 1.]);
        effect.beams.push(Sprite {
            flags: 0,
            words: [2, 0],
            value: 1.,
            short: 0,
            curve: vec![0.5],
            color: Vec::new(),
            second_curve: vec![1.],
            scalars: [0., 4., 0., 2.],
            vectors: [[0.; 3]; 2],
            parameters,
            draw: ParticleDraw {
                primary: 1,
                secondary: 0,
                format: 0,
                mode: 0,
                mode_word: None,
                mode_byte: None,
                flags: 0,
                buffer: 0,
                layer: 0,
                sort_offset: 0.,
            },
            trailing: 3,
        });
        effect.commands.push(VisualCommand {
            target: CommandTarget::Beam(0),
            placement: ComponentPlacement {
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
        });
        Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        })
    }

    #[test]
    fn second_frame_moves_the_end_without_moving_the_source() -> Result<()> {
        let mut host = TestHost::default();
        let mut graph = Graph::new(source(), &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut rng = ParticleRandom::new(7);
        let view = View {
            eye: [0., 0., -1.],
            forward: [0., 0., 1.],
        };
        graph.float_parameter(5, &[0.5]);
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        for distance in [2., 4.] {
            let mut target = IDENTITY;
            target[0][3] = distance;
            graph.set_target(target);
            graph.advance(0.1, IDENTITY, view, &mut rng, &mut mixer, &mut host)?;
            let mut quads = Vec::new();
            graph.visit([1.; 4], &mut |_, p| {
                assert_eq!(p.override_set, Some(3));
                assert_eq!(p.rgba, [1., 1., 1., 0.5]);
                quads.push(p.ribbon.expect("beam strip").corners);
            });
            assert_eq!(quads.len(), 2);
            assert_eq!(quads[0][0][0], 0.);
            assert_eq!(quads[1][2][0], distance);
            assert_eq!(quads[0][2], quads[1][0]);
            assert!(quads[0][2][1] + quads[0][3][1] < 0.);
        }
        graph.stop(false, &mut mixer);
        assert!(graph.is_live());
        graph.advance(0.6, IDENTITY, view, &mut rng, &mut mixer, &mut host)?;
        assert!(!graph.is_live());
        Ok(())
    }
}
