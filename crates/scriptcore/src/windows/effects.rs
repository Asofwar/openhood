//! Window procedures, script registrations and the UI's real-time effects.

mod fields;
mod playback;
#[cfg(test)]
mod tests;
mod timeline;
mod transform;

use super::*;
use std::time::Instant;

pub(super) use fields::EffectFields;
use fields::*;
pub(super) use playback::attach_procedures;
use playback::*;
pub(crate) use playback::{advance_ui_frame, reset_effect, trigger_effect};
use timeline::Timeline;
pub(super) use transform::Transform;

pub(super) type EffectId = u64;
const VISIBILITY_TRANSITION_END: u32 = 0x10002;
const EFFECT_END: u32 = 0x10003;

struct Effect {
    fields: EffectFields,
    run: Timeline,
    /// The window receiving this procedure's attach message.
    owner: Option<u32>,
    /// Each window procedure list owns a reference, independently of scripts.
    lists: u32,
    handle: Option<u32>,
    registrations: u32,
    /// Outstanding member transitions of a group controller.
    pending: usize,
}

#[derive(Default)]
pub(super) struct Effects {
    next: EffectId,
    objects: BTreeMap<EffectId, Effect>,
    handles: BTreeMap<u32, EffectId>,
    active: BTreeMap<EffectId, Instant>,
    dirty: BTreeSet<u32>,
    transitions: BTreeSet<u32>,
    changes: Changes,
}

#[derive(Default)]
struct Changes {
    resize: BTreeSet<u32>,
    events: Vec<UiEvent>,
}

impl Effects {
    pub(super) fn transitioning(&self, handle: u32) -> bool {
        self.transitions.contains(&handle)
    }

    fn create(&mut self, fields: EffectFields, lists: u32) -> EffectId {
        self.next += 1;
        self.objects.insert(
            self.next,
            Effect {
                fields,
                run: Timeline::default(),
                owner: None,
                lists,
                handle: None,
                registrations: 0,
                pending: 0,
            },
        );
        self.next
    }

    fn get(&self, handle: u32) -> Option<&Effect> {
        self.objects.get(self.handles.get(&handle)?)
    }

    pub(super) fn class_id(&self, handle: u32) -> Option<u32> {
        Some(self.get(handle)?.fields.class)
    }

    pub(super) fn read(&self, handle: u32, property: u32) -> Option<PropertyValue> {
        self.get(handle)?.fields.read(property)
    }

    pub(super) fn write(
        &mut self,
        handle: u32,
        property: u32,
        value: PropertyValue,
    ) -> Option<bool> {
        let effect = self.objects.get_mut(self.handles.get(&handle)?)?;
        Some(effect.fields.write(property, value))
    }

    fn release(&mut self, id: EffectId) {
        if self
            .objects
            .get(&id)
            .is_some_and(|effect| effect.lists == 0 && effect.registrations == 0)
        {
            self.active.remove(&id);
            self.objects.remove(&id);
        }
    }

    fn unlist(&mut self, id: EffectId, window: u32) {
        if let Some(effect) = self.objects.get_mut(&id) {
            effect.lists -= 1;
            if effect.owner == Some(window) {
                effect.owner = None;
                self.active.remove(&id);
            }
            self.release(id);
        }
    }

    pub(super) fn is_grow(&self, layout: &LayoutProc) -> bool {
        matches!(layout, LayoutProc::Effect(id) if self.objects[id].fields.class == GROW)
    }

    pub(super) fn grow(&self, id: EffectId, area: &mut [f32; 4]) {
        let effect = &self.objects[&id];
        if let Target::Grow([left, top, right, bottom]) = effect.fields.target {
            let t = effect.run.value;
            area[0] -= left * t;
            area[1] -= top * t;
            area[2] += right * t;
            area[3] += bottom * t;
        }
    }
}

impl Window {
    fn effect_ids(&self) -> impl Iterator<Item = EffectId> + '_ {
        self.layouts.iter().filter_map(|layout| match layout {
            LayoutProc::Effect(id) => Some(*id),
            _ => None,
        })
    }
}

