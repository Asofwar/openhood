//! A model attached to a visual (kind 8) has one independent instance per
//! occurrence. It survives until deselection or stop, without a birth clock.

use std::sync::Arc;

use anyhow::{ensure, Result};
use oh_assets::swarm::{particle_model, LoadedParticleEffect};
use oh_formats::swarm::{ComponentPlacement, Model, ParticleDraw};
use oh_world::particles::{ParticleDrawable, ParticlePose};

use super::parameters::Controls;

pub(super) struct Instance {
    original: u64,
    set: u8,
    size: f32,
    color: [f32; 3],
    alpha: f32,
    draw: ParticleDraw,
    controls: Controls,
    active: bool,
    pose: Option<ParticlePose>,
    lod: [f32; 3],
}

impl Instance {
    pub(super) fn new(row: &Model, placement: &ComponentPlacement) -> Result<Self> {
        ensure!(
            row.flags == 0 && row.animations.is_empty() && row.material == u64::MAX,
            "unsupported Swarm model animation or material"
        );
        ensure!(
            placement.flags & !33 == 0
                && placement.app_flags_mask == 0
                && placement.selection_group == 0
                && placement.size_scale[0] == placement.size_scale[1]
                && placement.alpha_scale[0] == placement.alpha_scale[1],
            "unsupported Swarm model placement"
        );
        // The shared frame visitor carries a MODL key and a size-inclusive
        // transform. A standalone model has no per-particle draw modifiers.
        let draw = ParticleDraw {
            primary: row.model,
            secondary: row.material,
            format: 0,
            mode: 0xc0,
            mode_word: None,
            mode_byte: None,
            flags: 0,
            buffer: 0,
            layer: 0,
            sort_offset: 0.,
        };
        Ok(Self {
            original: row.model,
            set: row.override_set,
            size: row.size * placement.size_scale[0],
            color: row.color,
            alpha: row.alpha * placement.alpha_scale[0],
            draw,
            controls: Controls::default(),
            active: false,
            pose: None,
            lod: [1.; 3],
        })
    }

    pub(super) fn floats(&mut self, id: i32, values: &[f32]) {
        match id {
            // Changing size recreates the authored model. The runtime still
            // remembers the last integer override for its equality check.
            2 if !values.is_empty() => self.draw.primary = self.original,
            5 | 6 => {}
            _ => return,
        }
        self.controls.floats(id, values, self.set);
    }

    pub(super) fn integers(&mut self, id: i32, values: &[i32]) {
        if id != 0 {
            return;
        }
        let previous = self.controls.model.unwrap_or(u64::MAX);
        self.controls.integers(id, values, self.set);
        if let Some(model) = self.controls.model.filter(|model| *model != previous) {
            self.draw.primary = model;
            self.controls.size = 1.;
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn start(&mut self) {
        self.active = true;
    }

    pub(super) fn stop(&mut self) {
        self.active = false;
        self.pose = None;
    }

    pub(super) fn advance(&mut self, pose: ParticlePose, scales: [f32; 3]) {
        self.pose = self.active.then_some(pose);
        self.lod = scales;
    }

    pub(super) fn visit<'a>(
        &'a self,
        source: &'a Arc<LoadedParticleEffect>,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        let Some(mut pose) = self.pose else { return };
        let size = self.size * self.controls.size * self.lod[1];
        for axis in &mut pose {
            for value in &mut axis[..3] {
                *value *= size;
            }
        }
        let position = pose.map(|axis| axis[3]);
        let mut rgba = tint;
        for (i, channel) in rgba[..3].iter_mut().enumerate() {
            *channel *= self.color[i] * self.controls.color[i];
        }
        rgba[3] *= self.alpha * self.controls.alpha * self.lod[2];
        visit(
            source,
            ParticleDrawable {
                decal: false,
                batch_id: -1,
                override_set: Some(self.set),
                sort_center: position,
                position,
                rgba,
                size: [size; 2],
                rotation: 0.,
                uv: [[0.; 2]; 2],
                velocity: [0.; 3],
                velocity_stretch: 0.,
                emitter_axes: [[0.; 3]; 2],
                align_mode: 0,
                texture: particle_model(self.draw.primary),
                model: Some(pose),
                ribbon: None,
                draw: &self.draw,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        graph::{tests::TestHost, Graph, View, IDENTITY},
        meta::tests::{effect_with, placement},
    };
    use super::*;
    use oh_audio::ObjectSounds;
    use oh_formats::swarm::{CommandTarget, VisualCommand};
    use oh_world::particles::ParticleRandom;

    #[test]
    fn model_override_rebinds_only_its_set_and_keeps_the_placement() -> Result<()> {
        let mut effect = effect_with(vec![], vec![]);
        let mut placement = placement();
        placement.lod = [0, 2];
        placement.options = [0, u8::MAX];
        placement.position = [2., 3., 4.];
        effect.models.push(Model {
            flags: 0,
            model: 7,
            size: 2.,
            color: [1., 0.5, 1.],
            alpha: 0.5,
            animations: Vec::new(),
            material: u64::MAX,
            override_set: 3,
        });
        effect.commands.push(VisualCommand {
            target: CommandTarget::Model(0),
            placement,
        });
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        let mut host = TestHost::default();
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.float_parameter(2, &[4., 2., 3., 3.]);
        graph.float_parameter(5, &[0.5]);
        graph.float_parameter(6, &[0.25, 1., 0.5]);
        graph.integer_parameter(0, &[9, 2]);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let view = View {
            eye: [0.; 3],
            forward: [0., 0., 1.],
        };
        graph.advance(0.01, IDENTITY, view, &mut random, &mut mixer, &mut host)?;
        let sample = |g: &Graph| {
            let mut model = None;
            g.visit([1.; 4], &mut |_, d| {
                let pose = d.model.unwrap();
                assert_eq!(pose.map(|axis| axis[3]), [-2., 4., 3.]);
                assert_eq!(d.rgba, [0.25, 0.5, 0.5, 0.25]);
                model = Some((d.texture.instance, pose[0][0]));
            });
            model
        };
        assert_eq!(sample(&graph), Some((7, 6.)));
        graph.integer_parameter(0, &[-3, 3]);
        assert_eq!(sample(&graph), Some(((-3_i64) as u64, 2.)));
        graph.float_parameter(2, &[0.5]);
        assert_eq!(sample(&graph), Some((7, 1.)));
        graph.integer_parameter(0, &[-3, 3]);
        assert_eq!(sample(&graph), Some((7, 1.)));
        graph.integer_parameter(0, &[12]);
        assert_eq!(sample(&graph), Some((12, 2.)));
        graph.float_parameter(257, &[1., 1., 0., 1., 3., 2.]);
        let middle = View {
            eye: [500., 0., 0.],
            ..view
        };
        graph.advance(0.01, IDENTITY, middle, &mut random, &mut mixer, &mut host)?;
        assert_eq!(sample(&graph), Some((12, 4.)));
        graph.stop(false, &mut mixer);
        assert_eq!(sample(&graph), None);
        assert!(!graph.is_live());
        Ok(())
    }
}
