use bevy_ecs::{component::Component, entity::Entity, query::With};

use super::{
    appearance::TRANSPARENT, NativeGroupFrame, NativeObjectState, NativeObjects, SavedPose,
};
use oh_dbpf::Tgi;

pub const EFFECT_OBJECT: u32 = 0x2da1_8f83;

/// An effect is hidden while the scripts' own opacity of its parent is lower.
const FADED_PARENT: f32 = 0.2;

/// The scene tells the children of a model about its opacity only when the
/// opacity passes one of these.
const OPACITY_STEPS: [f32; 3] = [TRANSPARENT, 0.3, 0.999];

/// A standalone effect owns a native object GUID, independent of the particle definition.
#[derive(Debug, Component)]
pub struct Effect {
    pub name: String,
    started: bool,
    /// Releasing the object leaves a playing scene effect to finish.
    pub auto_destroy: bool,
    /// A hide followed by a show between particle frames still stops a latched effect.
    pub(super) hide_events: u32,
    /// The scene can suppress rendering while the emitter remains active.
    pub hidden: bool,
    scene_hidden: bool,
    /// The parent and the step of its opacity at the last look, `None` before
    /// the next one.
    parent_step: Option<(Option<u64>, usize)>,
    parent_faded: bool,
    never_hide: bool,
    /// The last colour scale sent to the effect (Swarm parameter 6).
    pub color_scale: Option<[f32; 3]>,
    /// A nonzero GUID is resolved in the scene when picking, even before playback.
    pub pick_overrider: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectCommand {
    Start { transition: i32, notify: bool },
    Stop { transition: i32 },
}

impl Effect {
    pub fn new(name: String) -> Self {
        Self {
            name,
            started: false,
            auto_destroy: false,
            hide_events: 0,
            hidden: false,
            scene_hidden: false,
            parent_step: None,
            parent_faded: false,
            never_hide: false,
            color_scale: None,
            pick_overrider: 0,
        }
    }

    pub fn object_key(&self) -> Tgi {
        let hash = self.name.bytes().fold(0x811c9dc5u32, |h, b| {
            h.wrapping_mul(0x01000193) ^ u32::from(b)
        });
        Tgi {
            type_id: EFFECT_OBJECT,
            group: 1,
            instance: u64::from(hash),
        }
    }

    pub fn started(&self) -> bool {
        self.started
    }

    /// Number of hide notifications since the visual component was created.
    pub fn hide_events(&self) -> u32 {
        self.hide_events
    }

    pub(super) fn set_scene_hidden(&mut self, hidden: bool) {
        self.scene_hidden = hidden;
        self.parent_step = None;
        self.refresh_hidden();
    }

    fn refresh_hidden(&mut self) {
        let effective = (self.scene_hidden || self.parent_faded) && !self.never_hide;
        if effective && !self.hidden {
            self.hide_events = self.hide_events.wrapping_add(1);
        }
        self.hidden = effective;
    }

    /// Effect+0x18 bit zero gates publication, independently of the scene receiver.
    pub fn transition(&mut self, command: EffectCommand) -> bool {
        let next = matches!(command, EffectCommand::Start { .. });
        let changed = self.started != next;
        self.started = next;
        changed
    }
}

/// A serialized Effect whose activation/name are not yet restored from OBJN.
#[derive(Component)]
struct SavedEffect;

impl NativeObjects {
    pub fn mark_saved_effect(&mut self, guid: u64) {
        self.bump_revision();
        if let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        {
            self.world.entity_mut(entity).insert(SavedEffect);
        }
    }

    pub fn unresolved_saved_effect(&self, guid: u64) -> bool {
        self.handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
            .is_some_and(|entity| self.world.get::<SavedEffect>(entity).is_some())
    }
    /// Applies the detached Transform matrix built by Swarm_SetPosAndOrient.
    pub fn set_effect_frame(
        &mut self,
        guid: u64,
        position: [f32; 3],
        forward: [f32; 3],
        up: [f32; 3],
    ) -> bool {
        self.bump_revision();
        let Some(handle) = self.handle_for_guid(guid) else {
            return false;
        };
        let Some(dynamic) = self.dynamic.get_mut(&handle) else {
            return false;
        };
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(dynamic.entity) else {
            return false;
        };
        let Some(mut transform) = state.world_transform().filter(|t| t.parent.is_none()) else {
            return false;
        };
        if !position.iter().all(|v| v.is_finite()) {
            return false;
        }
        let Some(rotation) = frame_rotation(forward, up) else {
            return false;
        };
        transform.position = position;
        transform.rotation = rotation;
        dynamic.pose = Some(SavedPose::root(transform));
        state.group_origin = [0.; 3];
        state.group_heading = 0.;
        state.destination_frame = Some(NativeGroupFrame::default());
        state.transform = Some(transform);
        true
    }
    pub fn insert_effect(&mut self, guid: u64, mut effect: Effect) -> bool {
        self.bump_revision();
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        let hidden = self
            .world
            .get::<super::appearance::Appearance>(entity)
            .is_some_and(super::appearance::Appearance::scene_hidden);
        effect.set_scene_hidden(hidden);
        self.world.entity_mut(entity).insert(effect);
        true
    }

