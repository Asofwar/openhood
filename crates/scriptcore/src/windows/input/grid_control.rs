//! The grid's own mouse procedure. It selects cells, forwards draw states to
//! their windows and reports clicks and hovering as commands of the grid.
use super::*;
use std::time::{Duration, Instant};

const SELECTION_CHANGED: u32 = 0x9a15_52d2;
const SINGLE_CLICK: u32 = 0x9a15_52d3;
const DOUBLE_CLICK: u32 = 0x9a15_52d4;
const MOUSE_OVER: u32 = 0x9a15_52d6;
/// `MultipleSelectionIsToggle` and `AcceptKeyboardModifiers`.
const TOGGLES: u32 = 0x80_0000;
const MODIFIERS: u32 = 0x800_0000;
const SHIFT: i32 = 1;
const CONTROL: i32 = 2;
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(500);
/// A header press selects a whole row or column. OpenHood stops at this many
/// cells, as the layout pass does.
const MAX_HEADER_CELLS: i32 = 1 << 16;

impl Router<'_> {
    pub(super) fn grid_control(&self, event: UiEvent) -> bool {
        if !matches!(event.kind, DOWN | MOVE | UiMouseV1::WHEEL)
            || !lock(self.windows)
                .grid_window(event.window)
                .is_some_and(|w| w.attached)
        {
            return false;
        }
        let point = [event.area[0], event.area[1]];
        let handled = match event.kind {
            DOWN => self.press_grid(event, point, Instant::now()),
            MOVE => self.hover_grid(event.window, point),
            // Each 100 units move the rows by one.
            _ => grid::scroll_cells(
                self.windows,
                &|e| self.notify(e),
                event.window,
                1,
                event.argument / -100,
            ),
        };
        handled.unwrap_or_else(|| {
            trace_property_failure("Grid mouse procedure", event.window, event.kind);
            crate::saved_native_reader::record_initialization_stub("UIManager_GridGenericImpl");
            false
        })
    }

    fn notify(&self, event: UiEvent) {
        self.script(event);
    }

    /// Report a cell to the grid's own script, then to its parents.
    fn grid_command(&self, grid: u32, kind: u32, (hit, cell): grid::Spot, keys: [i32; 2]) {
        let destination = lock(self.windows)
            .windows
            .get(&grid)
            .and_then(|w| w.parent)
            .unwrap_or(0);
        command(
            self.windows,
            self.callback,
            UiEvent {
                window: grid,
                kind,
                source: grid,
                destination,
                argument: cell.0,
                second: cell.1,
                third: hit as i32,
                area: [keys[0] as f32, keys[1] as f32, 0., 0.],
            },
        );
    }

    fn press_grid(&self, event: UiEvent, point: [f32; 2], now: Instant) -> Option<bool> {
        let grid = event.window;
        let events = |e: UiEvent| self.notify(e);
        let select = |cell: (i32, i32), on| {
            grid::select_cell(self.windows, &events, grid, cell.0, cell.1, on)
        };
        let (spot, flags, limit, anchor, counts, bounds, quick) = {
            let mut r = lock(self.windows);
            // A miss leaves the cell unset.
            let spot = r.grid_hit_test(grid, point)?.unwrap_or((0, grid::NO_CELL));
            let w = r.grid_window(grid)?;
            let flags = w.word_or(grid::GRID_FLAGS_PROPERTY, grid::GRID_DEFAULT_FLAGS);
            let count = |property| w.word_or(property, 0) as i32;
            let counts = [
                count(grid::GRID_COLUMN_COUNT_PROPERTY),
                count(grid::GRID_ROW_COUNT_PROPERTY),
            ];
            let (limit, anchor) = (w.grid.selection[1], w.grid.selected.last().copied());
            let bounds = w.grid.last_cell();
            let last = r.grid_mut(grid)?.pressed.replace(now);
            let quick =
                last.is_some_and(|last| now.saturating_duration_since(last) < DOUBLE_CLICK_TIME);
            (spot, flags, limit, anchor, counts, bounds, quick)
        };
        let keys = if flags & MODIFIERS != 0 {
            event.third
        } else {
            0
        };
        let (range, toggle) = (keys & SHIFT != 0, keys & CONTROL != 0);
        let (hit, cell) = spot;
        match hit {
            grid::CELL_AREA if range && !toggle => {
                // From the last selected cell to this one, in any direction.
                let from = anchor.unwrap_or(cell);
                for column in from.0.min(cell.0)..=from.0.max(cell.0) {
                    for row in from.1.min(cell.1)..=from.1.max(cell.1) {
                        select((column, row), true)?;
                    }
                }
            }
            grid::CELL_AREA if (toggle && !range) || (flags & TOGGLES != 0 && limit > 1) => {
                let selected =
                    grid::is_selected(&lock(self.windows).grid_window(grid)?.grid, cell.0, cell.1);
                select(cell, !selected)?;
            }
            grid::CELL_AREA if !range && !toggle => {
                grid::clear_selection(self.windows, &events, grid)?;
                select(cell, true)?;
            }
            // A row heading selects the row's cells, a column heading the
            // column's.
            2 | 3 => {
                let axis = usize::from(hit == 3);
                grid::clear_selection(self.windows, &events, grid)?;
                let last = match counts[axis] {
                    -1 => bounds[axis],
                    count => count,
                };
                if !(0..=MAX_HEADER_CELLS).contains(&last) {
                    return None;
                }
                for index in 0..=last {
                    let cell = if axis == 0 {
                        (index, cell.1)
                    } else {
                        (cell.0, index)
                    };
                    select(cell, true)?;
                }
            }
            _ => {}
        }
        let changed = {
            let mut r = lock(self.windows);
            let Some(state) = r.grid_mut(grid) else {
                return Some(hit != 0);
            };
            std::mem::replace(&mut state.clicked, spot) != spot
        };
        let modal = lock(self.windows).modals.contains(&grid);
        if modal {
            // A grid shown as a modal list closes instead of reporting.
            if matches!(hit, 0 | grid::CELL_AREA) {
                management::modal_with(
                    self.windows,
                    &events,
                    &|h| self.focus(0, (h != 0).then_some(h)),
                    grid,
                    false,
                );
            }
            return Some(hit != 0);
        }
        let keys = [event.argument, event.third];
        if quick && !changed {
            self.grid_command(grid, DOUBLE_CLICK, spot, keys);
        } else {
            self.grid_command(grid, SINGLE_CLICK, spot, keys);
            if changed {
                self.selection_changed(grid);
            }
        }
        Some(hit != 0)
    }

    fn selection_changed(&self, grid: u32) {
        let (id, destination) = {
            let r = lock(self.windows);
            let Some(w) = r.windows.get(&grid) else {
                return;
            };
            let id = match w.word_or(COMMAND, 0) {
                0 => w.id,
                command => command,
            };
            (id, w.parent.unwrap_or(0))
        };
        command(
            self.windows,
            self.callback,
            UiEvent {
                source: grid,
                destination,
                ..window_event(grid, SELECTION_CHANGED, id as i32)
            },
        );
    }

    fn hover_grid(&self, grid: u32, point: [f32; 2]) -> Option<bool> {
        let (spot, old) = {
            let mut r = lock(self.windows);
            let spot = r.grid_hit_test(grid, point)?;
            (spot, r.grid_window(grid)?.grid.hovered)
        };
        if spot == Some(old) {
            return Some(old.0 != 0);
        }
        if let Some(spot) = spot {
            self.grid_command(grid, MOUSE_OVER, spot, [0, 0]);
        }
        let new = spot.unwrap_or((0, grid::NO_CELL));
        // The handler above can take the grid away.
        if lock(self.windows).grid_window(grid).is_none() {
            return Some(new.0 != 0);
        }
        self.highlight(grid, new.1)?;
        lock(self.windows).grid_mut(grid)?.hovered = new;
        Some(new.0 != 0)
    }

    /// Move draw state 2 from the last hovered cell's window to this one's.
    fn highlight(&self, grid: u32, cell: (i32, i32)) -> Option<()> {
        let events = |e: UiEvent| self.notify(e);
        let old = lock(self.windows).grid_window(grid)?.grid.hovered.1;
        grid::change_cell_state(self.windows, &events, grid, old, &|state| state & !7)?;
        grid::change_cell_state(self.windows, &events, grid, cell, &|state| (state & !5) | 2)
    }

    pub(super) fn leave_grid(&self, grid: u32) {
        if lock(self.windows).grid_window(grid).is_none() {
            return;
        }
        if self.highlight(grid, grid::NO_CELL).is_none() {
            trace_property_failure("Grid mouse procedure", grid, FOCUS);
            crate::saved_native_reader::record_initialization_stub("UIManager_GridGenericImpl");
        }
        if let Some(state) = lock(self.windows).grid_mut(grid) {
            state.hovered.0 = 0;
        }
    }
}

#[cfg(test)]
mod tests;
