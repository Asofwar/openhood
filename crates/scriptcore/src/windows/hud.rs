//! A paint-order pass over a stable view of the UI hierarchy.

use super::*;

mod grid_text;
#[cfg(test)]
mod tests;

use crate::ui_frame::{LivePointerV1, UiCursorV1, UiFrameSinkV1, UiWindowV1};
use effects::Transform;
use std::ffi::c_void;

pub(super) const FILL_COLOR: u32 = 0xeec1_b006;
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
    pointer_children: bool,
}

impl Layer {
    /// Invert the projected axes rather than testing the bounding box of a
    /// rotated control. The same clip applies to the pointer and the paint.
    fn contains(&self, ancestors: &[Self], screen: Rect, [x, y]: [f32; 2]) -> bool {
        let Some(([l, t, r, b], [left, top, right, bottom])) = self.clips(ancestors, screen) else {
            return false;
        };
        if !(left..=right).contains(&x) || !(top..=bottom).contains(&y) {
            return false;
        }
        let [ox, oy, _] = self.world.point([0.; 3]);
        let [xx, xy, _] = self.world.point([1., 0., 0.]);
        let [yx, yy, _] = self.world.point([0., 1., 0.]);
        let [a, bx, c, d] = [xx - ox, xy - oy, yx - ox, yy - oy];
        let determinant = a * d - bx * c;
        let u = ((x - ox) * d - (y - oy) * c) / determinant;
        let v = ((y - oy) * a - (x - ox) * bx) / determinant;
        (l..=r).contains(&u)
            && (t..=b).contains(&v)
            && (0.0..=self.size[0]).contains(&u)
            && (0.0..=self.size[1]).contains(&v)
    }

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
    flash: bool,
}

fn button_color(window: &Window, buttons: u32) -> u32 {
    let Some(PropertyValue::ControlColors(colors)) = window.properties.get(&BUTTON_COLORS) else {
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
    pub(super) fn word_or(&self, id: u32, fallback: u32) -> u32 {
        self.properties
            .get(&id)
            .and_then(PropertyValue::word)
            .unwrap_or(fallback)
    }

    fn hud_item(
        &self,
        registry: &WindowRegistry,
        handle: u32,
        layer: Layer,
        ancestors: &[Layer],
        screen: Rect,
    ) -> Option<Item> {
        let [width, height] = layer.size;
        if layer.color >> 24 == 0 || width <= 0.0 || height <= 0.0 {
            return None;
        }
        // Scene windows only submit their own scene, never the base paint.
        if self.scene_manager && !self.scene.as_ref().is_some_and(|s| s.draws_model()) {
            return None;
        }
        let drawable = self.properties.contains_key(&DRAWABLE_PROPERTY)
            || registry.popup_drawable(handle).is_some();
        let button = family(self) == Family::Button;
        let combo = self.combo.is_some();
        let edit = family(self) == Family::TextEdit;
        let enabled = self.flags & 2 != 0;
        let fill = if self.scene_manager || button && drawable {
            0
        } else if edit && !drawable {
            text_edit::typing::colors(self)[if enabled { 1 } else { 3 }]
        } else {
            self.word_or(FILL_COLOR, 0)
        };
        let caption = match family(self) {
            Family::Combo => self.combo_current().unwrap_or(""),
            Family::Button | Family::Text | Family::TextEdit => {
                self.string_field(CAPTION_PROPERTY).unwrap_or("")
            }
            _ => "",
        };
        let hidden = edit
            .then(|| text_edit::typing::shown(self, caption))
            .flatten();
        let caption = hidden.as_deref().unwrap_or(caption);
        let silent = !drawable && !edit && caption.is_empty();
        if !self.scene_manager && !self.camera_flash && fill == 0 && silent {
            return None;
        }
        let (local_clip, clip) = layer.clips(ancestors, screen)?;
        let corners = corners(&layer.world, [0.0, 0.0, width, height]);
        if !corners.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        intersect(clip, bounds(corners))?;
        let border = if button {
            0xeec1_d006
        } else if edit {
            float_fields::EDIT_BORDER
        } else {
            TEXT_BORDER
        };
        let mut text_border = match self.properties.get(&border) {
            Some(PropertyValue::Rect(rect)) => *rect,
            _ if edit => [4.; 4],
            _ => [0.0; 4],
        };
        if edit {
            text_border[2] += registry.text_bar_room(handle);
        }
        let buttons = self.state_word().unwrap_or(self.draw_state);
        if button && buttons & 6 != 0 && self.flags & 2 != 0 {
            if let Some(PropertyValue::Point([x, y])) = self.properties.get(&0xeec1_d00a) {
                text_border[0] += x;
                text_border[1] += y;
                text_border[2] -= x;
                text_border[3] -= y;
            }
        }
        let text_color = if combo {
            text_border = self.combo_border(width);
            self.combo_text_color()
        } else if button {
            button_color(self, buttons)
        } else if edit {
            text_edit::typing::colors(self)[if enabled { 0 } else { 2 }]
        } else {
            self.word_or(0x6f43_fccd, u32::MAX)
        };
        let align = if button {
            0xeec1_d00c
        } else if edit {
            0x0ff1_173d
        } else {
            0x6f43_fccf
        };
        let mut overflow = if edit {
            1
        } else {
            self.word_or(align + 3, if combo { 2 } else { 0 })
        };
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
            word_wrap: if edit {
                text_edit::typing::word_wrap(self)
            } else {
                self.word_or(align + 2, if button || combo { 0 } else { 5 })
            },
            overflow,
            font_family: "".as_ptr(),
            font_family_len: 0,
            fill_color: fill,
            local_clip,
        };
        Some(Item {
            window,
            caption: caption.to_owned(),
            flash: self.camera_flash,
        })
    }
}

