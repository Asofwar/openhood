//! A paint-order pass over a stable view of the UI hierarchy.

use super::*;

#[cfg(test)]
mod tests;

use crate::ui_frame::{UiFrameSinkV1, UiWindowV1};
use effects::Transform;
use std::ffi::c_void;

const FILL_COLOR: u32 = 0xeec1_b006;
const FONT_ID: u32 = 0xeec1_b00e;
const TEXT_BORDER: u32 = 0x6f43_fcce;
pub(super) const BUTTON_COLORS: u32 = 0xeec1_d00b;
const CLIP: u32 = 0x400;
const PASS_SHADE: u32 = 0x2000;

type Rect = [f32; 4];

fn shade(a: u32, b: u32) -> u32 {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    u32::from_le_bytes(std::array::from_fn(|i| {
        (u16::from(a[i]) * u16::from(b[i]) / 255) as u8
    }))
}

fn corners(world: &Transform, [l, t, r, b]: Rect) -> [[f32; 2]; 4] {
    [[l, t], [r, t], [r, b], [l, b]].map(|[x, y]| {
        let [x, y, _] = world.point([x, y, 0.0]);
        [x, y]
    })
}

fn bounds(points: [[f32; 2]; 4]) -> Rect {
    let [x, y] = points[0];
    points
        .iter()
        .skip(1)
        .fold([x, y, x, y], |[l, t, r, b], &[x, y]| {
            [l.min(x), t.min(y), r.max(x), b.max(y)]
        })
}

fn intersect([l, t, r, b]: Rect, second: Rect) -> Option<Rect> {
    let (l, t, r, b) = (
        l.max(second[0]),
        t.max(second[1]),
        r.min(second[2]),
        b.min(second[3]),
    );
    (l < r && t < b).then_some([l, t, r, b])
}

#[derive(Clone, Copy)]
struct Layer {
    local: Transform,
    world: Transform,
    size: [f32; 2],
    color: u32,
    child_color: u32,
    clip: bool,
    clipped: bool,
}

impl Layer {
    /// Each clipping ancestor contributes its bounds translated by the
    /// projected origin, in the local coordinates of the window being drawn.
    fn clips(&self, ancestors: &[Self], screen: Rect) -> Option<(Rect, Rect)> {
        let [width, height] = self.size;
        let area = [0.0, 0.0, width, height];
        if !self.clipped {
            return Some((area, screen));
        }
        let mut clip = self.clip.then_some(area);
        let mut origin = self.local.point([0.0; 3]);
        for parent in ancestors.iter().rev().take_while(|parent| parent.clipped) {
            if parent.clip {
                let [x, y, _] = origin;
                let [w, h] = parent.size;
                let limit = [-x, -y, w - x, h - y];
                clip = Some(match clip {
                    Some(old) => intersect(old, limit)?,
                    None => limit,
                });
            }
            origin = parent.local.point(origin);
        }
        let clip = clip?;
        let screen_clip = intersect(screen, bounds(corners(&self.world, clip)))?;
        Some((clip, screen_clip))
    }
}

struct Item {
    window: UiWindowV1,
    caption: String,
}

fn button_color(window: &Window, buttons: u32) -> u32 {
    let Some(PropertyValue::ButtonColors(colors)) = window.properties.get(&BUTTON_COLORS) else {
        return 0;
    };
    let enabled = window.flags & 2 != 0;
    let selected = buttons & 4 != 0;
    let pressed = buttons & 2 != 0;
    let highlighted = buttons & 8 != 0;
    [
        (!enabled, 1),
        (selected && pressed, 6),
        (selected && highlighted, 5),
        (selected, 4),
        (pressed, 2),
        (highlighted, 3),
        (buttons & 16 != 0, 7),
        (enabled, 0),
    ]
    .into_iter()
    .find_map(|(active, i)| (active && colors[i] != 0).then_some(colors[i]))
    .unwrap_or(0)
}

impl Window {
    fn word_or(&self, id: u32, fallback: u32) -> u32 {
        self.properties
            .get(&id)
            .and_then(PropertyValue::word)
            .unwrap_or(fallback)
    }