impl WindowRegistry {
    /// A parsed graph can be instantiated more than once. Only installed
    /// procedures refer to live effects.
    pub(super) fn set_procedures(&mut self, handle: u32, procs: &[LayoutProc<EffectFields>]) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        for id in window.effect_ids() {
            self.effects.unlist(id, handle);
        }
        window.procedures = true;
        window.layouts = procs
            .iter()
            .map(|&layout| match layout {
                LayoutProc::Effect(fields) => LayoutProc::Effect(self.effects.create(fields, 1)),
                LayoutProc::Simple(anchor) => LayoutProc::Simple(anchor),
                LayoutProc::Center(spacing) => LayoutProc::Center(spacing),
                LayoutProc::Proportional(values) => LayoutProc::Proportional(values),
                LayoutProc::Hud { anchor, dimensions } => LayoutProc::Hud { anchor, dimensions },
                LayoutProc::Hook { keys } => LayoutProc::Hook { keys },
                LayoutProc::Scroll(modes) => LayoutProc::Scroll(modes),
                LayoutProc::NonEffect => LayoutProc::NonEffect,
                LayoutProc::Other => LayoutProc::Other,
            })
            .collect();
    }

    pub(super) fn release_window_effects(&mut self, handle: u32, window: &Window) {
        self.effects.dirty.remove(&handle);
        self.effects.transitions.remove(&handle);
        self.effects.changes.resize.remove(&handle);
        for id in window.effect_ids() {
            self.effects.unlist(id, handle);
        }
    }

    fn register_effect(&mut self, id: EffectId) -> Option<u32> {
        let handle = match self.effects.objects.get(&id)?.handle {
            Some(handle) => handle,
            None => self.allocate()?,
        };
        let effect = self.effects.objects.get_mut(&id)?;
        effect.registrations = effect.registrations.checked_add(1)?;
        if effect.handle.replace(handle).is_none() {
            self.effects.handles.insert(handle, id);
        }
        Some(handle)
    }

    fn new_effect(&mut self, kind: u32) -> Option<u32> {
        // The native factory's last entry is the group controller.
        let classes = [FADE, GLIDE, INFLATE, MODULATE, ROTATE, GROW, CONTROLLER];
        let Some(&class) = classes.get(kind as usize) else {
            return Some(0);
        };
        let id = self.effects.create(EffectFields::new(class)?, 0);
        let result = self.register_effect(id);
        if result.is_none() {
            self.effects.release(id);
        }
        result
    }

    fn destroy_effect(&mut self, handle: u32) {
        let Some(&id) = self.effects.handles.get(&handle) else {
            return;
        };
        let Some(effect) = self.effects.objects.get_mut(&id) else {
            return;
        };
        effect.registrations -= 1;
        if effect.registrations == 0 {
            effect.handle = None;
            self.effects.handles.remove(&handle);
            self.effects.release(id);
        }
    }

    pub(super) fn invalidate(&mut self, handle: u32) {
        if self
            .windows
            .get(&handle)
            .is_some_and(|window| window.attached)
        {
            self.effects.dirty.insert(handle);
        }
    }
}

pub(super) fn effect_list_with(
    registry: &mut WindowRegistry,
    handle: u32,
    op: u32,
    index: i32,
    effect: u32,
) -> Option<i32> {
    let Some(window) = registry.windows.get_mut(&handle) else {
        return Some(0);
    };
    if op > 5 {
        return Some(0);
    }
    if matches!(op, 2 | 5) && window.layouts.contains(&LayoutProc::Other) {
        // Counting and clearing require a complete list. Never partially
        // clear an unclassified procedure list.
        return None;
    }
    let id = registry.effects.handles.get(&effect).copied();
    // StaticRotate implements the procedure interface, but neither of the
    // two effect interfaces queried by Count, Clear, Contains and Item.
    let listed =
        |id: EffectId| Some(registry.effects.objects.get(&id)?.fields.class != STATIC_ROTATE);
    match op {
        0 => {
            let Some(id) = id else { return Some(1) };
            if !window.layouts.contains(&LayoutProc::Effect(id)) {
                let entry = registry.effects.objects.get_mut(&id)?;
                entry.lists = entry.lists.checked_add(1)?;
                window.layouts.insert(0, LayoutProc::Effect(id));
                window.procedures = true;
                if window.attached {
                    registry.attach_effect(id, handle);
                }
            }
            Some(1)
        }
        1 | 2 => {
            let mut removed = BTreeSet::new();
            for key in window.effect_ids() {
                if (op == 1 && Some(key) == id) || (op == 2 && listed(key)?) {
                    removed.insert(key);
                }
            }
            if removed.is_empty() {
                return Some(1);
            }
            window
                .layouts
                .retain(|proc| !matches!(proc, LayoutProc::Effect(key) if removed.contains(key)));
            window.procedures = !window.layouts.is_empty();
            for key in removed {
                registry.effects.unlist(key, handle);
            }
            Some(1)
        }
        3 => {
            let Ok(mut remaining) = usize::try_from(index) else {
                return Some(0);
            };
            let mut found = None;
            for layout in &window.layouts {
                match *layout {
                    LayoutProc::Other => return None,
                    LayoutProc::Effect(key) if listed(key)? => {
                        if remaining == 0 {
                            found = Some(key);
                            break;
                        }
                        remaining -= 1;
                    }
                    _ => {}
                }
            }
            match found {
                Some(key) => Some(registry.register_effect(key)? as i32),
                None => Some(0),
            }
        }
        4 => {
            let Some(key) = id else { return Some(0) };
            Some(i32::from(
                listed(key)? && window.layouts.contains(&LayoutProc::Effect(key)),
            ))
        }
        _ => window.effect_ids().try_fold(0i32, |count, key| {
            count.checked_add(i32::from(listed(key)?))
        }),
    }
}

