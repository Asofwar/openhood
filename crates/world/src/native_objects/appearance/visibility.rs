//! VisualState visibility gates and the messages to attached objects.

use bevy_ecs::entity::Entity;

use super::{Appearance, ModelDrawState, NativeObjects, SceneAction, SceneMessage};
use crate::native_objects::effect::Effect;
use crate::native_objects::NativeObjectState;

const OWN: u16 = 1;
const HIGHLIGHT: u16 = 2;
const PARENT: u16 = 0x10;
const INHERITED_MASK: u16 = OWN | 8 | PARENT | 0x20;
const SCENE: u16 = 0x800;
const SCULPTURE: u16 = 0x2000;

#[derive(Clone, Copy, Debug)]
pub(super) struct Flags(u16);

impl Flags {
    pub(super) fn catalog() -> Self {
        Self(INHERITED_MASK | SCENE)
    }

    pub(super) fn own(self) -> bool {
        self.0 & OWN != 0
    }

    fn inherited(self) -> bool {
        self.0 & INHERITED_MASK == INHERITED_MASK
    }

    pub(super) fn shown(self) -> bool {
        self.inherited() && self.0 & SCENE != 0
    }
}

impl super::VisualState {
    /// Export includes transient gates that are reset when loading an OBJN.
    pub fn inventory_flags(&self) -> u32 {
        u32::from(self.visibility.0)
            | u32::from(self.on_active_lot) << 6
            | u32::from(self.never_fade) << 9
            | u32::from(self.propagate_fade) << 10
            | u32::from(self.do_not_draw) << 15
            | u32::from(self.ghost[0] != 0) << 16
            | self.snow_blockers
    }

    pub fn set_inventory_flags(&mut self, flags: u32) {
        self.visibility =
            Flags(flags as u16 & (INHERITED_MASK | SCENE | HIGHLIGHT | SCULPTURE | 4 | 0x100));
        self.on_active_lot = flags & 0x40 != 0;
        self.never_fade = flags & 0x200 != 0;
        self.propagate_fade = flags & 0x400 != 0;
        self.do_not_draw = flags & 0x8000 != 0;
        self.ghost[0] = u32::from(flags & 0x10000 != 0);
        self.snow_blockers = flags & 0x1e0000;
    }
}

impl Appearance {
    pub(in crate::native_objects) fn scene_hidden(&self) -> bool {
        self.visual.is_some_and(|v| !v.visibility.shown())
    }

    /// Version eight preserves the object's own, parent and scene bits.
    /// Two other gates always open when the object loads.
    pub fn with_saved_visibility(mut self, flags: u16) -> Self {
        if let Some(visual) = &mut self.visual {
            visual.visibility = Flags((flags & (OWN | PARENT | SCENE | SCULPTURE)) | 8 | 0x20);
            visual.do_not_draw = flags & 0x8000 != 0;
        }
        self
    }
}

impl NativeObjects {
    /// Highlight is independent of all visibility gates. Only transitions
    /// need publishing and only a VisualState owner receives them.
    pub fn set_object_highlight(&mut self, guid: u64, on: bool) -> bool {
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        let Some(mut appearance) = self.world.get_mut::<Appearance>(entity) else {
            return false;
        };
        let Some(visual) = appearance.visual.as_mut() else {
            return false;
        };
        if (visual.visibility.0 & HIGHLIGHT != 0) == on {
            return false;
        }
        visual.visibility.0 ^= HIGHLIGHT;
        self.bump_revision();
        true
    }

    /// VisualState retains whether a sculpture technique is active. The
    /// specific material belongs to the scene message, outside this bitfield.
    pub fn set_sculpture_enabled(&mut self, owner: u64, enabled: bool) -> Option<()> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        {
            let mut appearance = self.world.get_mut::<Appearance>(entity)?;
            let flags = &mut appearance.visual.as_mut()?.visibility.0;
            *flags = (*flags & !SCULPTURE) | if enabled { SCULPTURE } else { 0 };
        }
        self.bump_revision();
        Some(())
    }

    fn visibility(&self, guid: u64) -> Option<Flags> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        Some(self.world.get::<Appearance>(entity)?.visual?.visibility)
    }

    /// The script getter only sees the object's own gate.
    pub fn object_hidden(&self, guid: u64) -> bool {
        self.visibility(guid).is_some_and(|v| !v.own())
    }

    /// Changes visibility without affecting slot occupancy or footprint registration.
    pub fn set_object_visible(&mut self, guid: u64, shown: bool) -> bool {
        self.change_visibility(guid, OWN, shown)
    }

    /// The scene gate controls editor-only models independently of the
    /// object's own visibility. Children inherit the parent's own gates.
    pub fn set_scene_visible(&mut self, guid: u64, shown: bool) -> bool {
        self.change_visibility(guid, SCENE, shown)
    }

    /// Shows or hides the scene model alone. The gates keep their state and
    /// overrule this at their next change. Returns whether there is a model.
    pub fn show_scene_model(&mut self, guid: u64, shown: bool) -> bool {
        let entity = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h));
        let sent = entity.is_some_and(|entity| self.send_visibility(entity, shown));
        if sent {
            self.bump_revision();
        }
        sent
    }

    fn send_visibility(&mut self, entity: Entity, shown: bool) -> bool {
        let drawn = self.world.get::<ModelDrawState>(entity).is_some()
            || self.world.get::<Effect>(entity).is_some();
        if drawn {
            self.material_messages.push_back(SceneMessage {
                entity,
                action: SceneAction::Visibility(shown),
            });
        }
        drawn
    }

    /// Recheck the immediate Transform parent. Missing VisualState on the
    /// parent opens this gate, even when a more distant ancestor is hidden.
    pub fn reset_parent_visibility(&mut self, guid: u64) -> bool {
        let Some(transform) = self
            .handle_for_guid(guid)
            .and_then(|h| self.get(h)?.transform)
        else {
            return false;
        };
        let shown = transform
            .parent
            .and_then(|parent| self.visibility(parent.guid))
            .map_or(true, Flags::inherited);
        self.change_visibility(guid, PARENT, shown)
    }

    fn change_visibility(&mut self, guid: u64, gate: u16, shown: bool) -> bool {
        let mut pending = vec![(guid, gate, shown)];
        let mut changed = false;
        while let Some((owner, bit, open)) = pending.pop() {
            let Some(entity) = self
                .handle_for_guid(owner)
                .and_then(|h| self.entity_for_handle(h))
            else {
                continue;
            };
            let flags = {
                let Some(mut appearance) = self.world.get_mut::<Appearance>(entity) else {
                    continue;
                };
                let Some(visual) = &mut appearance.visual else {
                    continue;
                };
                if (visual.visibility.0 & bit != 0) == open {
                    continue;
                }
                visual.visibility.0 ^= bit;
                visual.visibility
            };
            changed = true;
            let Some(mut state) = self.world.get_mut::<NativeObjectState>(entity) else {
                continue;
            };
            state.spatial.query_visible = flags.own();
            let slots = state.has_slots();
            self.send_visibility(entity, flags.shown());
            if slots {
                pending.extend(
                    self.children(owner)
                        .map(|c| (c.guid, PARENT, flags.inherited())),
                );
            }
        }
        if changed {
            self.bump_revision();
        }
        changed
    }
}