    fn hud_item(
        &self,
        handle: u32,
        layer: Layer,
        ancestors: &[Layer],
        screen: Rect,
    ) -> Option<Item> {
        let [width, height] = layer.size;
        if layer.color >> 24 == 0 || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let drawable = self.properties.contains_key(&DRAWABLE_PROPERTY);
        let button = family(self) == Family::Button;
        let fill = if button && drawable {
            0
        } else {
            self.word_or(FILL_COLOR, 0)
        };
        let caption = match family(self) {
            Family::Button | Family::Text | Family::TextEdit => {
                self.string_field(CAPTION_PROPERTY).unwrap_or("")
            }
            _ => "",
        };
        if fill == 0 && !drawable && caption.is_empty() {
            return None;
        }
        let (local_clip, clip) = layer.clips(ancestors, screen)?;
        let corners = corners(&layer.world, [0.0, 0.0, width, height]);
        if !corners.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        intersect(clip, bounds(corners))?;
        let border = if button { 0xeec1_d006 } else { TEXT_BORDER };
        let mut text_border = match self.properties.get(&border) {
            Some(PropertyValue::Rect(rect)) => *rect,
            _ => [0.0; 4],
        };
        let buttons = self.state_word().unwrap_or(self.draw_state);
        if button && buttons & 6 != 0 && self.flags & 2 != 0 {
            if let Some(PropertyValue::Point([x, y])) = self.properties.get(&0xeec1_d00a) {
                text_border[0] += x;
                text_border[1] += y;
                text_border[2] -= x;
                text_border[3] -= y;
            }
        }
        let text_color = if button {
            button_color(self, buttons)
        } else {
            self.word_or(0x6f43_fccd, u32::MAX)
        };
        let align = if button { 0xeec1_d00c } else { 0x6f43_fccf };
        let mut overflow = self.word_or(align + 3, 0);
        if button && overflow == 0 && !matches!(self.word_or(0xeec1_d003, 1), 2 | 3) {
            overflow = 2;
        }
        let window = UiWindowV1 {
            handle,
            class: self.class,
            id: self.id,
            flags: self.flags,
            state: self.raw_draw_state(),
            corners,
            clip,
            root_size: [screen[2], screen[3]],
            size: layer.size,
            color: layer.color,
            text: "".as_ptr(),
            text_len: caption.len(),
            font_id: self.word_or(FONT_ID, 1),
            font_pixels: 0.0,
            line_spacing: 0.0,
            bold: 0,
            italic: 0,
            text_color,
            text_border,
            horizontal_align: self.word_or(align, 4),
            vertical_align: self.word_or(align + 1, 3),
            word_wrap: self.word_or(align + 2, if button { 0 } else { 5 }),
            overflow,
            font_family: "".as_ptr(),
            font_family_len: 0,
            fill_color: fill,
            local_clip,
        };
        Some(Item {
            window,
            caption: caption.to_owned(),
        })
    }
}

fn snapshot(registry: &WindowRegistry) -> Option<Vec<Item>> {
    let [left, top, right, bottom] = registry.windows.get(&MAIN_WINDOW)?.actual?;
    let screen = [0.0, 0.0, right - left, bottom - top];
    if !screen.iter().all(|v| v.is_finite()) || screen[2] <= 0.0 || screen[3] <= 0.0 {
        return None;
    }
    let mut items = Vec::new();
    let mut ancestors: Vec<Layer> = Vec::new();
    let mut stack = vec![(MAIN_WINDOW, 0)];
    while let Some((handle, depth)) = stack.pop() {
        let Some(window) = registry.windows.get(&handle) else {
            continue;
        };
        if !window.attached || window.flags & 1 == 0 && !registry.effects.transitioning(handle) {
            continue;
        }
        if registry
            .anchors
            .get(&handle)
            .is_some_and(map_tags::Anchors::waiting_for_origin)
        {
            continue;
        }
        let Some([l, t, r, b]) = window.actual else {
            continue;
        };
        ancestors.truncate(depth);
        let parent = ancestors.last();
        let local = registry.local_transform(handle, window, [l, t, r, b], parent.map(|p| p.world));
        let mut world = local;
        let mut color = window.word_or(SHADE_COLOR_PROPERTY, u32::MAX);
        if let Some(parent) = parent {
            world.append(parent.world);
            color = shade(color, parent.child_color);
        }
        let clip = window.flags & CLIP != 0;
        let layer = Layer {
            local,
            world,
            size: [r - l, b - t],
            color,
            child_color: if window.flags & PASS_SHADE != 0 {
                color
            } else {
                parent.map_or(u32::MAX, |parent| parent.color)
            },
            clip,
            clipped: clip || parent.is_some_and(|p| p.clipped),
        };
        if let Some(item) = window.hud_item(handle, layer, &ancestors, screen) {
            items.push(item);
        }
        ancestors.push(layer);
        // The first child is foremost. Popping this stack starts at the back.
        stack.extend(window.children.iter().map(|&child| (child, depth + 1)));
    }
    Some(items)
}

fn visit_with(
    windows: &Mutex<WindowRegistry>,
    style: &dyn Fn(u32) -> Option<text::TextMetrics<'static>>,
    send: &dyn Fn(&UiWindowV1),
) -> i32 {
    let frame = snapshot(&lock(windows));
    let Some(frame) = frame else { return -1 };
    let Ok(count) = i32::try_from(frame.len()) else {
        return -1;
    };
    // The sink can resolve the drawable by window handle or call the UI
    // service again. Neither style resources nor the sink need the UI lock.
    for Item {
        mut window,
        caption,
    } in frame
    {
        window.text = caption.as_ptr();
        if !caption.is_empty() {
            if let Some(style) = style(window.font_id) {
                window.font_pixels = style.pixels;
                window.line_spacing = style.line_spacing;
                window.bold = u8::from(style.bold);
                window.italic = u8::from(style.italic);
                window.font_family = style.family.as_ptr();
                window.font_family_len = style.family.len();
                if window.horizontal_align == 4 {
                    window.horizontal_align = style.horizontal_align;
                }
                if window.vertical_align == 3 {
                    window.vertical_align = style.vertical_align;
                }
                if window.word_wrap == 5 {
                    window.word_wrap = style.word_wrap;
                }
                if window.overflow == 0 {
                    window.overflow = style.overflow;
                }
            }
        }
        send(&window);
    }
    count
}

/// Visits this frame's windows in paint order. No borrowed data survives the callback.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_visit_ui_frame_v1(
    sink: Option<UiFrameSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    visit_with(&WINDOWS, &text::style_metrics, &|packet| {
        sink(context, packet)
    })
}
