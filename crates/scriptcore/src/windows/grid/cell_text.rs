//! Text cells use the grid's own column and row map. Only grids containing
//! text need a text pass, and none of their labels are window handles.
use super::*;
use crate::windows::WINDOWS;

type Position = (i32, i32);
pub(in crate::windows) type Tables = BTreeMap<u32, BTreeMap<Position, Label>>;

pub(in crate::windows) struct Label {
    pub(in crate::windows) value: String,
    pub(in crate::windows) area: Option<[f32; 4]>,
}

impl GridState {
    pub(super) fn invalidate_cell_size(&mut self, (column, row): Position) {
        if let Some(track) = self.rows.get_mut(&row) {
            track.cached = UNSET;
        }
        if let Some(track) = self.columns.get_mut(&column) {
            track.cached = UNSET;
        }
    }
}

impl WindowRegistry {
    fn cell_text(&self, grid: u32, key: Position) -> Option<&str> {
        self.grid_window(grid)?;
        Some(
            self.grid_text
                .get(&grid)
                .and_then(|cells| cells.get(&key))
                .map_or("", |label| label.value.as_str()),
        )
    }

    pub(super) fn remove_cell_text(&mut self, grid: u32, key: Position) {
        if let Some(labels) = self.grid_text.get_mut(&grid) {
            if labels.remove(&key).is_none() {
                return;
            }
            if labels.is_empty() {
                self.grid_text.remove(&grid);
            }
            if let Some(state) = self.grid_mut(grid) {
                state.invalidate_cell_size(key);
            }
        }
    }

    // The grid can be sparse. Compute each visible track once, without
    // walking all the hidden tracks before the first visible row or column.
    fn visible_tracks(&mut self, grid: u32, axis: usize, origin: f32) -> Option<Vec<[f32; 2]>> {
        let state = &self.grid_window(grid)?.grid;
        let first = state.first[axis];
        let count = (state.visible[axis].ceil() as u32).min(MAX_MEASURED_TRACKS);
        let mut start = origin + state.offset[axis];
        let mut tracks = Vec::with_capacity(count as usize);
        for i in 0..count {
            let end = start + self.track_size(grid, axis, first.checked_add(i as i32)?)?;
            tracks.push([start, end]);
            start = end;
        }
        Some(tracks)
    }

    pub(super) fn layout_text_cells(&mut self, grid: u32) {
        if !self.grid_text.contains_key(&grid)
            && !self
                .grid_window(grid)
                .is_some_and(|w| w.grid.cells.values().any(Cell::paints))
        {
            return;
        }
        let bounds = self.client_area(grid).and_then(|client| {
            let first = self.grid_window(grid)?.grid.first;
            let columns = self.visible_tracks(grid, 0, client[0])?;
            let rows = self.visible_tracks(grid, 1, client[1])?;
            Some((first, columns, rows))
        });
        let rect = |(column, row): Position| {
            bounds.as_ref().and_then(|(first, columns, rows)| {
                let &[x, right] = columns.get(column.checked_sub(first[0])? as usize)?;
                let &[y, bottom] = rows.get(row.checked_sub(first[1])? as usize)?;
                Some([x, y, right, bottom])
            })
        };
        if let Some(cells) = self.grid_text.get_mut(&grid) {
            for (&key, label) in cells {
                label.area = rect(key);
            }
        }
        if let Some(state) = self.grid_mut(grid) {
            for (&key, cell) in &mut state.cells {
                if cell.paints() {
                    cell.area = rect(key);
                }
            }
        }
    }
}

/// The drawing pass lays out each grid that a new size, a scroll or a new cell
/// has made stale, whatever its cells hold.
pub(in crate::windows) fn refresh_dirty(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent)) {
    let dirty: Vec<_> = {
        let r = lock(windows);
        r.windows
            .iter()
            .filter_map(|(&h, w)| {
                (w.class == GRID_CLASS && !w.factory && w.attached && w.loaded_state).then_some(h)
            })
            .collect()
    };
    for handle in dirty {
        refresh(windows, events, handle);
    }
}

pub(crate) fn get(grid: u32, column: i32, row: i32) -> *mut core::ffi::c_void {
    let units = {
        let r = lock(&WINDOWS);
        let Some(value) = r.cell_text(grid, (column, row)) else {
            return std::ptr::null_mut();
        };
        value.encode_utf16().collect::<Vec<_>>()
    };
    crate::resources::task_string(&units, 0u16).map_or(std::ptr::null_mut(), |ptr| ptr.cast())
}

pub(crate) fn set(grid: u32, column: i32, row: i32, value: Option<Vec<u16>>) {
    if let Some(value) = value {
        set_with(
            &WINDOWS,
            &crate::windows::send_to_script,
            grid,
            column,
            row,
            String::from_utf16_lossy(&value),
        );
    }
}

