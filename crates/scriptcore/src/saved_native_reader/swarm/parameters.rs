//! Per-visual parameter blocks, independent of the shared Swarm library.
use std::collections::{btree_map::Entry, BTreeMap};

use super::{graph::Graph, mark_unrestored, READERS};

/// Component-local multipliers. They do not alter authored records or LOD curves.
pub(super) struct Controls {
    pub(super) speed: f32,
    pub(super) life: f32,
    pub(super) emit: f32,
    pub(super) size: f32,
    pub(super) alpha: f32,
    pub(super) color: [f32; 3],
    pub(super) attractor: Option<[f32; 3]>,
    pub(super) weight: Option<f32>,
    pub(super) first_frame: Option<u8>,
    pub(super) model: Option<u64>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            speed: 1.,
            life: 1.,
            emit: 1.,
            size: 1.,
            alpha: 1.,
            color: [1.; 3],
            attractor: None,
            weight: None,
            first_frame: None,
            model: None,
        }
    }
}

impl Controls {
    pub(super) fn floats(&mut self, id: i32, values: &[f32], set: u8) {
        match (id, values) {
            (0, [speed, ..]) => self.speed = *speed,
            (2, [scale]) => self.size = *scale,
            (2, [_, _, ..]) => {
                self.size = values
                    .chunks_exact(2)
                    .find(|pair| pair[1] == f32::from(set))
                    .map_or(1., |pair| pair[0]);
            }
            (3, [life, ..]) => self.life = *life,
            (4, [emit, ..]) => self.emit = *emit,
            (5, [alpha, ..]) => self.alpha = *alpha,
            (6, [r, g, b, ..]) => self.color = [*r, *g, *b],
            (10, [x, y, z, ..]) => self.attractor = Some([*x, *y, *z]),
            (11, [weight, ..]) => self.weight = Some(*weight),
            _ => {}
        }
    }

    pub(super) fn integers(&mut self, id: i32, values: &[i32], set: u8) {
        match (id, values) {
            (0, [model, ..]) if values.get(1).is_none_or(|v| *v == i32::from(set)) => {
                self.model = Some(i64::from(*model) as u64);
            }
            (2, [first, ..]) => self.first_frame = Some(*first as u8),
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Block {
    floats: BTreeMap<i32, Box<[f32]>>,
    integers: BTreeMap<i32, Box<[i32]>>,
    pub(super) stop_on_hide: bool,
}

/// The first non-empty change fixes the width for the lifetime of the visual.
fn store<T: Copy>(slots: &mut BTreeMap<i32, Box<[T]>>, id: i32, values: &[T]) -> bool {
    if values.is_empty() || values.len() > usize::from(u16::MAX) {
        return false;
    }
    match slots.entry(id) {
        Entry::Vacant(v) => {
            v.insert(values.into());
        }
        Entry::Occupied(mut v) if v.get().len() == values.len() => {
            v.get_mut().copy_from_slice(values);
        }
        Entry::Occupied(_) => return false,
    }
    true
}

impl Block {
    pub(super) fn apply(&self, graph: &mut Graph) {
        for (&id, values) in &self.floats {
            graph.float_parameter(id, values);
        }
        for (&id, values) in &self.integers {
            graph.integer_parameter(id, values);
        }
    }
}

fn dispatch(guid: u64, entry: &'static str, send: impl FnOnce(&mut super::super::Reader)) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.world.effect(guid).is_none() {
        mark_unrestored(reader, guid, entry);
        return 0;
    }
    send(reader);
    1
}

pub(crate) fn color(guid: u64, rgb: [f32; 3]) -> i8 {
    send_floats(guid, "Swarm_SetEffectColor", 7, &rgb)
}

pub(super) fn color_scale(guid: u64, rgb: [f32; 3]) -> i8 {
    send_floats(guid, "Swarm_SetEffectColorScale", 6, &rgb)
}

pub(crate) fn life(guid: u64, scale: f32) -> i8 {
    send_floats(guid, "Swarm_SetEffectLifeScale", 3, &[scale])
}

pub(crate) fn model(guid: u64, model: i32, set: i32) -> i8 {
    send_integers(guid, "Swarm_SetEffectModelOverride", 0, &[model, set])
}

pub(crate) fn floats(guid: u64, id: i32, values: Option<Option<Vec<f32>>>) -> i8 {
    let Some(values) = values else { return 0 };
    send_floats(
        guid,
        "Swarm_SetFloatParams",
        id,
        values.as_deref().unwrap_or_default(),
    )
}

pub(crate) fn integers(guid: u64, id: i32, values: Option<Option<Vec<i32>>>) -> i8 {
    let Some(values) = values else { return 0 };
    send_integers(
        guid,
        "Swarm_SetIntParams",
        id,
        values.as_deref().unwrap_or_default(),
    )
}

fn send_floats(guid: u64, entry: &'static str, id: i32, values: &[f32]) -> i8 {
    dispatch(guid, entry, |reader| {
        if !matches!(id, 0..=24 | 257) || values.is_empty() || values.iter().any(|x| !x.is_finite())
        {
            return;
        }
        let scene = &mut reader.particle_scene;
        let block = scene.parameters.entry(guid).or_default();
        if !store(&mut block.floats, id, values) {
            return;
        }
        if let (6, [r, g, b, ..]) = (id, values) {
            reader.world.set_effect_color_scale(guid, [*r, *g, *b]);
        }
        if let Some(instance) = scene.instances.get_mut(&guid) {
            instance.runtime.float_parameter(id, values);
        }
    })
}

fn send_integers(guid: u64, entry: &'static str, id: i32, values: &[i32]) -> i8 {
    dispatch(guid, entry, |reader| {
        let Some(&first) = values.first() else { return };
        if !(0..=10).contains(&id) {
            return;
        }
        let scene = &mut reader.particle_scene;
        let instance = scene.instances.get_mut(&guid);
        if id == 5 {
            scene.parameters.entry(guid).or_default().stop_on_hide = first != 0;
            if let Some(effect) = reader.world.set_effect_auto_destroy(guid, first == 1) {
                if let Some(instance) = instance {
                    instance.sync_hide_latch(effect, first != 0, &mut reader.sounds);
                }
            }
            return;
        }
        if id == 1 {
            let textures = scene.textures.entry(guid).or_default();
            if instance.is_some() && !textures.is_active() {
                textures.start();
            }
            textures.set_words(values);
            return;
        }
        let block = scene.parameters.entry(guid).or_default();
        if store(&mut block.integers, id, values) {
            if let Some(instance) = instance {
                instance.runtime.integer_parameter(id, values);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parameter_keeps_its_width_and_owns_its_input() {
        let mut block = Block::default();
        let mut color = [0.1, 0.5, 0.9];
        assert!(!store(&mut block.floats, 6, &[]));
        assert!(store(&mut block.floats, 6, &color));
        color.fill(0.);
        assert!(!store(&mut block.floats, 6, &[0.5]));
        assert_eq!(&*block.floats[&6], &[0.1, 0.5, 0.9]);
        assert!(store(&mut block.integers, 6, &[42]));
        assert!(store(&mut block.floats, 6, &color));
        assert_eq!(&*block.floats[&6], &color);
        assert_eq!(&*block.integers[&6], &[42]);
    }
}
