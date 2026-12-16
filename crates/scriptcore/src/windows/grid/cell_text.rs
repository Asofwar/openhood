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
            labels.remove(&key);
            if labels.is_empty() {
                self.grid_text.remove(&grid);
            }
        }
    }

    pub(super) fn layout_text_cells(&mut self, grid: u32) {
        let Some(mut cells) = self.grid_text.remove(&grid) else {
            return;
        };
        let client = self.client_area(grid);
        for (&(column, row), label) in &mut cells {
            label.area = client.and_then(|[l, t, r, b]| {
                let [x, y, right, bottom] = self.cell_rect(grid, column, row)?;
                (x < r && y < b && right > l && bottom > t).then_some([x, y, right, bottom])
            });
        }
        self.grid_text.insert(grid, cells);
    }
}

pub(in crate::windows) fn refresh_dirty(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent)) {
    let dirty: Vec<_> = {
        let r = lock(windows);
        r.grid_text
            .keys()
            .copied()
            .filter(|&h| {
                r.grid_window(h)
                    .is_some_and(|w| w.attached && w.loaded_state)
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

fn set_with(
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
        let cell = state.cells.entry(key).or_insert(Cell {
            window: None,
            stretch: [false; 2],
            data: 0,
        });
        // A detach callback may have placed a new window at this position.
        if cell.window.is_some() {
            return None;
        }
        if let Some(track) = state.rows.get_mut(&key.1) {
            track.cached = UNSET;
        }
        if let Some(track) = state.columns.get_mut(&key.0) {
            track.cached = UNSET;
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