pub(super) fn set_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
    value: String,
) -> Option<()> {
    let (key, valid, replaces_window) = {
        let r = lock(windows);
        let target = r.grid_window(grid)?;
        let key = target.grid.resolve_cell(column, row);
        let inside =
            |count: i32, index: i32| matches!(count, 0 | -1) || (0..count).contains(&index);
        let valid = inside(signed(target, GRID_COLUMN_COUNT_PROPERTY), key.0)
            && inside(signed(target, GRID_ROW_COUNT_PROPERTY), key.1);
        let replaces_window = target
            .grid
            .cells
            .get(&key)
            .is_some_and(|cell| cell.window.is_some());
        (key, valid, replaces_window)
    };
    if !valid || replaces_window {
        clear_cell(windows, events, grid, key.0, key.1)?;
        if !valid {
            return None;
        }
    }
    {
        let mut r = lock(windows);
        let state = r.grid_mut(grid)?;
        let cell = state.cells.entry(key).or_default();
        // A detach callback may have placed a new window at this position.
        if cell.window.is_some() {
            return None;
        }
        let image = cell.image.take();
        cell.bitmap_size = None;
        cell.area = None;
        state.invalidate_cell_size(key);
        if let Some(image) = image {
            r.release_image(image);
        }
        r.grid_text
            .entry(grid)
            .or_default()
            .insert(key, Label { value, area: None });
    }
    mark_dirty(windows, events, grid);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{add_child, MAIN_WINDOW, TEXT_CLASS};

    #[test]
    fn sparse_text_layout_starts_at_the_first_visible_track() {
        let mut r = WindowRegistry::new();
        let (grid, _) = r.create(GRID_CLASS).unwrap();
        let windows = Mutex::new(r);
        let events = |_: UiEvent| {};
        let row = i32::MAX - 1;
        add_child(&windows, &events, MAIN_WINDOW, grid);
        store_area(&windows, &events, grid, [0., 0., 240., 80.]);
        set_with(&windows, &events, grid, 0, 0, "first".into()).unwrap();
        set_with(&windows, &events, grid, 0, row, "last".into()).unwrap();
        let mut r = lock(&windows);
        let state = r.grid_mut(grid).unwrap();
        state.first = [0, row];
        state.visible = [1., 1.];
        state.offset = [0., -2.];
        r.layout_text_cells(grid);
        assert_eq!(r.grid_text[&grid][&(0, 0)].area, None);
        let area = r.grid_text[&grid][&(0, row)].area.unwrap();
        assert_eq!(area[1], r.client_area(grid).unwrap()[1] - 2.);
    }

    /// The list of towns in the main menu: filled in a grid of one row, made
    /// larger, then scrolled.
    #[test]
    fn a_resized_or_scrolled_grid_of_windows_is_laid_out_with_the_next_frame() {
        let mut r = WindowRegistry::new();
        let (grid, _) = r.create(GRID_CLASS).unwrap();
        let entries: Vec<_> = (0..5).map(|_| r.create(TEXT_CLASS).unwrap().0).collect();
        let windows = Mutex::new(r);
        let events = |_: UiEvent| {};
        add_child(&windows, &events, MAIN_WINDOW, grid);
        store_area(&windows, &events, grid, [0., 0., 240., 20.]);
        for (row, &entry) in (0..).zip(&entries) {
            set_cell_window(&windows, &events, grid, 0, row, entry, true);
        }
        refresh(&windows, &events, grid);
        let shown = || {
            let r = lock(&windows);
            (0..entries.len())
                .filter(|&row| r.windows[&entries[row]].flags & 1 != 0)
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(), [0]);

        store_area(&windows, &events, grid, [0., 0., 240., 60.]);
        refresh_dirty(&windows, &events);
        assert_eq!(shown(), [0, 1, 2]);

        scroll_cells(&windows, &events, grid, 1, 2).unwrap();
        refresh_dirty(&windows, &events);
        assert_eq!(shown(), [2, 3, 4]);
    }

    #[test]
    fn text_shares_coordinates_and_replacement_with_window_cells() {
        let mut r = WindowRegistry::new();
        let (grid, _) = r.create(GRID_CLASS).unwrap();
        let (child, _) = r.create(TEXT_CLASS).unwrap();
        let windows = Mutex::new(r);
        let events = |_: UiEvent| {};
        add_child(&windows, &events, MAIN_WINDOW, grid);
        store_area(&windows, &events, grid, [0., 0., 240., 80.]);
        set_with(&windows, &events, grid, 0, i32::MAX, "first".into()).unwrap();
        set_with(&windows, &events, grid, 0, i32::MAX, "second".into()).unwrap();
        refresh_dirty(&windows, &events);
        {
            let r = lock(&windows);
            assert_eq!(r.cell_text(grid, (0, 1)), Some("second"));
            assert_eq!(r.cell_text(grid, (1, 0)), Some(""));
            assert_eq!(r.cell_text(child, (0, 0)), None);
            assert!(r.grid_text[&grid][&(0, 0)].area.is_some());
            assert!(r.windows[&grid].grid.cells[&(0, 0)].window.is_none());
        }
        set_cell_window(&windows, &events, grid, 0, 0, child, true);
        assert_eq!(lock(&windows).cell_text(grid, (0, 0)), Some(""));
        set_with(&windows, &events, grid, 0, 0, "new".into()).unwrap();
        assert!(lock(&windows).windows[&child].parent.is_none());
        clear_all_cells(&windows, &events, grid).unwrap();
        assert!(lock(&windows).grid_text.is_empty());
    }
}
