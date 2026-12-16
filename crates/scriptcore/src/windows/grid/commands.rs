//! The generic grid commands which change cell contents or address cells by
//! local mouse coordinates. Detach and redraw callbacks run outside the lock.
use super::*;
use crate::windows::images::ImageObject;

type Position = (i32, i32);

fn inside(window: &Window, (column, row): Position) -> bool {
    let accepts = |count, value| matches!(count, -1 | 0) || (0..count).contains(&value);
    accepts(signed(window, GRID_COLUMN_COUNT_PROPERTY), column)
        && accepts(signed(window, GRID_ROW_COUNT_PROPERTY), row)
}

fn dimensions(bytes: &[u8]) -> Option<[f32; 2]> {
    let (width, height) = if bytes.starts_with(b"DDS ") {
        let image = oh_formats::texture::parse(bytes).ok()?;
        image.mips().first()?.dimensions()
    } else {
        image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?
    };
    (width > 0 && height > 0).then_some([width as f32, height as f32])
}

impl WindowRegistry {
    pub(in crate::windows) fn grid_image_size(&self, cell: &Cell) -> Option<[f32; 2]> {
        match &self.images.get(&cell.image?)?.source {
            ImageObject::Bitmap(_) => cell.bitmap_size,
            ImageObject::Encoded(bytes) => dimensions(bytes),
            #[cfg(native_stubs)]
            ImageObject::Composited(_, bytes) => dimensions(bytes),
            ImageObject::Thumbnail(image) => Some(image.variants.first()?.extent.map(|n| n as f32)),
            ImageObject::HitMask(_) | ImageObject::CaptureFailed => None,
        }
    }

    /// Coordinates are already rounded to grid-local pixels by the caller.
    /// The far edge of each track belongs to the next track. An empty slot
    /// inside the occupied bounds is still a miss.
    pub(super) fn grid_hit_test(
        &mut self,
        handle: u32,
        x: &mut i32,
        y: &mut i32,
        kind: &mut u32,
    ) -> Option<bool> {
        let point = [*x as f32, *y as f32];
        *kind = 0;
        let contains =
            |r: [f32; 4]| (r[0]..=r[2]).contains(&point[0]) && (r[1]..=r[3]).contains(&point[1]);
        let outer = self.cell_area(handle)?;
        if !contains(outer) {
            return Some(false);
        }
        let client = self.client_area(handle)?;
        let window = self.grid_window(handle)?;
        let mut cell = [0, 0];
        let hit = if contains(client) {
            5
        } else {
            let flags = word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS);
            let headers = GRID_HEADER_COLUMN | GRID_HEADER_ROW;
            if flags & headers != headers {
                return Some(false);
            }
            match (
                (outer[0]..HEADER_COLUMN_WIDTH).contains(&point[0]),
                (outer[1]..HEADER_ROW_HEIGHT).contains(&point[1]),
            ) {
                (true, true) => 4,
                (true, false) => 2,
                (false, true) => 3,
                (false, false) => return Some(false),
            }
        };
        let first = window.grid.first;
        let visible = window.grid.visible;
        let offset = window.grid.offset;
        for axis in 0..2 {
            if hit == 4 || hit == 2 + axis as u32 {
                continue;
            }
            let count = truncate_to_i32(visible[axis].ceil());
            let end = first[axis].wrapping_add(count);
            cell[axis] = end;
            let mut edge = client[axis] + offset[axis];
            for index in first[axis]..end {
                edge += self.track_size(handle, axis, index)?;
                if edge > point[axis] {
                    cell[axis] = index;
                    break;
                }
            }
        }
        if hit == 5
            && !self
                .grid_window(handle)?
                .grid
                .cells
                .contains_key(&(cell[0], cell[1]))
        {
            return Some(false);
        }
        *kind = hit;
        [*x, *y] = cell;
        Some(true)
    }
}

/// The cell owns one reference independently of the script's reference.
pub(super) fn set_image(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    column: i32,
    row: i32,
    image: u32,
) -> Option<bool> {
    let (key, bitmap) = {
        let registry = lock(windows);
        let bitmap = match registry.images.get(&image).map(|entry| &entry.source) {
            Some(ImageObject::Bitmap(key)) => Some(*key),
            Some(ImageObject::Encoded(_) | ImageObject::Thumbnail(_)) => None,
            #[cfg(native_stubs)]
            Some(ImageObject::Composited(..)) => None,
            None | Some(ImageObject::HitMask(_) | ImageObject::CaptureFailed) => {
                return Some(false)
            }
        };
        let window = registry.grid_window(handle)?;
        let key = window.grid.resolve_cell(column, row);
        if !inside(window, key) {
            drop(registry);
            clear_cell(windows, events, handle, key.0, key.1)?;
            return Some(false);
        }
        (key, bitmap)
    };
    // A save resource may take its own locks. Read it before re-entering the
    // registry. A missing extent is an unknown measurement, not a zero size.
    let bitmap_size = bitmap.and_then(|source| {
        crate::windows::thumbnails::with_bytes(source, |bytes| Ok(dimensions(bytes))).ok()??
    });
    ensure_inner(windows, events, handle)?;
    let detach = {
        let mut registry = lock(windows);
        if !registry.images.contains_key(&image) || registry.grid_window(handle).is_none() {
            return Some(false);
        }
        registry.retain_image(image)?;
        registry.remove_cell_text(handle, key);
        let grid = registry.grid_mut(handle)?;
        grid.invalidate_cell_size(key);
        let cell = grid.cells.entry(key).or_default();
        let detach = cell.window.take().zip(grid.inner);
        cell.stretch = [false; 2];
        cell.area = None;
        cell.bitmap_size = bitmap_size;
        if let Some(old) = cell.image.replace(image) {
            registry.release_image(old);
        }
        detach
    };
    if let Some((old, inner)) = detach {
        management::remove_child_with(windows, events, inner, old);
    }
    mark_dirty(windows, events, handle);
    Some(true)
}