pub(super) fn display_area(registry: &WindowRegistry) -> Option<Rect> {
    let [left, top, right, bottom] = registry.windows.get(&MAIN_WINDOW)?.actual?;
    let screen = [0.0, 0.0, right - left, bottom - top];
    if !screen.iter().all(|v| v.is_finite()) || screen[2] <= 0.0 || screen[3] <= 0.0 {
        return None;
    }
    Some(screen)
}

fn snapshot(registry: &WindowRegistry) -> Option<Vec<Item>> {
    let mut items = Vec::new();
    collect_windows(
        registry,
        display_area(registry)?,
        None,
        None,
        Some(&mut items),
    );
    Some(items)
}

pub(super) fn head_windows(registry: &WindowRegistry) -> Vec<scene::HeadWindow> {
    let mut heads = Vec::new();
    let Some(screen) = display_area(registry) else {
        return heads;
    };
    if !registry
        .windows
        .values()
        .any(|w| w.scene.as_ref().is_some_and(|s| s.draws_model()))
    {
        return heads;
    }
    walk_windows(
        registry,
        screen,
        None,
        None,
        true,
        |handle, window, layer, ancestors| {
            let Some(scene) = &window.scene else { return };
            let Some(item) = window.hud_item(registry, handle, layer, ancestors, screen) else {
                return;
            };
            let [origin, right, _, bottom] = item.window.corners;
            let extent =
                [right, bottom].map(|p| (p[0] - origin[0]).hypot(p[1] - origin[1]).round() as u32);
            if !extent.contains(&0) {
                heads.push(scene::HeadWindow {
                    handle,
                    objects: scene.objects.clone(),
                    view: scene.view,
                    size: layer.size,
                    extent,
                });
            }
        },
    );
    heads
}

pub(super) fn window_at(registry: &WindowRegistry, point: [f32; 2]) -> Option<u32> {
    let screen = display_area(registry)?;
    let handle = collect_windows(registry, screen, Some(point), None, None);
    (handle != 0).then_some(handle)
}

