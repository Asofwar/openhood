//! Visual targets are packed immediately. The renderer interpolates RGB
//! and opacity on separate clocks belonging to the same scene node.

use super::{Component, ModelDrawState, NativeObjects};
use bevy_ecs::entity::Entity;

/// The two scene messages carry the same fields. An explicit start color
/// replaces the current sample before a timed transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorMessage {
    pub duration: f32,
    pub force: bool,
    pub start_argb: u32,
    pub target_argb: u32,
}

/// Below this opacity the scene draws nothing of a model.
pub const TRANSPARENT: f32 = 0.001;

// Preserve the VisualState quantizer's f32 rounding, including ties.
pub(super) fn channel(value: f32) -> u8 {
    let packed = (value * 0.99609375 + 49152.)
        .to_bits()
        .wrapping_sub(0x47400000) as i32;
    packed.clamp(0, 255) as u8
}

pub(super) fn set_tint(
    argb: &mut u32,
    rgb: [f32; 3],
    duration: f32,
    explicit: bool,
) -> Option<ColorMessage> {
    let alpha = *argb & 0xff00_0000;
    let [r, g, b] = rgb.map(channel);
    let target = alpha | u32::from_be_bytes([0, r, g, b]);
    if *argb == target {
        return None;
    }
    *argb = target;
    Some(ColorMessage {
        duration,
        force: explicit,
        start_argb: if explicit { target } else { alpha },
        target_argb: target,
    })
}

fn unpack(argb: u32) -> [f32; 4] {
    let [a, r, g, b] = argb.to_be_bytes();
    [r, g, b, a].map(|c| f32::from(c) * (1. / 255.))
}

/// Modulation applied to the model, in RGBA order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelColor([f32; 4]);

impl Default for ModelColor {
    fn default() -> Self {
        Self([1.; 4])
    }
}

impl ModelColor {
    pub(super) fn new(argb: u32) -> Self {
        Self::sample(unpack(argb))
    }

    fn sample(mut rgba: [f32; 4]) -> Self {
        // Near-white models turn off the scene tint switch.
        if rgba[0] + rgba[1] + rgba[2] >= 2.99 {
            rgba[..3].fill(1.);
        }
        Self(rgba)
    }

    /// Current model color before any camera or visibility fade.
    pub fn rgba(self) -> [f32; 4] {
        self.0
    }

    fn argb(self) -> u32 {
        let [r, g, b, a] = self.0.map(channel);
        u32::from_be_bytes([a, r, g, b])
    }
}

#[derive(Component, Clone, Copy)]
struct ColorBlend {
    start: [f32; 4],
    target: [f32; 4],
    current: [f32; 4],
    duration: [f32; 4],
    elapsed: [f32; 4],
}

impl ColorBlend {
    fn at(color: ModelColor) -> Self {
        Self {
            start: color.0,
            target: color.0,
            current: color.0,
            duration: [1.; 4],
            elapsed: [1.; 4],
        }
    }

    fn advance(&mut self, seconds: f32) -> bool {
        let progress = std::array::from_fn::<_, 4, _>(|i| {
            self.elapsed[i] = (self.elapsed[i] + seconds).max(0.).min(self.duration[i]);
            let t = self.elapsed[i] / self.duration[i];
            self.current[i] = (1. - t) * self.start[i] + t * self.target[i];
            t
        });
        let [r, g, b, a] = progress;
        (r + b) + (g + a) >= 3.99
    }
}

impl NativeObjects {
    /// Packed scene sample for the slot-model visitor. A visual component
    /// without a model has only its synchronous target.
    pub fn scene_argb(&self, owner: u64) -> Option<u32> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let visual = self.world.get::<super::Appearance>(entity)?.visual?;
        Some(
            self.world
                .get::<ModelDrawState>(entity)
                .map_or(visual.argb, |draw| draw.color.argb()),
        )
    }

    /// The scripts' opacity of a model: its own current sample times that of
    /// each parent, up to the first one that does not propagate its fade.
    /// `None` for an object without a scene model.
    pub fn model_opacity(&self, owner: u64) -> Option<f32> {
        let mut opacity = self.model_draw_state(owner)?.color.0[3];
        let mut next = self.parent_guid(owner);
        while let Some(parent) = next {
            let Some(draw) = self
                .model_draw_state(parent)
                .filter(|draw| draw.propagate_fade)
            else {
                break;
            };
            opacity *= draw.color.0[3];
            next = self.parent_guid(parent);
        }
        Some(opacity)
    }

    /// Whether the scene leaves this model out of the view, the shadows and
    /// the pointer's choice. The never-fade flag does not keep it in.
    pub fn is_transparent(&self, owner: u64) -> bool {
        self.model_opacity(owner)
            .is_some_and(|opacity| opacity < TRANSPARENT)
    }

    fn parent_guid(&self, owner: u64) -> Option<u64> {
        let object = self.get(self.handle_for_guid(owner)?)?;
        Some(object.transform?.parent?.guid)
    }

    pub(super) fn deliver_color(&mut self, entity: Entity, message: ColorMessage, opacity: bool) {
        let mut active = self.world.get::<ColorBlend>(entity).copied();
        let Some(mut draw) = self.world.get_mut::<ModelDrawState>(entity) else {
            return;
        };
        if opacity {
            draw.opacity = Some(message);
        }
        let channels = if opacity { 3..4 } else { 0..3 };
        let target = unpack(message.target_argb);
        let instant = message.duration < 0.01;
        if instant || message.force {
            let sample = if instant {
                target
            } else {
                unpack(message.start_argb)
            };
            let mut rgba = draw.color.0;
            rgba[channels.clone()].copy_from_slice(&sample[channels.clone()]);
            draw.color = ModelColor::sample(rgba);
        }
        draw.revision = draw.revision.wrapping_add(1);
        let color = draw.color;
        self.redrawn_entity(entity);
        if instant && active.is_none() {
            return;
        }
        let blend = active.get_or_insert_with(|| ColorBlend::at(color));
        if message.force && !instant {
            blend.start = color.0;
            blend.target = color.0;
            blend.current = color.0;
        }
        for i in channels {
            blend.target[i] = target[i];
            if instant {
                blend.current[i] = target[i];
            } else {
                blend.duration[i] = message.duration;
                blend.elapsed[i] = 0.;
            }
            blend.start[i] = blend.current[i];
        }
        self.world.entity_mut(entity).insert(*blend);
    }

    pub(super) fn advance_colors(&mut self, seconds: f32) {
        let mut completed = Vec::new();
        let mut changed = Vec::new();
        for (entity, mut blend, mut draw) in self
            .world
            .query::<(Entity, &mut ColorBlend, &mut ModelDrawState)>()
            .iter_mut(&mut self.world)
        {
            let done = blend.advance(seconds);
            let color = ModelColor::sample(if done { blend.target } else { blend.current });
            if draw.color != color {
                draw.color = color;
                draw.revision = draw.revision.wrapping_add(1);
                changed.push(entity);
            }
            if done {
                completed.push(entity);
            }
        }
        for entity in changed {
            self.redrawn_entity(entity);
        }
        for entity in completed {
            self.world.entity_mut(entity).remove::<ColorBlend>();
        }
    }
}