#[cfg(all(test, native_stubs))]
#[test]
fn a_composited_cell_measures_the_current_pixels_under_the_retained_handle() {
    let image = |instance, width| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(width, 9)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        ImageObject::Composited(
            oh_dbpf::Tgi {
                type_id: oh_formats::types::IMAG_PNG,
                group: 0,
                instance,
            },
            png.into_inner().into(),
        )
    };
    let mut registry = WindowRegistry::new();
    let (grid, _) = registry.create(GRID_CLASS).unwrap();
    let handle = registry.register_image(image(1, 15)).unwrap();
    let windows = Mutex::new(registry);
    assert_eq!(set_image(&windows, &|_| {}, grid, 0, 0, handle), Some(true));
    let mut registry = lock(&windows);
    registry.release_image(handle);
    let cell = registry.windows[&grid].grid.cells[&(0, 0)];
    assert_eq!(registry.grid_image_size(&cell), Some([15., 9.]));
    registry.images.get_mut(&handle).unwrap().source = image(2, 21);
    assert_eq!(registry.grid_image_size(&cell), Some([21., 9.]));
}

pub(super) fn set_color(
    registry: &mut WindowRegistry,
    handle: u32,
    key: Position,
    command: u32,
    color: u32,
) -> Option<bool> {
    // Cell-format background fields are ordered differently from CellFormat.
    let slot = [0, 3, 2, 1][(command - 43) as usize];
    {
        if !inside(registry.grid_window(handle)?, key) {
            return Some(false);
        }
        let grid = registry.grid_mut(handle)?;
        let cell = grid.cells.entry(key).or_default();
        cell.colors[slot] = Some(color);
    }
    // This command requests repaint only. It does not change the grid's
    // layout flag or dispatch a cell-window state transition.
    registry.layout_text_cells(handle);
    Some(true)
}

/// Delete a slice of the sparse table. The managed wrapper separately owns
/// row/column tags. The native operation moves cell records, not the grid's
/// explicit track sizes, selection coordinates, or row/column extra data.
pub(super) fn delete(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    axis: usize,
    first: i32,
    count: i32,
) -> Option<bool> {
    if count <= 0 {
        return Some(count == 0);
    }
    let end = i64::from(first) + i64::from(count);
    let reindex = |key: Position| {
        let mut position = [key.0, key.1];
        let index = position[axis];
        if index >= first {
            if i64::from(index) < end {
                return None;
            }
            position[axis] = index - count;
        }
        Some((position[0], position[1]))
    };
    let (inner, mut removed) = {
        let mut registry = lock(windows);
        let grid = registry.grid_mut(handle)?;
        let inner = grid.inner;
        let mut removed = Vec::new();
        for (old, mut cell) in std::mem::take(&mut grid.cells) {
            let Some(new) = reindex(old) else {
                grid.invalidate_cell_size(old);
                removed.push((old, cell));
                continue;
            };
            if new != old {
                grid.invalidate_cell_size(old);
                grid.invalidate_cell_size(new);
                cell.area = None;
            }
            grid.cells.insert(new, cell);
        }
        let tracks = if axis == 0 {
            &mut grid.columns
        } else {
            &mut grid.rows
        };
        for (_, track) in tracks.range_mut(first..) {
            track.cached = UNSET;
        }
        if let Some(labels) = registry.grid_text.get_mut(&handle) {
            for (old, mut label) in std::mem::take(labels) {
                if let Some(new) = reindex(old) {
                    if old != new {
                        label.area = None;
                    }
                    labels.insert(new, label);
                }
            }
            if labels.is_empty() {
                registry.grid_text.remove(&handle);
            }
        }
        for (_, cell) in &removed {
            if let Some(image) = cell.image {
                registry.release_image(image);
            }
        }
        (inner, removed)
    };
    if let Some(inner) = inner {
        removed.sort_unstable_by_key(|&((column, row), _)| (row, column));
        for (_, cell) in removed {
            if let Some(window) = cell.window {
                management::remove_child_with(windows, events, inner, window);
            }
        }
    }
    mark_dirty(windows, events, handle);
    Some(true)
}