fn pointer_snapshot(
    registry: &mut WindowRegistry,
    pointer: [f32; 2],
) -> Option<(Vec<Item>, UiCursorV1)> {
    let screen = display_area(registry)?;
    let point = pointer
        .iter()
        .all(|n| (0.0..1.0).contains(n))
        .then(|| [pointer[0] * screen[2], pointer[1] * screen[3]]);
    let mut items = Vec::new();
    let previous = registry.cursor.active_window();
    let hover = collect_windows(registry, screen, point, None, Some(&mut items));
    let hover = registry
        .modal_target((hover != 0).then_some(hover))
        .unwrap_or(0);
    let owner = registry.input.cursor_owner(hover);
    if point.is_none() {
        registry.cursor.clear_pointer();
    }
    let cursor = registry.pointer_window(owner);
    let current = registry.cursor.active_window();
    if previous != current
        && [previous, current].into_iter().flatten().any(|handle| {
            registry
                .windows
                .get(&handle)
                .is_some_and(|window| window.attached)
        })
    {
        // An attached cursor changes parent for this frame. Rebuild the
        // ordinary pass only on a switch to or from such a window.
        items.clear();
        collect_windows(registry, screen, None, None, Some(&mut items));
    }
    registry.cursor.pointer = point.map(|position| LivePointerV1 {
        handle: hover,
        root_size: [screen[2], screen[3]],
        position,
        scene: u32::from(
            registry
                .windows
                .get(&hover)
                .is_some_and(|w| w.custom == SCENE_CUSTOM_CONTROL),
        ),
    });
    registry.cursor.recenter();
    if let Some([x, y]) = point.filter(|_| cursor.window != 0 && cursor.window != MAIN_WINDOW) {
        let [dx, dy] = cursor.hotspot;
        let origin = [x - dx as f32, y - dy as f32];
        collect_windows(
            registry,
            screen,
            None,
            Some((cursor.window, origin)),
            Some(&mut items),
        );
    }
    Some((items, cursor))
}

fn collect_windows(
    registry: &WindowRegistry,
    screen: Rect,
    pointer: Option<[f32; 2]>,
    cursor: Option<(u32, [f32; 2])>,
    mut items: Option<&mut Vec<Item>>,
) -> u32 {
    walk_windows(
        registry,
        screen,
        pointer,
        cursor,
        items.is_some(),
        |handle, window, layer, ancestors| {
            if let Some(output) = &mut items {
                if let Some(item) = window.hud_item(registry, handle, layer, ancestors, screen) {
                    output.push(item);
                }
                if window.class == GRID_CLASS && !window.factory {
                    grid_text::append(registry, handle, layer, ancestors, screen, pointer, output);
                }
            }
        },
    )
}

