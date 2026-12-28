//! Scalar UI property dispatch. A missing descriptor is a normal native miss;
//! a known descriptor without its value or handler must remain diagnosable.
use super::*;

mod fields;
pub(super) mod scroll;

pub(super) const SLIDER: u32 = 0x2f00_bdb3;
pub(super) const SPINNER: u32 = 0x4f06_3bb3;
pub(super) const MESSAGE_DIALOG: u32 = 0x6f38_282b;
pub(super) const SELECTION: u32 = 0xaf58_f7d8;
pub(super) const EDIT_COLORS: u32 = 0x0ff1_1731;
pub(super) const DEFAULT_EDIT_COLORS: [u32; 8] = [
    0xff00_0000,
    u32::MAX,
    0xff80_8080,
    u32::MAX,
    0xff00_80ff,
    0xffc0_c0ff,
    0xff00_ff00,
    0xff00_0000,
];

pub(super) fn palette(property: u32) -> bool {
    matches!(property, hud::BUTTON_COLORS | combo::COLORS | EDIT_COLORS)
}

/// Zero, an expired handle or one that never named an object: a property write
/// does nothing.
pub(super) fn no_target(registry: &WindowRegistry, handle: u32) -> bool {
    !registry.windows.contains_key(&handle)
        && registry.effects.class_id(handle).is_none()
        && !registry.drawables.contains_key(&handle)
}

pub(super) fn absent(registry: &WindowRegistry, handle: u32, property: u32) -> bool {
    if let Some(w) = registry.windows.get(&handle) {
        return fields::absent(w, property);
    }
    if registry.effects.class_id(handle).is_some() {
        return registry.effects.read(handle, property).is_none();
    }
    if registry.drawables.contains_key(&handle) {
        return registry
            .drawable_ref(handle)
            .is_some_and(|object| object.has_no_property(property));
    }
    // Zero, expired handles and registered objects without a property interface.
    true
}

/// Integer fields only. The float interface can read a word through this
/// helper without taking the window lock again or calling itself recursively.
pub(super) fn read(registry: &WindowRegistry, handle: u32, property: u32) -> Option<u32> {
    let Some(w) = registry.windows.get(&handle) else {
        if let Some(value) = registry.effects.read(handle, property) {
            return value.word();
        }
        return registry.drawable_ref(handle)?.uint_field(property);
    };
    if w.custom_properties.contains_key(&property) {
        return None;
    }
    match property {
        FLAGS_PROPERTY => return Some(w.flags),
        ID_PROPERTY => return Some(w.id),
        DRAW_STATE_PROPERTY => return w.state_word(),
        BUTTON_STATE_PROPERTY if family(w) == Family::Button => return w.state_word(),
        CUSTOM_CONTROL_ID_PROPERTY if CUSTOM_PROXY_CLASSES.contains(&w.class) => {
            return Some(w.custom)
        }
        SELECTION if family(w) == Family::Combo => return Some(w.combo.as_ref()?.selection),
        _ => {}
    }
    if let Some(value) = w.properties.get(&property) {
        return match value {
            PropertyValue::Bool(flag) => Some(u32::from(*flag)),
            PropertyValue::ControlColors(colors) => Some(colors[0]),
            _ => value.word(),
        };
    }
    match property {
        CURSOR_PROPERTY => Some(0),
        SHADE_COLOR_PROPERTY => Some(u32::MAX),
        _ => Some(fields::describe(w, property)?.initial),
    }
}

/// Integer assignments under the registry lock. Setter callbacks that may
/// re-enter UIManager are handled separately by set().
pub(super) fn write(
    registry: &mut WindowRegistry,
    handle: u32,
    property: u32,
    value: u32,
    sent: &mut Vec<UiEvent>,
) -> bool {
    let Some(w) = registry.windows.get_mut(&handle) else {
        if let Some(drawable) = registry.drawable_object(handle) {
            if !drawable.write_uint_field(property, value) {
                return false;
            }
            registry.invalidate_drawable(handle);
            return true;
        }
        return registry
            .effects
            .write(handle, property, PropertyValue::Unsigned(value))
            .unwrap_or(false);
    };
    if w.custom_properties.contains_key(&property) {
        return false;
    }
    match property {
        FLAGS_PROPERTY => {
            let mut changed = w.flags ^ value;
            while changed != 0 {
                let bit = changed & changed.wrapping_neg();
                changed &= !bit;
                set_flag(w, handle, bit, value & bit != 0, sent);
            }
        }
        SHADE_COLOR_PROPERTY | CURSOR_PROPERTY => {
            w.properties
                .insert(property, PropertyValue::Unsigned(value));
        }
        BUTTON_STATE_PROPERTY if family(w) == Family::Button => {
            let Some(old) = w.state_word() else {
                return false;
            };
            if old == value {
                return true;
            }
            w.store_state(value);
            sent.push(UiEvent {
                second: old as i32,
                ..window_event(handle, STATE_MESSAGE, value as i32)
            });
            first_change_flag(w, handle, sent);
        }
        _ => {
            let Some(field) = fields::describe(w, property) else {
                return false;
            };
            // A zero snap step has no defined integer division. Do not leave
            // a target that future changes would keep trying to apply.
            if property == SCROLLBAR_TARGET
                && value as i32 != w.scroll_target
                && scrollbar_field(w, SCROLLBAR_FLAGS) as u32 & SCROLLBAR_SNAP != 0
                && scrollbar_field(w, SCROLLBAR_ARROW) == 0
            {
                return false;
            }
            field.write(w, property, value);
            if !field_changed(w, handle, field.owner, sent) {
                return false;
            }
        }
    }
    registry.invalidate(handle);
    true
}

pub(super) fn set(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    reply: &dyn Fn(UiEvent) -> i32,
    handle: u32,
    property: u32,
    value: u32,
) -> bool {
    if let Some(result) = custom::set_word(windows, events, handle, property, value) {
        return result;
    }
    let mut registry = lock(windows);
    let mut sent = Vec::new();
    if property == SELECTION
        && registry
            .windows
            .get(&handle)
            .is_some_and(|w| family(w) == Family::Combo)
    {
        // The selection accessor can change or dispose of the combo box.
        drop(registry);
        combo::select(windows, reply, handle, value);
        registry = lock(windows);
        let Some(w) = registry.windows.get_mut(&handle) else {
            return true;
        };
        if !field_changed(w, handle, Owner::DirtyLayout, &mut sent) {
            return false;
        }
    } else if !write(&mut registry, handle, property, value, &mut sent)
        && !float_fields::write_word(&mut registry, handle, property, value, &mut sent)
    {
        return false;
    }
    deliver(windows, registry, events, handle, sent);
    true
}

#[cfg(test)]
mod tests;
