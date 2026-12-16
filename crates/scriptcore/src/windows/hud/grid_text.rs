//! Type-2 cells paint into the grid's client rectangle before its children.
use super::*;

pub(super) fn append(
    registry: &WindowRegistry,
    handle: u32,
    layer: Layer,
    ancestors: &[Layer],
    screen: Rect,
    output: &mut Vec<Item>,
) {
    let Some(labels) = registry.grid_text.get(&handle) else {
        return;
    };
    let grid = &registry.windows[&handle];
    let Some(inner) = grid.grid.inner else { return };
    let Some(client) = registry.client_area(handle) else {
        return;
    };
    let Some((local, clip)) = layer.clips(ancestors, screen) else {
        return;
    };
    let Some(local) = intersect(local, client) else {
        return;
    };
    let format = grid.grid.format;
    let [horizontal, vertical] = format.alignment;
    let border = registry
        .rect_field(handle, GRID_CELL_GUTTER_PROPERTY)
        .unwrap_or([1.; 4]);
    for (&(column, row), label) in labels {
        let Some(area @ [x, y, right, bottom]) = label.area else {
            continue;
        };
        let Some(visible) = intersect(area, local) else {
            continue;
        };
        let Some(clip) = intersect(clip, bounds(corners(&layer.world, visible))) else {
            continue;
        };
        let state = if grid.flags & 2 == 0 {
            3
        } else {
            usize::from(grid::is_selected(&grid.grid, column, row))
        };
        let [l, t, r, b] = visible;
        let window = UiWindowV1 {
            // The transparent inner window has no image layers. No synthetic
            // label becomes a child or consumes a window handle.
            handle: inner,
            class: TEXT_CLASS,
            id: 0,
            flags: grid.flags | CLIP,
            state: 0,
            corners: corners(&layer.world, area),
            clip,
            root_size: [screen[2], screen[3]],
            size: [right - x, bottom - y],
            color: layer.color,
            text: "".as_ptr(),
            text_len: label.value.len(),
            font_id: format.text_style,
            font_pixels: 0.,
            line_spacing: 0.,
            bold: 0,
            italic: 0,
            text_color: format.text_colors[state],
            text_border: border,
            horizontal_align: match horizontal {
                3 => 1,
                4 => 2,
                _ => 0,
            },
            vertical_align: match vertical {
                6 => 1,
                7 => 2,
                _ => 0,
            },
            word_wrap: if format.wrapping > 0 { 4 } else { 0 },
            overflow: 2,
            font_family: "".as_ptr(),
            font_family_len: 0,
            fill_color: format.colors[state],
            local_clip: [l - x, t - y, r - x, b - y],
        };
        output.push(Item {
            window,
            caption: label.value.clone(),
            flash: false,
        });
    }
}