    /// Hides the effects of models that faded out and shows them again.
    pub(super) fn follow_parent_fades(&mut self) {
        let mut effects = self
            .world
            .query_filtered::<(Entity, &NativeObjectState), With<Effect>>();
        let links: Vec<_> = effects
            .iter(&self.world)
            .map(|(entity, state)| {
                let parent = state.transform.and_then(|transform| transform.parent);
                (entity, parent.map(|parent| parent.guid))
            })
            .collect();
        for (entity, parent) in links {
            // A parent that never fades has nothing to tell.
            let opacity = parent
                .filter(|&guid| {
                    self.model_draw_state(guid)
                        .is_some_and(|draw| !draw.never_fade)
                })
                .and_then(|guid| self.model_opacity(guid));
            let passed = OPACITY_STEPS
                .iter()
                .filter(|&&step| opacity.unwrap_or(1.) >= step);
            let step = Some((parent, passed.count()));
            let faded = parent
                .and_then(|guid| self.model_draw_state(guid))
                .is_some_and(|draw| draw.color.rgba()[3] < FADED_PARENT);
            let Some(mut effect) = self.world.get_mut::<Effect>(entity) else {
                continue;
            };
            if effect.parent_step != step {
                effect.parent_step = step;
                effect.parent_faded = faded;
                effect.refresh_hidden();
            }
        }
    }

    pub fn effect(&self, guid: u64) -> Option<&Effect> {
        self.world
            .get(self.entity_for_handle(self.handle_for_guid(guid)?)?)
    }

    /// Override only the visual's visibility, keeping the last scene message.
    pub fn set_effect_never_hide(&mut self, guid: u64, enabled: bool) -> Option<&Effect> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        let mut effect = self.world.get_mut::<Effect>(entity)?;
        if effect.never_hide != enabled {
            effect.never_hide = enabled;
            let hidden = effect.scene_hidden;
            effect.set_scene_hidden(hidden);
            self.bump_revision();
        }
        self.world.get(entity)
    }

    /// `Swarm_SetEffectColorScale` sends parameter 6 to the effect component.
    /// Returns `None` when the object has no such component.
    pub fn set_effect_color_scale(&mut self, guid: u64, scale: [f32; 3]) -> Option<()> {
        self.bump_revision();
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world.get_mut::<Effect>(entity)?.color_scale = Some(scale);
        Some(())
    }

    pub fn set_effect_pick_overrider(&mut self, guid: u64, target: u64) -> Option<()> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world.get_mut::<Effect>(entity)?.pick_overrider = target;
        self.bump_revision();
        Some(())
    }

    /// Selects whether an active scene visual outlives disposal of this object.
    pub fn set_effect_auto_destroy(&mut self, guid: u64, enabled: bool) -> Option<&Effect> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world.get_mut::<Effect>(entity)?.auto_destroy = enabled;
        self.bump_revision();
        self.world.get(entity)
    }

    pub fn effect_transition(&mut self, guid: u64, command: EffectCommand) -> Option<bool> {
        self.bump_revision();
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        Some(self.world.get_mut::<Effect>(entity)?.transition(command))
    }
}

fn frame_rotation(z: [f32; 3], y: [f32; 3]) -> Option<[f32; 4]> {
    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a.into_iter().zip(b).map(|(x, y)| x * y).sum()
    }
    if !(dot(z, y).abs() <= 1e-4
        && (dot(z, z) - 1.).abs() <= 1e-4
        && (dot(y, y) - 1.).abs() <= 1e-4)
    {
        return None;
    }
    let x = [
        y[1] * z[2] - y[2] * z[1],
        y[2] * z[0] - y[0] * z[2],
        y[0] * z[1] - y[1] * z[0],
    ];
    let trace = x[0] + y[1] + z[2];
    if trace > 0. {
        let scale = (1. + trace).sqrt() * 2.;
        return Some([
            (y[2] - z[1]) / scale,
            (z[0] - x[2]) / scale,
            (x[1] - y[0]) / scale,
            scale / 4.,
        ]);
    }
    let m = [x, y, z];
    let mut i = 0;
    for axis in 1..3 {
        if m[axis][axis] > m[i][i] {
            i = axis
        }
    }
    let j = (i + 1) % 3;
    let k = (i + 2) % 3;
    let scale = (1. + m[i][i] - m[j][j] - m[k][k]).sqrt() * 2.;
    let mut q = [0.; 4];
    q[i] = scale / 4.;
    q[j] = (m[i][j] + m[j][i]) / scale;
    q[k] = (m[i][k] + m[k][i]) / scale;
    q[3] = (m[j][k] - m[k][j]) / scale;
    Some(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swarm_frame_preserves_orientation_at_a_half_turn() {
        assert_eq!(
            frame_rotation([0., 0., -1.], [0., 1., 0.]),
            Some([0., 1., 0., 0.])
        );
        assert_eq!(frame_rotation([0., 0., 1.], [0., 0., 1.]), None);
    }
    #[test]
    fn commands_only_publish_when_the_started_bit_changes() {
        let mut effect = Effect::new("ep2JunkPileTwinkleSmall".into());
        assert_ne!(
            effect.object_key(),
            Effect::new(effect.name.to_lowercase()).object_key()
        );
        let start = EffectCommand::Start {
            transition: 0,
            notify: false,
        };
        let stop = EffectCommand::Stop { transition: 1 };
        assert!(!effect.transition(stop));
        assert!(effect.transition(start));
        assert!(!effect.transition(start));
        assert!(effect.started());
        assert!(effect.transition(stop));
        assert!(!effect.started());
        assert!(!effect.transition(stop));
    }
}