fn walk_windows(
    registry: &WindowRegistry,
    screen: Rect,
    pointer: Option<[f32; 2]>,
    cursor: Option<(u32, [f32; 2])>,
    painting: bool,
    mut visit: impl FnMut(u32, &Window, Layer, &[Layer]),
) -> u32 {
    let mut hover = 0;
    let overlay = registry.cursor.active_window();
    let mut ancestors: Vec<Layer> = Vec::new();
    let mut stack = vec![(cursor.map_or(MAIN_WINDOW, |(handle, _)| handle), 0)];
    while let Some((handle, depth)) = stack.pop() {
        let Some(window) = registry.windows.get(&handle) else {
            continue;
        };
        if ((!window.attached || Some(handle) == overlay) && cursor.is_none())
            || window.flags & 1 == 0 && !registry.effects.transitioning(handle)
        {
            continue;
        }
        if registry
            .anchors
            .get(&handle)
            .is_some_and(map_tags::Anchors::waiting_for_origin)
        {
            continue;
        }
        let Some(mut area) = window
            .actual
            .or_else(|| cursor.and_then(|_| registry.placed(handle)))
        else {
            continue;
        };
        // The cursor provider attaches the selected subtree under a container
        // at the pointer, replacing the root position by the negated hotspot.
        if let Some((_, [x, y])) = cursor.filter(|_| depth == 0) {
            area = [x, y, x + (area[2] - area[0]), y + (area[3] - area[1])];
        }
        let [l, t, r, b] = area;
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
        let mut layer = Layer {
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
            pointer_children: false,
        };
        if let Some(p) =
            pointer.filter(|_| window.flags & 1 != 0 && parent.map_or(true, |p| p.pointer_children))
        {
            let inside = layer.contains(&ancestors, screen, p)
                && !registry
                    .screen_to_window(handle, p)
                    .is_some_and(|(_, local)| window.past_hit_mask(local));
            let passes = || {
                registry
                    .screen_to_window(handle, p)
                    .is_some_and(|(_, local)| registry.passes_grid_margin(handle, local))
            };
            if inside && window.flags & 0x10 == 0 && !passes() {
                hover = handle;
            }
            layer.pointer_children = window.flags & 0x1000 == 0 && (!clip || inside);
        }
        visit(handle, window, layer, &ancestors);
        ancestors.push(layer);
        // The first child is foremost. Popping this stack starts at the back.
        if let Some(renderer) = window.cycle.as_ref().filter(|_| painting) {
            if let Some(child) = renderer.child(registry, window, std::time::Instant::now()) {
                stack.push((child, depth + 1));
            }
            continue;
        }
        stack.extend(window.children.iter().map(|&child| (child, depth + 1)));
    }
    hover
}

fn visit_with(
    windows: &Mutex<WindowRegistry>,
    style: &dyn Fn(u32) -> Option<text::TextMetrics<'static>>,
    send: &dyn Fn(&UiWindowV1),
) -> i32 {
    let frame = snapshot(&lock(windows));
    let Some(frame) = frame else { return -1 };
    publish(frame, style, send)
}

fn publish<'a>(
    frame: Vec<Item>,
    style: &dyn Fn(u32) -> Option<text::TextMetrics<'a>>,
    send: &dyn Fn(&UiWindowV1),
) -> i32 {
    let Ok(mut count) = i32::try_from(frame.len()) else {
        return -1;
    };
    // The sink can resolve the drawable by window handle or call the UI
    // service again. Neither style resources nor the sink need the UI lock.
    for Item {
        mut window,
        caption,
        flash,
    } in frame
    {
        if flash && crate::recording::camera_flash() {
            count -= 1;
            continue;
        }
        window.text = caption.as_ptr();
        // The caret of an empty field has the height of its font.
        if !caption.is_empty() || window.class == TEXT_EDIT_CLASS {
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

/// # Safety
///
/// The output must be writable for one cursor descriptor. The callback's
/// context must remain valid until this synchronous visit returns.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn oh_visit_ui_pointer_frame_v1(
    x: f32,
    y: f32,
    sink: Option<UiFrameSinkV1>,
    context: *mut c_void,
    out: *mut UiCursorV1,
) -> i32 {
    let Some(sink) = sink.filter(|_| !out.is_null()) else {
        return -1;
    };
    visit_pointer_with(
        &WINDOWS,
        [x, y],
        &text::style_metrics,
        |cursor| {
            // SAFETY: storage is provided by the caller for a complete descriptor.
            unsafe { out.write_unaligned(cursor) };
        },
        &|packet| sink(context, packet),
    )
}

pub(super) fn visit_pointer_with<'a>(
    windows: &Mutex<WindowRegistry>,
    pointer: [f32; 2],
    style: &dyn Fn(u32) -> Option<text::TextMetrics<'a>>,
    cursor_out: impl FnOnce(UiCursorV1),
    send: &dyn Fn(&UiWindowV1),
) -> i32 {
    let Some((frame, cursor)) = pointer_snapshot(&mut lock(windows), pointer) else {
        return -1;
    };
    cursor_out(cursor);
    publish(frame, style, send)
}
