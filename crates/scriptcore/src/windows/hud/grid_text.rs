//! Cell backgrounds, labels and images precede the grid's child windows.
use super::*;

const SCALE_CONTENTS: u32 = 0x20_0000;

fn local_pointer(layer: Layer, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
    let [ox, oy, _] = layer.world.point([0.; 3]);
    let [a, b, _] = layer.world.point([1., 0., 0.]);
    let [c, d, _] = layer.world.point([0., 1., 0.]);
    let [a, b, c, d] = [a - ox, b - oy, c - ox, d - oy];
    let determinant = a * d - b * c;
    (determinant != 0.).then(|| {
        [
            ((x - ox) * d - (y - oy) * c) / determinant,
            ((y - oy) * a - (x - ox) * b) / determinant,
        ]
    })
}

fn image_area(area: Rect, border: Rect, alignment: [i8; 2], size: Option<[f32; 2]>) -> Rect {
    let [x, y, w, h] = area;
    let [l, t, r, b] = [x + border[0], y + border[1], w - border[2], h - border[3]];
    let Some([width, height]) = size else {
        return [l, t, r, b];
    };
    let x = match alignment[0] {
        3 => l + (r - l - width) * 0.5,
        4 => r - width,
        _ => l,
    };
    let y = match alignment[1] {
        6 => t + (b - t - height) * 0.5,
        7 => b - height,
        _ => t,
    };
    [x, y, x + width, y + height]
}

pub(super) fn append(
    registry: &WindowRegistry,
    handle: u32,
    layer: Layer,
    ancestors: &[Layer],
    screen: Rect,
    pointer: Option<[f32; 2]>,
    output: &mut Vec<Item>,
) {
    let labels = registry.grid_text.get(&handle);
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
    let flags = grid.word_or(grid::GRID_FLAGS_PROPERTY, grid::GRID_DEFAULT_FLAGS);
    let pointer = pointer
        .filter(|&point| layer.contains(ancestors, screen, point))
        .and_then(|point| local_pointer(layer, point));
    let [horizontal, vertical] = format.alignment;
    let border = registry
        .rect_field(handle, GRID_CELL_GUTTER_PROPERTY)
        .unwrap_or([1.; 4]);
    for (&(column, row), cell) in &grid.grid.cells {
        let label = labels.and_then(|table| table.get(&(column, row)));
        let Some(area @ [x, y, right, bottom]) = label.and_then(|label| label.area).or(cell.area)
        else {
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
        } else if grid::is_selected(&grid.grid, column, row) {
            1
        } else if pointer
            .is_some_and(|[px, py]| (x..right).contains(&px) && (y..bottom).contains(&py))
        {
            2
        } else {
            0
        };
        let caption = label.map(|label| label.value.clone()).unwrap_or_default();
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
            text_len: caption.len(),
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
            fill_color: cell.colors[state].unwrap_or(format.colors[state]),
            local_clip: [l - x, t - y, r - x, b - y],
        };
        output.push(Item {
            window,
            caption,
            flash: false,
        });
        let Some(image) = cell.image else { continue };
        let size = if flags & SCALE_CONTENTS == 0 {
            let Some(size) = registry.grid_image_size(cell) else {
                continue;
            };
            Some(size)
        } else {
            None
        };
        let content @ [x, y, right, bottom] = image_area(area, border, format.alignment, size);
        let Some([l, t, r, b]) = intersect(content, visible) else {
            continue;
        };
        // Image snapshots accept an independently retained UIImage handle.
        // Keep the cell background separate so its gutters are still filled.
        output.push(Item {
            window: UiWindowV1 {
                handle: image,
                class: WINDOW_CLASS,
                corners: corners(&layer.world, content),
                size: [right - x, bottom - y],
                local_clip: [l - x, t - y, r - x, b - y],
                fill_color: 0,
                text_len: 0,
                ..window
            },
            caption: String::new(),
            flash: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_image_uses_the_real_handle_and_paints_over_the_hover_color() {
        let mut registry = WindowRegistry::new();
        let screen = [0., 0., 240., 140.];
        registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some(screen);
        let (handle, _) = registry.create(GRID_CLASS).unwrap();
        registry.insert_child(MAIN_WINDOW, handle).unwrap();
        let image = registry
            .register_image(ImageObject::Bitmap(oh_dbpf::Tgi {
                type_id: oh_formats::types::IMAG_PNG,
                group: 0,
                instance: 5,
            }))
            .unwrap();
        let grid = registry.attach_instance(handle).unwrap();
        grid.flags |= 3;
        grid.actual = Some([0., 0., 110., 80.]);
        grid.grid.cells.insert(
            (0, 0),
            grid::Cell {
                image: Some(image),
                bitmap_size: Some([14., 10.]),
                colors: [Some(1), Some(2), Some(3), Some(4)],
                area: Some([5., 5., 72., 31.]),
                ..Default::default()
            },
        );
        let paint = |registry: &WindowRegistry| {
            let mut items = Vec::new();
            collect_windows(registry, screen, Some([16., 15.]), None, Some(&mut items));
            let index = items
                .iter()
                .position(|item| item.window.handle == image)
                .unwrap();
            (items[index - 1].window.fill_color, items[index].window)
        };
        let (fill, image_layer) = paint(&registry);
        assert_eq!(fill, 3);
        assert_eq!(image_layer.corners[0], [6., 13.]);
        assert_eq!(image_layer.size, [14., 10.]);
        let grid = registry.windows.get_mut(&handle).unwrap();
        grid.grid.selected.push((0, 0));
        grid.properties.insert(
            grid::GRID_FLAGS_PROPERTY,
            PropertyValue::Unsigned(SCALE_CONTENTS),
        );
        let (fill, image_layer) = paint(&registry);
        assert_eq!(fill, 2);
        assert_eq!(image_layer.size, [65., 24.]);
        registry.windows.get_mut(&handle).unwrap().flags &= !2;
        assert_eq!(paint(&registry).0, 4);
    }
}
