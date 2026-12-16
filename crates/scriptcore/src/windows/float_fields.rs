//! Numeric fields on the property interface. Getters copy a prefix of the
//! stored value. Setters select the destination's descriptor and change hook.
//! A known miss is different from an unsupported or undersized source.

use super::*;
use PropertyValue::{Float, Point, Rect};

#[cfg(test)]
mod tests;

const BUTTON_BORDER: u32 = 0xeec1_d006;
const PRESSED_OFFSET: u32 = 0xeec1_d00a;
const TEXT_BORDER: u32 = 0x6f43_fcce;
const EDIT_BORDER: u32 = 0x0ff1_1732;
const EDIT_INTERVAL: u32 = 0x0ff1_1733;
const EDIT_SCROLL_OFFSETS: u32 = 0x0ff1_173f;
const CAPTION_INSETS: u32 = 0xaf58_f7dc;

/// Constructor values before layout properties have been applied. The
/// three managed proxies inherit from Window, Button and Dialog respectively.
fn initial(class: u32, property: u32) -> Option<PropertyValue> {
    Some(match (class, property) {
        (GRID_CLASS, grid::GRID_DEFAULT_COLUMN_WIDTH_PROPERTY) => Float(100.),
        (GRID_CLASS, grid::GRID_DEFAULT_ROW_HEIGHT_PROPERTY) => Float(20.),
        (GRID_CLASS, GRID_GUTTERS_PROPERTY) => Rect([5.; 4]),
        (GRID_CLASS, GRID_CELL_GUTTER_PROPERTY) => Rect([1.; 4]),
        (GRID_CLASS, GRID_CLIP_GUTTER_PROPERTY | grid::GRID_SCROLLBAR_OFFSETS_PROPERTY) => {
            Rect([0.; 4])
        }
        (BUTTON_CLASS | 0x03aa_4138, BUTTON_BORDER) => Rect([1.; 4]),
        (BUTTON_CLASS | 0x03aa_4138, PRESSED_OFFSET) => Point([1.; 2]),
        (DIALOG_CLASS | 0x03aa_4148, 0xeec2_a009 | 0xeec2_a00a) => Float(0.),
        (DIALOG_CLASS | 0x03aa_4148, 0xeec2_a00b | 0xeec2_a00c) => Float(10_000.),
        (DIALOG_CLASS | 0x03aa_4148, 0xeec2_a003 | 0xeec2_a004) => Rect([3.; 4]),
        (DIALOG_CLASS | 0x03aa_4148, 0xeec2_a008) => Rect([3., 0., 0., 0.]),
        (TEXT_CLASS, TEXT_BORDER) => Rect([0.; 4]),
        (TEXT_EDIT_CLASS, EDIT_BORDER) => Rect([4.; 4]),
        (TEXT_EDIT_CLASS, EDIT_INTERVAL) => Float(0.25),
        (TEXT_EDIT_CLASS, EDIT_SCROLL_OFFSETS) => Rect([0.; 4]),
        (COMBO_BOX_CLASS, combo::GUTTERS | CAPTION_INSETS) => Rect([2.; 4]),
        (COMBO_BOX_CLASS, combo::OFFSET) => Float(0.),
        (COMBO_BOX_CLASS, combo::SCROLL_OFFSETS) => Rect([0.; 4]),
        _ => return None,
    })
}

/// A Borders structure can contain fewer than four side assignments.
/// Preserve omitted sides from the previous property or constructor.
pub(super) fn partial_border(
    graph: &LayoutGraph,
    node: usize,
    property: u32,
    sides: [Option<f32>; 4],
) -> Option<PropertyValue> {
    let mut rect = graph.steps.iter().rev().find_map(|step| match *step {
        LayoutStep::Field {
            node: n,
            property: p,
            value: Rect(value),
        } if n == node && p == property => Some(value),
        LayoutStep::Create { node: n, class } if n == node => match initial(class, property) {
            Some(Rect(value)) => Some(value),
            _ => None,
        },
        _ => None,
    })?;
    for (slot, side) in rect.iter_mut().zip(sides) {
        if let Some(value) = side {
            *slot = value;
        }
    }
    Some(Rect(rect))
}

/// Look up only numeric data. Object references and text must never be
/// reinterpreted as words, nor may a lookup clone an entire drawable tree.
fn field(r: &WindowRegistry, handle: u32, property: u32) -> Option<PropertyValue> {
    if let Some(window) = r.windows.get(&handle) {
        if window.custom_properties.contains_key(&property) {
            return None;
        }
        if let Some(value) = window.properties.get(&property) {
            return match value {
                Float(_)
                | Point(_)
                | Rect(_)
                | PropertyValue::ControlColors(_)
                | PropertyValue::I64(_)
                | PropertyValue::U64(_) => Some(value.clone()),
                _ => None,
            };
        }
        if property == AREA_PROPERTY {
            return r
                .requested(handle)
                .or_else(|| {
                    (handle == MAIN_WINDOW || window.native)
                        .then_some(window.actual)
                        .flatten()
                })
                .map(Rect);
        }
        return initial(window.class, property);
    }
    if let Some(value) = r.effects.read(handle, property) {
        return Some(value);
    }
    // Frame drawables share the border object with FrameDrawableGeneric.
    if let Some(rect) = r.rect_field(handle, property) {
        return Some(Rect(rect));
    }
    r.drawable_ref(handle)?.float_field(property)
}