pub(crate) fn effect_list(handle: u32, op: u32, index: i32, effect: u32) -> Option<i32> {
    let mut registry = lock(&WINDOWS);
    let answer = effect_list_with(&mut registry, handle, op, index, effect);
    flush(&WINDOWS, &send_to_script, registry);
    answer
}

pub(crate) fn new_effect(kind: u32) -> u32 {
    lock(&WINDOWS).new_effect(kind).unwrap_or_else(|| {
        crate::saved_native_reader::record_initialization_stub("UIManager_NewEffectImpl");
        0
    })
}

pub(crate) fn destroy_effect(handle: u32) {
    lock(&WINDOWS).destroy_effect(handle);
}

pub(crate) fn invalidate(handle: u32) {
    lock(&WINDOWS).invalidate(handle);
}

fn set_float_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    property: u32,
    value: f32,
) -> bool {
    float_fields::set(
        windows,
        events,
        handle,
        property,
        PropertyValue::Float(value),
    )
}

pub(crate) fn set_float_property(handle: u32, property: u32, value: f32) -> bool {
    let ok = set_float_with(&WINDOWS, &send_to_script, handle, property, value);
    super::traced_ok("UIManager_SetFloatPropertyImpl", handle, property, ok)
}

impl WindowRegistry {
    /// Outer None means an unmodelled class. An absent native field leaves
    /// the caller's vector untouched.
    fn vector2_float(&self, handle: u32, property: u32) -> Option<Option<[f32; 2]>> {
        float_fields::point(self, handle, property)
    }

    #[cfg(test)]
    fn set_vector2_float(&mut self, handle: u32, property: u32, point: [f32; 2]) -> bool {
        float_fields::store(
            self,
            handle,
            property,
            PropertyValue::Point(point),
            &mut Vec::new(),
        )
    }
}

/// # Safety
///
/// A non-null input must be readable for two consecutive floats.
#[allow(unsafe_code)]
pub(crate) unsafe fn set_vector2_float_from(
    handle: u32,
    property: u32,
    input: *const core::ffi::c_void,
) -> bool {
    let ok = input.is_null()
        || float_fields::set(
            &WINDOWS,
            &send_to_script,
            handle,
            property,
            PropertyValue::Point(unsafe { read_point(input) }),
        );
    super::traced_ok(
        "UIManager_SetVector2FloatPropertyImpl",
        handle,
        property,
        ok,
    )
}

/// # Safety
///
/// A non-null output must be writable for two consecutive floats.
#[allow(unsafe_code)]
pub(crate) unsafe fn vector2_float_into(
    handle: u32,
    property: u32,
    output: *mut core::ffi::c_void,
) -> bool {
    if output.is_null() {
        return true;
    }
    let entry = "UIManager_GetVector2FloatPropertyImpl";
    if let Some(value) = custom::get_word(&WINDOWS, handle, property) {
        return super::traced_ok(entry, handle, property, value.is_some());
    }
    let result = lock(&WINDOWS).vector2_float(handle, property);
    let Some(result) = super::traced(entry, handle, property, result) else {
        return false;
    };
    if let Some(value) = result {
        unsafe { output.cast::<[f32; 2]>().write_unaligned(value) };
    }
    true
}