fn missing(r: &WindowRegistry, handle: u32, property: u32) -> bool {
    if let Some(window) = r.windows.get(&handle) {
        if property == AREA_PROPERTY
            || window.custom_properties.contains_key(&property)
            || window.properties.contains_key(&property)
        {
            return false;
        }
    } else if r.drawables.contains_key(&handle) {
        if r.drawable_ref(handle).is_none() {
            return false;
        }
    } else if r.effects.class_id(handle).is_none() {
        // Includes zero, expired registrations and non-property objects.
        return true;
    }
    uint32::absent(r, handle, property)
}

/// Also used by GetUInt32Property. No recursive UInt32 lookup here.
pub(super) fn read_word(r: &WindowRegistry, handle: u32, property: u32) -> Option<u32> {
    Some(match field(r, handle, property)? {
        Float(value) => value.to_bits(),
        Point(value) => value[0].to_bits(),
        Rect(value) => value[0].to_bits(),
        PropertyValue::U64(value) => value as u32,
        PropertyValue::I64(value) => value as u32,
        PropertyValue::ControlColors(colors) => colors[0],
        _ => return None,
    })
}

pub(super) fn scalar(r: &WindowRegistry, handle: u32, property: u32) -> Option<f32> {
    read_word(r, handle, property)
        .or_else(|| uint32::read(r, handle, property))
        .map(f32::from_bits)
        .or_else(|| missing(r, handle, property).then_some(0.))
}

pub(super) fn point(r: &WindowRegistry, handle: u32, property: u32) -> Option<Option<[f32; 2]>> {
    let words = |n: u64| [f32::from_bits(n as u32), f32::from_bits((n >> 32) as u32)];
    Some(Some(match field(r, handle, property) {
        Some(Point(v)) => v,
        Some(Rect([x, y, ..])) => [x, y],
        Some(PropertyValue::U64(v)) => words(v),
        Some(PropertyValue::I64(v)) => words(v as u64),
        Some(PropertyValue::ControlColors([x, y, ..])) => [x, y].map(f32::from_bits),
        None if missing(r, handle, property) => return Some(None),
        _ => return None,
    }))
}

pub(super) fn rectangle(
    r: &WindowRegistry,
    handle: u32,
    property: u32,
) -> Option<Option<[f32; 4]>> {
    match field(r, handle, property) {
        Some(Rect(value)) => Some(Some(value)),
        Some(PropertyValue::ControlColors([l, t, right, b, ..])) => {
            Some(Some([l, t, right, b].map(f32::from_bits)))
        }
        None if missing(r, handle, property) => Some(None),
        _ => None,
    }
}

fn assign(
    r: &mut WindowRegistry,
    handle: u32,
    property: u32,
    value: PropertyValue,
    sent: &mut Vec<UiEvent>,
) -> bool {
    if let Some(window) = r.windows.get_mut(&handle) {
        let owner = match family(window) {
            Family::Grid | Family::Button | Family::Combo | Family::Dialog | Family::TextEdit => {
                Owner::DirtyLayout
            }
            Family::Window | Family::Text => Owner::Window,
            _ if window.class == 0x03aa_4148 => Owner::DirtyLayout,
            _ => return false,
        };
        window.properties.insert(property, value);
        return field_changed(window, handle, owner, sent);
    }
    if let Some(object) = r.drawable_object(handle) {
        return object.write_float_field(property, value);
    }
    r.effects.write(handle, property, value).unwrap_or(false)
}

/// Four bytes cannot initialize a point or rectangle. Only use the
/// destination's exact scalar width when called by SetUInt32Property.
pub(super) fn write_word(
    r: &mut WindowRegistry,
    handle: u32,
    property: u32,
    value: u32,
    sent: &mut Vec<UiEvent>,
) -> bool {
    matches!(field(r, handle, property), Some(Float(_)))
        && assign(r, handle, property, Float(f32::from_bits(value)), sent)
}

pub(super) fn store(
    r: &mut WindowRegistry,
    handle: u32,
    property: u32,
    source: PropertyValue,
    sent: &mut Vec<UiEvent>,
) -> bool {
    let first = match source {
        Point([value, _]) | Float(value) => value,
        _ => return false,
    };
    let pair = |x: f32, y: f32| u64::from(x.to_bits()) | (u64::from(y.to_bits()) << 32);
    let value = match (field(r, handle, property), source) {
        (Some(Float(_)), _) => Float(first),
        (Some(Point(_)), Point(point)) => Point(point),
        (Some(PropertyValue::U64(_)), Point([x, y])) => PropertyValue::U64(pair(x, y)),
        (Some(PropertyValue::I64(_)), Point([x, y])) => PropertyValue::I64(pair(x, y) as i64),
        (None | Some(PropertyValue::Unsigned(_) | PropertyValue::Signed(_)), _) => {
            if missing(r, handle, property) {
                return true;
            }
            return uint32::write(r, handle, property, first.to_bits(), sent);
        }
        // No adjacent fields or spare stack words are available in this ABI.
        _ => return false,
    };
    assign(r, handle, property, value, sent)
}

pub(super) fn set(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    property: u32,
    value: PropertyValue,
) -> bool {
    let mut registry = lock(windows);
    if let Some(entry) = registry
        .windows
        .get(&handle)
        .and_then(|w| w.custom_properties.get(&property))
    {
        if !matches!((entry.kind, &value), (11, Float(_)) | (17, Point(_))) {
            return false;
        }
        let Some(setter) = entry.setter.clone() else {
            return false;
        };
        // A managed setter can immediately call the window API again.
        drop(registry);
        return setter(handle, property, &value);
    }
    let mut sent = Vec::new();
    let handled = store(&mut registry, handle, property, value, &mut sent);
    if !sent.is_empty() {
        deliver(windows, registry, events, handle, sent);
    }
    handled
}
