//! The grid window (`Grid`, constructor `0x52B2D0`) behind
//! `UIManager_GridGenericImpl`: the cell table, the column and row sizes,
//! the cell windows inside the grid's own child window and the layout pass
//! that places them. See `docs/scriptcore/UIManager.md`, «Сетка».

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use super::PropertyValue;
use super::{
    add_child, deliver, family, lock, move_window, set_flag, store_area, window_event, Family,
    UiEvent, Window, WindowRegistry, BUTTON_STATE_FLAG, BUTTON_STATE_PROPERTY, GRID_CLASS,
    NEW_WINDOW_FLAGS, SHADE_COLOR_PROPERTY, STATE_MESSAGE, WINDOW_CLASS,
};

pub(super) const GRID_FLAGS_PROPERTY: u32 = 0xeec2_b000;
pub(super) const GRID_GUTTERS_PROPERTY: u32 = 0xeec2_b001;
/// `CellGutter` (`+0x280`), 1 on each side from the constructor.
pub(super) const GRID_CELL_GUTTER_PROPERTY: u32 = 0xeec2_b005;
pub(super) const GRID_DEFAULT_COLUMN_WIDTH_PROPERTY: u32 = 0xeec2_b00c;
pub(super) const GRID_DEFAULT_ROW_HEIGHT_PROPERTY: u32 = 0xeec2_b00d;
pub(super) const GRID_COLUMN_COUNT_PROPERTY: u32 = 0xeec2_b00e;
pub(super) const GRID_ROW_COUNT_PROPERTY: u32 = 0xeec2_b00f;
/// The default cell format (`+0x3B0`), whose alignment bytes place a cell
/// window that does not stretch.
pub(super) const GRID_CELL_FORMAT_PROPERTY: u32 = 0xeec2_b010;
/// `ClipGutter` (`+0x270`), zero from the constructor.
pub(super) const GRID_CLIP_GUTTER_PROPERTY: u32 = 0xeec2_b011;
/// `GridFlags` from the grid constructor (`0x52B2D0`, `+0x254`).
pub(super) const GRID_DEFAULT_FLAGS: u32 = 0x0801_9be6;
const GRID_HORIZONTAL_SCROLLBAR: u32 = 2;
const GRID_VERTICAL_SCROLLBAR: u32 = 4;
/// A header row above the cells, `+0x290` (20) high.
const GRID_HEADER_ROW: u32 = 8;
/// A header column left of the cells, `+0x294` (80) wide.
const GRID_HEADER_COLUMN: u32 = 0x10;
const GRID_DRAW_PAST_LAST_COLUMN: u32 = 0x8000;
const GRID_DRAW_PAST_LAST_ROW: u32 = 0x1_0000;
const GRID_SMOOTH_SCROLLING: u32 = 0x200_0000;
/// `ForwardDrawStates`: a selected cell's window gets draw state 8.
const GRID_FORWARD_DRAW_STATES: u32 = 0x100_0000;
/// The header sizes (`+0x290`, `+0x294`), which no property sets.
const HEADER_ROW_HEIGHT: f32 = 20.0;
const HEADER_COLUMN_WIDTH: f32 = 80.0;
/// Window flag `0x10000` (`+0x70`): the scroll bar shows without a count.
const ALWAYS_SCROLL: u32 = 0x1_0000;
/// Flags the grid constructor gives its cell window (`0x524200`).
const CELL_WINDOW_FLAGS: u32 = 0x10 | 0x400;
/// `-1.0`, the unset size of a column or row (`0xFAA210`).
const UNSET: f32 = -1.0;
/// The most columns or rows one layout pass measures in OpenHood.
const MAX_MEASURED_TRACKS: u32 = 1 << 16;
/// `0x3D4CCCCD`: a partly visible cell counts when more than this part shows.
const PARTLY_VISIBLE: f32 = 0.05;
/// `2^-16` (`0x100DE2C`), the tolerance of the extra data scope.
const SCOPE_TOLERANCE: f32 = 1.525_878_9e-5;

/// The operations of `UIManager_GridGenericImpl` (`0x77C030`, jump table
/// `0x77C950` indexed by the operation minus one) that OpenHood models.
pub(super) const GRID_SCROLL_CELL_H: u32 = 1;
pub(super) const GRID_SCROLL_CELL_V: u32 = 2;
pub(super) const GRID_SCROLL_TO_COLUMN: u32 = 5;
pub(super) const GRID_SCROLL_TO_ROW: u32 = 6;
pub(super) const GRID_SCROLL_TO_CELL: u32 = 7;
pub(super) const GRID_GET_SELECTION: u32 = 9;
pub(super) const GRID_SET_SELECTION: u32 = 10;
pub(super) const GRID_CLEAR_SELECTION: u32 = 11;
pub(super) const GRID_SET_SELECTION_RULE: u32 = 8;
pub(super) const GRID_CLEAR_CELL: u32 = 12;
pub(super) const GRID_CLEAR_ALL_CELLS: u32 = 13;
pub(super) const GRID_GET_CELL_WINDOW: u32 = 14;
pub(super) const GRID_SET_CELL_WINDOW: u32 = 15;
pub(super) const GRID_GET_COLUMN_WIDTH: u32 = 18;
pub(super) const GRID_SET_COLUMN_WIDTH: u32 = 19;
pub(super) const GRID_GET_ROW_HEIGHT: u32 = 20;
pub(super) const GRID_SET_ROW_HEIGHT: u32 = 21;
pub(super) const GRID_GET_EXTRA_DATA: u32 = 22;
pub(super) const GRID_SET_EXTRA_DATA: u32 = 23;
pub(super) const GRID_MAKE_CELL_VISIBLE: u32 = 24;
pub(super) const GRID_IS_CELL_VISIBLE: u32 = 25;
pub(super) const GRID_GET_FIRST_VISIBLE_CELL: u32 = 28;
pub(super) const GRID_SET_FIRST_VISIBLE_CELL: u32 = 29;
pub(super) const GRID_ADD_TO_SELECTION: u32 = 31;
pub(super) const GRID_GET_VISIBLE_COUNT: u32 = 32;
pub(super) const GRID_REFRESH: u32 = 33;
/// Set and get of the plain, selected, highlighted and disabled
/// background colours, in pairs from 34 to 41.
pub(super) const GRID_COLORS: std::ops::RangeInclusive<u32> = 34..=41;
pub(super) const GRID_IS_CELL_SELECTED: u32 = 42;
pub(super) const GRID_SCROLL_UNITS_H: u32 = 47;
pub(super) const GRID_SCROLL_UNITS_V: u32 = 48;
pub(super) const GRID_HORIZONTAL_SCROLL_METRICS: u32 = 49;
pub(super) const GRID_VERTICAL_SCROLL_METRICS: u32 = 50;

/// The window messages of a detach (`0x50C7E0`).
const DETACH_MESSAGE: u32 = 0x11;

/// The layout pass counter (`0x11CD0CC`), shared by all grids: a pass
/// inside two others does nothing, and only the outermost places cells.
static LAYOUT_DEPTH: AtomicU32 = AtomicU32::new(0);

/// One cell of the table (`+0x380`, 0x1C bytes): kind 1 holds a window
/// (`+0xC`) with its stretch flags (`+0x18` bits 1 and 2), kind 0 only the
/// extra data (`+0x14`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cell {
    pub(super) window: Option<u32>,
    pub(super) stretch: [bool; 2],
    pub(super) data: u32,
}

/// The size of a column (`+0x320`) or row (`+0x350`): the size set through
/// `SetColumnWidth` or `SetRowHeight` (`+0x30`) and the size measured from
/// the cells (`+0x34`), both -1 when unset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Track {
    pub(super) size: f32,
    pub(super) cached: f32,
}

/// Grid fields that only `UIManager_GridGenericImpl` reaches, as the grid
/// constructor (`0x52B2D0`) sets them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct GridState {
    /// The selection rule and the most cells selected (`+0x30C`, `+0x310`):
    /// 1 and `0x7FFFFFFF`.
    pub(super) selection: [i32; 2],
    /// The selected cells in order (`+0x314`, a list).
    pub(super) selected: Vec<(i32, i32)>,
    /// The first visible column and row (`+0x2A8`, `+0x2B0`): 0.
    pub(super) first: [i32; 2],
    /// The smooth scroll offsets into them (`+0x2AC`, `+0x2B4`): 0.
    pub(super) offset: [f32; 2],
    /// The background colours: plain, selected, highlighted and disabled
    /// (`+0x3B8`, `+0x3D0`, `+0x3C8`, `+0x3C0`): 0.
    pub(super) colors: [u32; 4],
    /// The child window that holds the cell windows (`+0x4E4`).
    pub(super) inner: Option<u32>,
    /// The cell table by column and row.
    pub(super) cells: BTreeMap<(i32, i32), Cell>,
    pub(super) columns: BTreeMap<i32, Track>,
    pub(super) rows: BTreeMap<i32, Track>,
    /// Extra data of columns (`+0x434`), rows (`+0x414`) and the grid
    /// (`+0x454`).
    pub(super) column_data: BTreeMap<i32, u32>,
    pub(super) row_data: BTreeMap<i32, u32>,
    pub(super) data: u32,
    /// The visible columns and rows, a partly visible one as a fraction
    /// (`+0x2B8`, `+0x2BC`): 1 from the constructor.
    pub(super) visible: [f32; 2],
    /// Width and height of the cell area, then of the client area
    /// (`+0x298` to `+0x2A4`): 1 from the constructor.
    pub(super) extents: [f32; 4],
}

impl Default for GridState {
    fn default() -> Self {
        Self {
            selection: [1, i32::MAX],
            selected: Vec::new(),
            first: [0; 2],
            offset: [0.0; 2],
            colors: [0; 4],
            inner: None,
            cells: BTreeMap::new(),
            columns: BTreeMap::new(),
            rows: BTreeMap::new(),
            column_data: BTreeMap::new(),
            row_data: BTreeMap::new(),
            data: 0,
            visible: [1.0; 2],
            extents: [1.0; 4],
        }
    }
}

impl GridState {
    /// `0x527D80`: the last column and row that hold a cell, zero for an
    /// empty table.
    pub(super) fn last_cell(&self) -> [i32; 2] {
        let column = self.cells.keys().map(|&(column, _)| column).max();
        let row = self.cells.keys().map(|&(_, row)| row).max();
        [column.unwrap_or(0), row.unwrap_or(0)]
    }
}

/// `cvttss2si`: the integer part, or `0x80000000` when it does not fit.
pub(super) fn truncate_to_i32(value: f32) -> i32 {
    if value.is_nan() || value >= 2_147_483_648.0 || value < -2_147_483_648.0 {
        i32::MIN
    } else {
        value as i32
    }
}

/// `fistp qword` with truncation, of which the low half is kept.
pub(super) fn truncate_to_low_u32(value: f32) -> u32 {
    if value.is_nan() || value >= 9.223_372e18 || value < -9.223_372e18 {
        0
    } else {
        value as i64 as u32
    }
}

/// The sum of two `f32` values as the x87 unit keeps it before a store.
fn wide_sum(left: f32, right: f32) -> f64 {
    f64::from(left) + f64::from(right)
}

/// `0x524F50` (column) and `0x524FE0` (row): the smooth offset goes to
/// zero, and a new first cell is clamped below the count when the grid
/// draws past its last cell, and otherwise below the last cell plus one
/// (`0x527D80`). The row is also kept from going below zero.
fn grid_scroll_to(grid: &mut GridState, axis: usize, mut cell: i32, count: i32, past: bool) {
    grid.offset[axis] = 0.0;
    if cell == grid.first[axis] {
        return;
    }
    let limit = if past {
        (count > 0 && count != -1).then_some(count)
    } else {
        Some(grid.last_cell()[axis].wrapping_add(1))
    };
    if let Some(limit) = limit {
        if cell >= limit {
            cell = limit - 1;
        }
    }
    if axis == 1 && cell <= 0 {
        cell = 0;
    }
    grid.first[axis] = cell;
}

/// What `0x525490` does with a cell window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Placement {
    /// Outside the visible cells: window flag 1 is cleared.
    Hide,
    /// The new requested area, then window flag 1 is set.
    Show([f32; 4]),
}

fn word(window: &Window, property: u32, default: u32) -> u32 {
    window
        .properties
        .get(&property)
        .and_then(PropertyValue::word)
        .unwrap_or(default)
}

fn signed(window: &Window, property: u32) -> i32 {
    word(window, property, u32::MAX) as i32
}

fn float(window: &Window, property: u32, default: f32) -> Option<f32> {
    match window.properties.get(&property) {
        Some(PropertyValue::Float(value)) => Some(*value),
        Some(_) => None,
        None => Some(default),
    }
}

fn rect(window: &Window, property: u32, default: f32) -> Option<[f32; 4]> {
    match window.properties.get(&property) {
        Some(PropertyValue::Rect(rect)) => Some(*rect),
        Some(_) => None,
        None => Some([default; 4]),
    }
}

impl WindowRegistry {
    /// The grid constructor (`0x52B2D0`) makes a plain window (`0x515C80`),
    /// gives it shade colour 0 and flags `0x10` and `0x400` (`0x524200`) and
    /// adds it as the grid's first child (`0x514FA0`).
    pub(super) fn add_grid_cell_window(&mut self, grid: u32) -> Option<()> {
        let inner = self.allocate()?;
        let mut window = Window::new(WINDOW_CLASS);
        window.flags = NEW_WINDOW_FLAGS | CELL_WINDOW_FLAGS;
        window
            .properties
            .insert(SHADE_COLOR_PROPERTY, PropertyValue::Unsigned(0));
        self.windows.insert(inner, window);
        self.insert_child(grid, inner)?;
        self.windows.get_mut(&grid)?.grid.inner = Some(inner);
        Some(())
    }

    fn grid_window(&self, handle: u32) -> Option<&Window> {
        self.windows
            .get(&handle)
            .filter(|window| window.class == GRID_CLASS && !window.factory)
    }

    fn grid_mut(&mut self, handle: u32) -> Option<&mut GridState> {
        self.windows
            .get_mut(&handle)
            .filter(|window| window.class == GRID_CLASS && !window.factory)
            .map(|window| &mut window.grid)
    }

    /// Slot `0x1C` (`0x5243C0`): the area in use less `Gutters`, from the
    /// gutters' top left corner.
    fn cell_area(&self, grid: u32) -> Option<[f32; 4]> {
        let window = self.grid_window(grid)?;
        let [left, top, right, bottom] = window.actual?;
        let gutters = rect(window, GRID_GUTTERS_PROPERTY, 5.0)?;
        Some([
            gutters[0],
            gutters[1],
            (right - left) - gutters[2],
            (bottom - top) - gutters[3],
        ])
    }

    /// Slot `0x20` (`0x524430`): the cell area moved past the header row
    /// (flag 8) and header column (flag `0x10`). The grid's own scroll bars
    /// (`+0x458`, `+0x45C`) would take their size off; OpenHood never makes
    /// them (see [`Self::refresh_layout`]).
    fn client_area(&self, grid: u32) -> Option<[f32; 4]> {
        let window = self.grid_window(grid)?;
        let flags = word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS);
        let mut area = self.cell_area(grid)?;
        if flags & GRID_HEADER_ROW != 0 {
            area[1] += HEADER_ROW_HEIGHT;
        }
        if flags & GRID_HEADER_COLUMN != 0 {
            area[0] += HEADER_COLUMN_WIDTH;
        }
        Some(area)
    }

    /// The width (`axis` 0) or height (1) a cell asks for (`0x528660`,
    /// `0x52E130`): the window's area in use, or the default size for a
    /// cell without a window, plus both cell gutters.
    fn cell_extent(&self, grid: u32, column: i32, row: i32, axis: usize) -> Option<f64> {
        let window = self.grid_window(grid)?;
        let default = default_size(window, axis)?;
        let gutters = rect(window, GRID_CELL_GUTTER_PROPERTY, 1.0)?;
        let content = match window.grid.cells.get(&(column, row)) {
            Some(Cell {
                window: Some(cell), ..
            }) => {
                let area = self.windows.get(cell)?.actual?;
                area[axis + 2] - area[axis]
            }
            _ => default,
        };
        Some(wide_sum(gutters[axis + 2], gutters[axis]) + f64::from(content))
    }

    /// `0x52DFD0` (columns) and `0x52F500` (rows). A set size wins, then a
    /// measured one. Without an entry a column or row that holds no cell
    /// has the default size (`DefaultColumnWidth`, `DefaultRowHeight`);
    /// otherwise the largest cell (at least the default, which for rows is
    /// the client height divided by a positive `RowCount`) is measured and
    /// kept (`0x52CD80`, `0x52CBD0`).
    pub(super) fn track_size(&mut self, grid: u32, axis: usize, index: i32) -> Option<f32> {
        let window = self.grid_window(grid)?;
        let plain = default_size(window, axis)?;
        let mut start = plain;
        if axis == 1 {
            let count = signed(window, GRID_ROW_COUNT_PROPERTY);
            if count != 0 && count != -1 {
                start = window.grid.extents[3] / count as f32;
            }
        }
        let tracks = if axis == 0 {
            &window.grid.columns
        } else {
            &window.grid.rows
        };
        let members: Vec<(i32, i32)> = window
            .grid
            .cells
            .keys()
            .copied()
            .filter(|&(column, row)| if axis == 0 { column } else { row } == index)
            .collect();
        match tracks.get(&index) {
            Some(track) if track.size != UNSET => return Some(track.size),
            Some(track) if track.cached != UNSET => return Some(track.cached),
            Some(_) => {}
            None if members.is_empty() => return Some(plain),
            None => {}
        }
        let mut largest = start;
        for (column, row) in members {
            let extent = self.cell_extent(grid, column, row, axis)?;
            if extent > f64::from(largest) {
                largest = extent as f32;
            }
        }
        let state = self.grid_mut(grid)?;
        let tracks = if axis == 0 {
            &mut state.columns
        } else {
            &mut state.rows
        };
        tracks
            .entry(index)
            .or_insert(Track {
                size: UNSET,
                cached: UNSET,
            })
            .cached = largest;
        Some(largest)
    }

    /// `0x52F4B0` and `0x531980`: the sizes of `count` columns or rows from
    /// `start`, summed in `f32`.
    pub(super) fn track_sum(
        &mut self,
        grid: u32,
        axis: usize,
        start: i32,
        count: i32,
    ) -> Option<f32> {
        let mut sum = 0.0_f32;
        for index in 0..count.max(0) {
            sum += self.track_size(grid, axis, start.wrapping_add(index))?;
        }
        Some(sum)
    }

    /// `0x530BD0` (slot `0x1C0`): the cell's rectangle in the cell window,
    /// less the hidden columns and rows, moved by the client area origin and
    /// the smooth offsets.
    fn cell_rect(&mut self, grid: u32, column: i32, row: i32) -> Option<[f32; 4]> {
        let left = self.track_sum(grid, 0, 0, column)?;
        let right = left + self.track_size(grid, 0, column)?;
        let first = self.grid_window(grid)?.grid.first;
        let skipped_x = if first[0] != 0 {
            self.track_sum(grid, 0, 0, first[0])?
        } else {
            0.0
        };
        let top = self.track_sum(grid, 1, 0, row)?;
        let bottom = top + self.track_size(grid, 1, row)?;
        let skipped_y = if first[1] != 0 {
            self.track_sum(grid, 1, 0, first[1])?
        } else {
            0.0
        };
        let (dx, dy) = (-0.0 - skipped_x, -0.0 - skipped_y);
        let client = self.client_area(grid)?;
        let offset = self.grid_window(grid)?.grid.offset;
        Some([
            (left + dx + client[0]) + offset[0],
            (top + dy + client[1]) + offset[1],
            (right + dx + client[0]) + offset[0],
            (bottom + dy + client[1]) + offset[1],
        ])
    }

    /// `0x525490`: a cell window outside the visible cells (`0x523C00`,
    /// first cell plus the visible counts rounded up) is hidden. Otherwise
    /// its area starts at the cell rectangle inside the cell gutters, in
    /// the cell window's coordinates, keeps its size and stretches to the
    /// cell's right and bottom edges as asked. A window that does not
    /// stretch at all is aligned by the default cell format (left, centred
    /// vertically).
    fn placement(
        &mut self,
        grid: u32,
        column: i32,
        row: i32,
        cell: u32,
        stretch: [bool; 2],
    ) -> Option<Placement> {
        let state = &self.grid_window(grid)?.grid;
        let end = [
            state.first[0].wrapping_add(f64::from(state.visible[0]).ceil() as i64 as i32),
            state.first[1].wrapping_add(f64::from(state.visible[1]).ceil() as i64 as i32),
        ];
        if column < state.first[0] || row < state.first[1] || column >= end[0] || row >= end[1] {
            return Some(Placement::Hide);
        }
        let rect_in_grid = self.cell_rect(grid, column, row)?;
        let window = self.grid_window(grid)?;
        let client = self.client_area(grid)?;
        let clip = rect(window, GRID_CLIP_GUTTER_PROPERTY, 0.0)?;
        let gutter = rect(window, GRID_CELL_GUTTER_PROPERTY, 1.0)?;
        let format = window.properties.contains_key(&GRID_CELL_FORMAT_PROPERTY);
        let dx = clip[0] - client[0];
        let dy = clip[1] - client[1];
        let left = gutter[0] + (dx + rect_in_grid[0]);
        let top = gutter[1] + (dy + rect_in_grid[1]);
        let right = (dx + rect_in_grid[2]) - gutter[2];
        let bottom = (dy + rect_in_grid[3]) - gutter[3];
        let current = self.windows.get(&cell)?.actual?;
        let width = current[2] - current[0];
        let height = current[3] - current[1];
        let mut area = [left, top, width + left, height + top];
        match stretch {
            [true, vertical] => {
                area[2] = right;
                if vertical {
                    area[3] = bottom;
                }
            }
            [false, true] => area[3] = bottom,
            [false, false] => {
                // A layout's cell format may change the alignment bytes,
                // which OpenHood does not read.
                if format {
                    return None;
                }
                // Horizontal 2 keeps the left edge; vertical 6 centres.
                let centred = ((bottom - top) - height) * 0.5 + top;
                area[1] = centred;
                area[3] = centred + height;
            }
        }
        Some(Placement::Show(area))
    }
}

/// `DefaultColumnWidth` (100) or `DefaultRowHeight` (20).
fn default_size(window: &Window, axis: usize) -> Option<f32> {
    if axis == 0 {
        float(window, GRID_DEFAULT_COLUMN_WIDTH_PROPERTY, 100.0)
    } else {
        float(window, GRID_DEFAULT_ROW_HEIGHT_PROPERTY, 20.0)
    }
}

/// `0x50C7E0`: message `0x11` to the window, then each child detaches, and
/// the window leaves the window manager.
pub(super) fn detach(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), handle: u32) {
    if lock(windows).registered(handle, DETACH_MESSAGE) {
        events(window_event(handle, DETACH_MESSAGE, 0));
    }
    let children = lock(windows)
        .windows
        .get(&handle)
        .map(|window| window.children.clone())
        .unwrap_or_default();
    for child in children {
        detach(windows, events, child);
    }
    if let Some(window) = lock(windows).windows.get_mut(&handle) {
        window.attached = false;
    }
}

/// `0x514030`: unlinks the child, detaches it when the parent is attached
/// and clears its parent.
fn remove_child(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    parent: u32,
    child: u32,
) {
    let attached = {
        let mut registry = lock(windows);
        let Some(window) = registry.windows.get_mut(&parent) else {
            return;
        };
        window.children.retain(|&handle| handle != child);
        window.attached
    };
    if attached {
        detach(windows, events, child);
    }
    if let Some(window) = lock(windows).windows.get_mut(&child) {
        window.parent = None;
    }
}

/// Slot `0x74` (`0x5147D0`) on a window with the lock released before the
/// messages go out.
fn change_flag(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    bit: u32,
    on: bool,
) {
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get_mut(&handle) else {
        return;
    };
    let mut sent = Vec::new();
    set_flag(window, handle, bit, on, &mut sent);
    deliver(registry, events, handle, sent);
}

/// The layout dirty byte (`+0x258`): the first change since the last
/// layout pass sets window flag 8.
fn mark_dirty(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), grid: u32) {
    let dirty = lock(windows)
        .windows
        .get(&grid)
        .is_some_and(|window| window.loaded_state);
    if !dirty {
        if let Some(window) = lock(windows).windows.get_mut(&grid) {
            window.loaded_state = true;
        }
        change_flag(windows, events, grid, BUTTON_STATE_FLAG, true);
    }
}

/// `0x525490` with its effects: the area through slot `0x64`
/// (`0x513A90`), then window flag 1. `None` when the area or a procedure
/// it reaches is not modelled.
fn place_cell(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
) -> Option<()> {
    let (cell, stretch) = {
        let registry = lock(windows);
        let cell = registry
            .grid_window(grid)?
            .grid
            .cells
            .get(&(column, row))
            .copied()?;
        (cell.window?, cell.stretch)
    };
    let placement = lock(windows).placement(grid, column, row, cell, stretch)?;
    match placement {
        Placement::Hide => change_flag(windows, events, cell, 1, false),
        Placement::Show(area) => {
            let placed = store_area(windows, events, cell, area);
            change_flag(windows, events, cell, 1, true);
            if !placed {
                return None;
            }
        }
    }
    Some(())
}

/// `ClearCell` (slot `0x198`, `0x52ABB0`). The cell is unselected first
/// (`0x529300`). A found cell leaves the table, its window leaves the cell
/// window (`0x528240` -> `0x514030`) and the layout is marked dirty.
/// Returns whether a cell was there.
fn clear_cell(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
) -> Option<bool> {
    select_cell(windows, events, grid, column, row, false)?;
    let (cell, inner) = {
        let mut registry = lock(windows);
        let state = registry.grid_mut(grid)?;
        (state.cells.remove(&(column, row)), state.inner)
    };
    let Some(cell) = cell else {
        return Some(false);
    };
    if let (Some(window), Some(inner)) = (cell.window, inner) {
        remove_child(windows, events, inner, window);
    }
    mark_dirty(windows, events, grid);
    Some(true)
}

/// `SetCellWindow` (slot `0x1EC`, `0x531390`).
fn set_cell_window(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
    window: u32,
    stretch: bool,
) -> Option<bool> {
    // A window that is already in a cell of this grid (`0x5266A0`).
    {
        let registry = lock(windows);
        let state = &registry.grid_window(grid)?.grid;
        if window != 0 && state.cells.values().any(|cell| cell.window == Some(window)) {
            return Some(false);
        }
    }
    // The next free column or row (`0x7FFFFFFF`) is not modelled.
    if column == i32::MAX || row == i32::MAX {
        return None;
    }
    // Slot `0x108` (`0x523CF0`): a column or row past a positive count.
    let valid = {
        let registry = lock(windows);
        let target = registry.grid_window(grid)?;
        let inside =
            |count: i32, index: i32| count == 0 || count == -1 || (0..count).contains(&index);
        inside(signed(target, GRID_COLUMN_COUNT_PROPERTY), column)
            && inside(signed(target, GRID_ROW_COUNT_PROPERTY), row)
    };
    if !valid {
        clear_cell(windows, events, grid, column, row)?;
        return Some(false);
    }
    if window == 0 {
        clear_cell(windows, events, grid, column, row)?;
        return Some(true);
    }
    let inner = {
        let mut registry = lock(windows);
        if !registry.windows.contains_key(&window) {
            return None;
        }
        let state = registry.grid_mut(grid)?;
        let old = state.cells.get(&(column, row)).copied();
        if old.is_none() {
            // `0x52EDE0` mode 1 forgets the row's measured height.
            if let Some(track) = state.rows.get_mut(&row) {
                track.cached = UNSET;
            }
        }
        let data = old.map_or(0, |cell| cell.data);
        state.cells.insert(
            (column, row),
            Cell {
                window: Some(window),
                stretch: [stretch; 2],
                data,
            },
        );
        (old.and_then(|cell| cell.window), state.inner)
    };
    let (old, inner) = inner;
    // `0x528560` drops the old window but keeps the entry.
    if let (Some(old), Some(inner)) = (old, inner) {
        remove_child(windows, events, inner, old);
    }
    // `0x529ED0`: the cell window takes the window (slot `0xDC`,
    // `0x514FA0`), which attaches it, then `0x525490` places it.
    let inner = inner?;
    add_child(windows, events, inner, window);
    let placed = place_cell(windows, events, grid, column, row);
    mark_dirty(windows, events, grid);
    placed?;
    Some(true)
}

/// `ClearAllCells` (`0x5253C0`): every position inside the table's bounds
/// is cleared, column by column (`0x5252C0`), then the selection is
/// cleared (`0x527D30`).
fn clear_all_cells(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
) -> Option<bool> {
    let bounds = {
        let registry = lock(windows);
        let cells = &registry.grid_window(grid)?.grid.cells;
        let columns = cells.keys().map(|&(column, _)| column);
        let rows = cells.keys().map(|&(_, row)| row);
        match (
            columns.clone().min(),
            columns.max(),
            rows.clone().min(),
            rows.max(),
        ) {
            (Some(c0), Some(c1), Some(r0), Some(r1)) => Some((c0, c1, r0, r1)),
            _ => None,
        }
    };
    if let Some((c0, c1, r0, r1)) = bounds {
        let area = (i64::from(c1) - i64::from(c0) + 1) * (i64::from(r1) - i64::from(r0) + 1);
        // A sparse table this wide would take TS3W millions of steps.
        if area > i64::from(MAX_MEASURED_TRACKS) * 16 {
            return None;
        }
        for column in c0..=c1 {
            for row in r0..=r1 {
                clear_cell(windows, events, grid, column, row)?;
            }
        }
    }
    clear_selection(windows, events, grid)?;
    Some(true)
}

/// The grid's own scroll bars (`0x5267C0`, flags 4 and 2): one is made
/// when its count of rows (columns) passes the visible ones. OpenHood does
/// not make them, so a pass that would is not modelled.
fn needs_scroll_bar(window: &Window) -> bool {
    let state = &window.grid;
    let flags = word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS);
    let rows = signed(window, GRID_ROW_COUNT_PROPERTY);
    let columns = signed(window, GRID_COLUMN_COUNT_PROPERTY);
    let last = state.last_cell();
    let needed = |count: i32, visible: f32| {
        if (rows == -1 || rows == 0) && window.flags & ALWAYS_SCROLL != 0 {
            return true;
        }
        (count as f32) > visible
    };
    let vertical = flags & GRID_VERTICAL_SCROLLBAR != 0
        && needed(
            if flags & GRID_DRAW_PAST_LAST_ROW != 0 {
                rows
            } else {
                last[1].wrapping_add(1)
            },
            state.visible[1],
        );
    // TS3W tests `RowCount` and `DrawPastLastRow` for the columns too.
    let horizontal = flags & GRID_HORIZONTAL_SCROLLBAR != 0
        && needed(
            if flags & GRID_DRAW_PAST_LAST_ROW != 0 {
                columns
            } else {
                last[0].wrapping_add(1)
            },
            state.visible[0],
        );
    vertical || horizontal
}

impl WindowRegistry {
    /// The measuring part of the layout pass (`0x5315E0`): the cell window's
    /// area (the client area widened by `ClipGutter`), the extents and the
    /// visible counts. Returns the cell window's area.
    fn measure(&mut self, grid: u32) -> Option<[f32; 4]> {
        let cells = self.cell_area(grid)?;
        let client = self.client_area(grid)?;
        let window = self.grid_window(grid)?;
        let clip = rect(window, GRID_CLIP_GUTTER_PROPERTY, 0.0)?;
        let flags = word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS);
        let counts = [
            signed(window, GRID_COLUMN_COUNT_PROPERTY),
            signed(window, GRID_ROW_COUNT_PROPERTY),
        ];
        let inner = [
            client[0] - clip[0],
            client[1] - clip[1],
            clip[2] + client[2],
            clip[3] + client[3],
        ];
        let extents = [
            cells[2] - cells[0],
            cells[3] - cells[1],
            client[2] - client[0],
            client[3] - client[1],
        ];
        self.grid_mut(grid)?.extents = extents;
        let past = [GRID_DRAW_PAST_LAST_COLUMN, GRID_DRAW_PAST_LAST_ROW];
        for axis in 0..2 {
            let state = self.grid_mut(grid)?;
            state.visible[axis] = 0.0;
            let mut end = match counts[axis] {
                -1 | 0 => i32::MAX,
                count => count,
            };
            if flags & past[axis] == 0 {
                let last = state.last_cell()[axis];
                if last <= end {
                    end = last.wrapping_add(1);
                }
            }
            let mut index = state.first[axis];
            if index >= end {
                index = 0;
                state.first[axis] = 0;
                if end <= 0 {
                    continue;
                }
            }
            let limit = extents[axis + 2];
            let mut sum = state.offset[axis];
            let mut steps = 0u32;
            while index < end {
                // Columns or rows of no size up to `0x7FFFFFFF` would take
                // TS3W billions of steps; the bridge stops and reports it.
                steps += 1;
                if steps > MAX_MEASURED_TRACKS {
                    return None;
                }
                let before = sum;
                let next = wide_sum(self.track_size(grid, axis, index)?, before);
                sum = next as f32;
                let state = self.grid_mut(grid)?;
                if next > f64::from(limit) {
                    let part = ((f64::from(limit) - f64::from(before)) / (next - f64::from(before)))
                        as f32;
                    if part.abs() > PARTLY_VISIBLE {
                        state.visible[axis] += part;
                    }
                    break;
                }
                state.visible[axis] += 1.0;
                index += 1;
            }
        }
        Some(inner)
    }
}

/// `Refresh` (slot `0x14`, `0x5315E0`): measures, gives the cell window its
/// area, places every cell window when this is the outermost pass and
/// clears window flag 8 and the dirty byte.
fn refresh(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), grid: u32) -> Option<bool> {
    if LAYOUT_DEPTH.load(Ordering::Relaxed) >= 2 {
        return Some(true);
    }
    LAYOUT_DEPTH.fetch_add(1, Ordering::Relaxed);
    let result = refresh_inner(windows, events, grid);
    LAYOUT_DEPTH.fetch_sub(1, Ordering::Relaxed);
    result
}

fn refresh_inner(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
) -> Option<bool> {
    let (area, inner) = {
        let mut registry = lock(windows);
        let area = registry.measure(grid)?;
        let window = registry.grid_window(grid)?;
        if needs_scroll_bar(window) {
            return None;
        }
        (area, window.grid.inner?)
    };
    if !store_area(windows, events, inner, area) {
        return None;
    }
    let mut placed = Some(());
    if LAYOUT_DEPTH.load(Ordering::Relaxed) == 1 {
        // `0x5282E0` walks the cell windows in the order of their objects'
        // addresses, which OpenHood takes as the order of their handles.
        let mut cells: Vec<(u32, (i32, i32))> = lock(windows)
            .grid_window(grid)?
            .grid
            .cells
            .iter()
            .filter_map(|(&key, cell)| cell.window.map(|window| (window, key)))
            .collect();
        cells.sort_unstable();
        for (_, (column, row)) in cells {
            if place_cell(windows, events, grid, column, row).is_none() {
                placed = None;
            }
        }
    }
    change_flag(windows, events, grid, BUTTON_STATE_FLAG, false);
    if let Some(window) = lock(windows).windows.get_mut(&grid) {
        window.loaded_state = false;
    }
    placed.map(|()| true)
}

/// `0x526600` (slot `0xE4`): by columns (rule 0) a selected cell in the
/// column, by rows (1) one in the row, by cells (2) the cell itself; any
/// other rule selects nothing.
fn is_selected(state: &GridState, column: i32, row: i32) -> bool {
    let matches = |&(c, r): &(i32, i32)| match state.selection[0] {
        0 => c == column,
        1 => r == row,
        2 => c == column && r == row,
        _ => false,
    };
    state.selection[0] <= 2 && state.selected.iter().any(matches)
}

/// The draw state (`+0x78`, slot `0x2C`) of a cell window. A button keeps
/// it in its state property; a button without one is not modelled.
fn draw_state(window: &Window) -> Option<u32> {
    match window.properties.get(&BUTTON_STATE_PROPERTY) {
        Some(value) => value.word(),
        None if family(window) == Family::Button => None,
        None => Some(window.draw_state),
    }
}

/// `0x527960` (on) and `0x527900` (off) with `ForwardDrawStates`: the
/// cell's window (kind 1) gets draw state `(state & 7) | 8` or
/// `state & !8` through `0x5139B0` (stored when changed, then message
/// `0x12` with the new and old state), then slot `0x94` (`0x514950`) moves
/// it again. A button's own slot `0x5C` is not modelled.
fn forward_state(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
    on: bool,
) -> Option<()> {
    let cell = {
        let registry = lock(windows);
        let window = registry.grid_window(grid)?;
        if word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS) & GRID_FORWARD_DRAW_STATES == 0 {
            return Some(());
        }
        match window.grid.cells.get(&(column, row)) {
            Some(Cell {
                window: Some(cell), ..
            }) => *cell,
            _ => return Some(()),
        }
    };
    {
        let mut registry = lock(windows);
        let window = registry.windows.get_mut(&cell)?;
        if family(window) == Family::Button {
            return None;
        }
        let old = draw_state(window)?;
        let new = if on { (old & 7) | 8 } else { old & !8 };
        let mut sent = Vec::new();
        if new != old {
            match window.properties.get_mut(&BUTTON_STATE_PROPERTY) {
                Some(value) => *value = PropertyValue::Unsigned(new),
                None => window.draw_state = new,
            }
            sent.push(UiEvent {
                second: old as i32,
                ..window_event(cell, STATE_MESSAGE, new as i32)
            });
        }
        deliver(registry, events, cell, sent);
    }
    move_window(windows, events, cell);
    Some(())
}

/// `0x5279D0`: every selected cell's window loses draw state 8.
fn unforward_selection(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
) -> Option<()> {
    let selected = lock(windows).grid_window(grid)?.grid.selected.clone();
    for (column, row) in selected {
        forward_state(windows, events, grid, column, row, false)?;
    }
    Some(())
}

/// `ClearSelection` (slot `0xE8`, `0x527D30`): a non-empty selection
/// loses its draw states, then the list is emptied.
fn clear_selection(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
) -> Option<()> {
    if lock(windows).grid_window(grid)?.grid.selected.is_empty() {
        return Some(());
    }
    unforward_selection(windows, events, grid)?;
    lock(windows).grid_mut(grid)?.selected.clear();
    Some(())
}

/// `0x529300` (slot `0xE0`): selects or unselects a cell. Nothing happens
/// when the cell already is in that state. Selecting appends the cell
/// while fewer than the most cells are selected and forwards draw state 8.
/// Unselecting removes the first entry that matches by the rule (the
/// column, the row or the cell). TS3W then clears draw state 8 of the
/// entry after the removed one (`0x527900` gets the next node); after the
/// last entry it reads the list head's own fields (`+0x31C`, `+0x320`),
/// which name no cell, so nothing changes.
fn select_cell(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
    select: bool,
) -> Option<bool> {
    let forward = {
        let mut registry = lock(windows);
        let state = registry.grid_mut(grid)?;
        if is_selected(state, column, row) == select {
            return Some(false);
        }
        if select {
            if state.selected.len() as i64 >= i64::from(state.selection[1]) {
                return Some(false);
            }
            state.selected.push((column, row));
            Some(((column, row), true))
        } else {
            let rule = state.selection[0];
            let position = state.selected.iter().position(|&(c, r)| match rule {
                0 => c == column,
                1 => r == row,
                _ => c == column && r == row,
            })?;
            state.selected.remove(position);
            state.selected.get(position).map(|&cell| (cell, false))
        }
    };
    if let Some(((c, r), on)) = forward {
        forward_state(windows, events, grid, c, r, on)?;
    }
    Some(true)
}

/// `SetSelection` (slot `0xDC`, `0x527BF0`): false when no cell may be
/// selected or the cell already is the whole selection. Otherwise the
/// draw states go (`0x5279D0`), the selection is cleared, the cell is
/// selected and its draw state forwarded once more (`0x527960`); the last
/// changed cell is remembered (`+0x3FC` = 5, `+0x400`, `+0x404`).
fn set_selection(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
) -> Option<bool> {
    {
        let registry = lock(windows);
        let state = &registry.grid_window(grid)?.grid;
        if state.selection[1] <= 0 || (is_selected(state, column, row) && state.selected.len() == 1)
        {
            return Some(false);
        }
    }
    unforward_selection(windows, events, grid)?;
    clear_selection(windows, events, grid)?;
    select_cell(windows, events, grid, column, row, true)?;
    forward_state(windows, events, grid, column, row, true)?;
    Some(true)
}

/// `0x530720` (rows, slot `0xAC`) and `0x52E4C0` (columns, slot `0xB0`):
/// moves the first visible row or column by `count`.
///
/// Rows: with `RowCount` -1 or 0 and `DrawPastLastRow` the row only stays
/// at or above zero. Otherwise it stays below `RowCount` (with
/// `DrawPastLastRow`) or below the last row plus one, and at or above zero.
/// Then, while rows from the first one to that limit do not fill the
/// client height, the first row moves up.
///
/// Columns differ: the unlimited case tests window flag `0x8000` (`+0x70`)
/// instead of `GridFlags`, the limit is `ColumnCount` when `GridFlags` has
/// `DrawPastLastRow` (`0x10000`), and the filling step never runs
/// (`cmp ebx, ebx; jle`).
///
/// A changed first cell marks the layout dirty. The answer is true.
fn scroll_cells(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    axis: usize,
    count: i32,
) -> Option<bool> {
    let changed = {
        let mut registry = lock(windows);
        let window = registry.grid_window(grid)?;
        let flags = word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS);
        let total = signed(
            window,
            if axis == 0 {
                GRID_COLUMN_COUNT_PROPERTY
            } else {
                GRID_ROW_COUNT_PROPERTY
            },
        );
        let unlimited_flag = if axis == 0 {
            window.flags & GRID_DRAW_PAST_LAST_COLUMN != 0
        } else {
            flags & GRID_DRAW_PAST_LAST_ROW != 0
        };
        let old = window.grid.first[axis];
        let extent = window.grid.extents[2 + axis];
        let last = window.grid.last_cell()[axis];
        let mut first = old;
        if (total == -1 || total == 0) && unlimited_flag {
            first = old.wrapping_add(count);
        } else {
            let limit = if flags & GRID_DRAW_PAST_LAST_ROW != 0 {
                total
            } else {
                last.wrapping_add(1)
            };
            first = first.wrapping_add(count);
            if first >= limit {
                first = limit.wrapping_sub(1);
            } else if first < 0 {
                first = 0;
            }
            if axis == 1 && first > 0 {
                let mut filled = 0.0_f32;
                while first >= 0 {
                    if extent <= filled {
                        break;
                    }
                    let mut sum = 0.0_f32;
                    let mut index = first;
                    while index < limit {
                        let next = f64::from(registry.track_size(grid, 1, index)?) + f64::from(sum);
                        sum = next as f32;
                        if next >= f64::from(extent) {
                            break;
                        }
                        index += 1;
                    }
                    filled = sum;
                    if extent > sum {
                        first -= 1;
                    }
                }
            }
        }
        if first < 0 {
            first = 0;
        }
        registry.grid_mut(grid)?.first[axis] = first;
        first != old
    };
    if changed {
        mark_dirty(windows, events, grid);
    }
    Some(true)
}

/// `0x530610` (rows) and `0x52E3B0` (columns). Without smooth scrolling
/// this is [`scroll_cells`]. With it the offset (`+0x2B4`, `+0x2AC`) goes
/// down by `count`; while it is above zero the first cell moves back one
/// and the offset loses a size, and while it is at or below minus the
/// first cell's size the first cell moves on one and the offset gains a
/// size. When the first cell does not move the offset becomes 0. Rows use
/// the size of the row that was first before the move, columns the size
/// of the new first column. The layout is marked dirty and the answer is
/// false.
fn scroll_units(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    axis: usize,
    count: i32,
) -> Option<bool> {
    let smooth = {
        let registry = lock(windows);
        let window = registry.grid_window(grid)?;
        word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS) & GRID_SMOOTH_SCROLLING != 0
    };
    if !smooth {
        return scroll_cells(windows, events, grid, axis, count);
    }
    let first = |windows: &Mutex<WindowRegistry>| {
        lock(windows)
            .grid_window(grid)
            .map(|window| window.grid.first[axis])
    };
    let offset = |windows: &Mutex<WindowRegistry>| {
        lock(windows)
            .grid_window(grid)
            .map(|window| window.grid.offset[axis])
    };
    let set_offset = |windows: &Mutex<WindowRegistry>, value: f32| {
        if let Some(state) = lock(windows).grid_mut(grid) {
            state.offset[axis] = value;
        }
    };
    set_offset(windows, offset(windows)? - count as f32);
    let mut steps = 0u32;
    let step = |steps: &mut u32| {
        *steps += 1;
        *steps <= MAX_MEASURED_TRACKS
    };
    while offset(windows)? > 0.0 {
        if !step(&mut steps) {
            return None;
        }
        let old = first(windows)?;
        scroll_cells(windows, events, grid, axis, -1)?;
        let new = first(windows)?;
        if new == old {
            set_offset(windows, 0.0);
        } else {
            let measured = if axis == 1 { old } else { new };
            let size = lock(windows).track_size(grid, axis, measured)?;
            set_offset(
                windows,
                (f64::from(offset(windows)?) - f64::from(size)) as f32,
            );
        }
    }
    loop {
        let current = first(windows)?;
        let size = lock(windows).track_size(grid, axis, current)?;
        if -f64::from(size) < f64::from(offset(windows)?) {
            break;
        }
        if !step(&mut steps) {
            return None;
        }
        scroll_cells(windows, events, grid, axis, 1)?;
        let new = first(windows)?;
        if new == current {
            set_offset(windows, 0.0);
        } else {
            let measured = if axis == 1 { current } else { new };
            let size = lock(windows).track_size(grid, axis, measured)?;
            set_offset(
                windows,
                (f64::from(size) + f64::from(offset(windows)?)) as f32,
            );
        }
    }
    mark_dirty(windows, events, grid);
    Some(false)
}

/// `IsCellVisible` (slot `0x1B8`, `0x523E20`): the cell is at or past the
/// first visible one and below the first plus the visible count, compared
/// as `float`.
fn is_cell_visible(state: &GridState, column: i32, row: i32) -> bool {
    column >= state.first[0]
        && state.first[0] as f32 + state.visible[0] > column as f32
        && row >= state.first[1]
        && state.first[1] as f32 + state.visible[1] > row as f32
}

/// `SetFirstVisibleCell` (slot `0x1C8`, `0x525450`): a changed pair is
/// stored as given and marks the layout dirty. The answer is true.
fn set_first_visible(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
) -> Option<bool> {
    let changed = {
        let mut registry = lock(windows);
        let state = registry.grid_mut(grid)?;
        let changed = state.first != [column, row];
        state.first = [column, row];
        changed
    };
    if changed {
        mark_dirty(windows, events, grid);
    }
    Some(true)
}

/// `MakeCellVisible` (slot `0x1BC`, `0x531A20`): a dirty layout runs the
/// layout pass first. A hidden cell scrolls the rows (slot `0xAC`) by
/// `row - first` or, past the visible rows, `row - visible - first + 1`;
/// if it is still hidden the columns (slot `0xB0`) likewise. The answer
/// is true.
fn make_cell_visible(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    grid: u32,
    column: i32,
    row: i32,
) -> Option<bool> {
    let dirty = lock(windows).grid_window(grid)?.loaded_state;
    if dirty {
        refresh(windows, events, grid)?;
    }
    for (axis, index) in [(1, row), (0, column)] {
        let delta = {
            let registry = lock(windows);
            let state = &registry.grid_window(grid)?.grid;
            if is_cell_visible(state, column, row) {
                return Some(true);
            }
            let first = state.first[axis];
            if index > first {
                index
                    .wrapping_sub(truncate_to_i32(state.visible[axis]))
                    .wrapping_sub(first)
                    .wrapping_add(1)
            } else {
                index.wrapping_sub(first)
            }
        };
        scroll_cells(windows, events, grid, axis, delta)?;
    }
    Some(true)
}

/// The scope of the extra data (`f`): the grid near 0, a column near 1, a
/// row near 2, otherwise a cell. The getter compares within `2^-16`
/// (`0x77C440`), the setter exactly (`0x77C542`).
fn data_scope(value: f32, exact: bool) -> u8 {
    let near = |target: f32| {
        if exact {
            value == target
        } else {
            (value - target).abs() <= SCOPE_TOLERANCE
        }
    };
    if near(0.0) {
        0
    } else if near(1.0) {
        1
    } else if near(2.0) {
        2
    } else {
        3
    }
}

/// `UIManager_GridGenericImpl` (`0x77C030`) for the operations that only
/// read or write the grid's fields. A handle without a grid or an operation
/// out of range returns false, as in TS3W. `None` means the operation or
/// state is not modelled. Window redraws (slot `0x90`, `0x513C20`) only
/// mark the window dirty and send nothing.
pub(super) fn grid_generic_with(
    registry: &mut WindowRegistry,
    handle: u32,
    operation: u32,
    first: &mut i32,
    second: &mut i32,
    third: &mut u32,
    fourth: &mut f32,
) -> Option<bool> {
    let Some(window) = registry.grid_window(handle) else {
        return Some(false);
    };
    if !(1..=50).contains(&operation) {
        return Some(false);
    }
    let flags = word(window, GRID_FLAGS_PROPERTY, GRID_DEFAULT_FLAGS);
    let columns = signed(window, GRID_COLUMN_COUNT_PROPERTY);
    let rows = signed(window, GRID_ROW_COUNT_PROPERTY);
    let column_valid = columns == 0 || columns == -1 || (0..columns).contains(first);
    let row_valid = rows == 0 || rows == -1 || (0..rows).contains(second);
    match operation {
        // `0x525080` (slot `0xD8`): the first selected cell.
        GRID_GET_SELECTION => match window.grid.selected.first() {
            Some(&(column, row)) => {
                (*first, *second) = (column, row);
                Some(true)
            }
            None => Some(false),
        },
        GRID_IS_CELL_SELECTED => Some(is_selected(&window.grid, *first, *second)),
        GRID_IS_CELL_VISIBLE => Some(is_cell_visible(&window.grid, *first, *second)),
        // `0x523E90` (slot `0x1CC`): the visible counts, truncated.
        GRID_GET_VISIBLE_COUNT => {
            *first = truncate_to_i32(window.grid.visible[0]);
            *second = truncate_to_i32(window.grid.visible[1]);
            Some(true)
        }
        // Slots `0xBC` and `0xC0` alone; the answer is true.
        GRID_SCROLL_TO_COLUMN | GRID_SCROLL_TO_ROW => {
            let axis = usize::from(operation == GRID_SCROLL_TO_ROW);
            let (count, past) = if axis == 0 {
                (columns, flags & GRID_DRAW_PAST_LAST_COLUMN != 0)
            } else {
                (rows, flags & GRID_DRAW_PAST_LAST_ROW != 0)
            };
            grid_scroll_to(registry.grid_mut(handle)?, axis, *first, count, past);
            Some(true)
        }
        // `0x528200`: a cell of kind 1 answers its window.
        GRID_GET_CELL_WINDOW => match window.grid.cells.get(&(*first, *second)) {
            Some(Cell {
                window: Some(cell), ..
            }) => {
                *third = *cell;
                Some(true)
            }
            _ => Some(false),
        },
        // Slot `0x130` (`0x52F4B0`) and slot `0x134` (`0x531980`) for one
        // column or row; the size goes to `f`.
        GRID_GET_COLUMN_WIDTH | GRID_GET_ROW_HEIGHT => {
            let axis = usize::from(operation == GRID_GET_ROW_HEIGHT);
            *fourth = registry.track_sum(handle, axis, *first, 1)?;
            Some(true)
        }
        // `0x52BF50` and `0x52C090`: a negative size becomes 0; each of the
        // `b` columns or rows from `a` gets it as its set size.
        GRID_SET_COLUMN_WIDTH | GRID_SET_ROW_HEIGHT => {
            let size = if 0.0 > *fourth { 0.0 } else { *fourth };
            let state = registry.grid_mut(handle)?;
            let tracks = if operation == GRID_SET_COLUMN_WIDTH {
                &mut state.columns
            } else {
                &mut state.rows
            };
            let mut index = *first;
            while index < first.wrapping_add(*second) {
                tracks
                    .entry(index)
                    .or_insert(Track {
                        size: UNSET,
                        cached: UNSET,
                    })
                    .size = size;
                index += 1;
            }
            Some(true)
        }
        GRID_GET_EXTRA_DATA => {
            let state = registry.grid_mut(handle)?;
            *third = match data_scope(*fourth, false) {
                // `0x523F20`.
                0 => state.data,
                // `0x529FB0` and `0x52A020` insert a zero entry.
                1 => *state.column_data.entry(*first).or_insert(0),
                2 => *state.row_data.entry(*second).or_insert(0),
                // `0x5283D0`.
                _ => state
                    .cells
                    .get(&(*first, *second))
                    .map_or(0, |cell| cell.data),
            };
            Some(true)
        }
        GRID_SET_EXTRA_DATA => {
            let data = *third;
            let scope = data_scope(*fourth, true);
            let state = registry.grid_mut(handle)?;
            match scope {
                // `0x523F00`.
                0 => {
                    state.data = data;
                    Some(true)
                }
                // `0x529F60`, `0x529FD0`: only inside the counts.
                1 if column_valid => {
                    state.column_data.insert(*first, data);
                    Some(true)
                }
                2 if row_valid => {
                    state.row_data.insert(*second, data);
                    Some(true)
                }
                1 | 2 => Some(false),
                // `0x52CF70`: a missing cell is made (kind 0) only for
                // nonzero data.
                _ if column_valid && row_valid => {
                    match state.cells.get_mut(&(*first, *second)) {
                        Some(cell) => cell.data = data,
                        None if data != 0 => {
                            state.cells.insert(
                                (*first, *second),
                                Cell {
                                    window: None,
                                    stretch: [false; 2],
                                    data,
                                },
                            );
                        }
                        None => {}
                    }
                    Some(true)
                }
                _ => Some(false),
            }
        }
        // `0x523E70`.
        GRID_GET_FIRST_VISIBLE_CELL => {
            [*first, *second] = window.grid.first;
            Some(true)
        }
        // Slots `0x80`/`0x7C` (`+0x168`), `0x88`/`0x84` (`+0x180`),
        // `0x90`/`0x8C` (`+0x178`) and `0x98`/`0x94` (`+0x170`): the
        // colour is `c`.
        operation if GRID_COLORS.contains(&operation) => {
            let color = &mut registry.grid_mut(handle)?.colors[(operation - 34) as usize / 2];
            if operation % 2 == 0 {
                *color = *third;
            } else {
                *third = *color;
            }
            Some(true)
        }
        // `0x523AD0`: the column (`0x524F50`), then the row (`0x524FE0`).
        // TS3W returns the low byte of whatever the last call left in
        // `eax` (a pointer or window flags); the bridge returns true.
        GRID_SCROLL_TO_CELL => {
            let state = registry.grid_mut(handle)?;
            grid_scroll_to(
                state,
                0,
                *first,
                columns,
                flags & GRID_DRAW_PAST_LAST_COLUMN != 0,
            );
            grid_scroll_to(
                state,
                1,
                *second,
                rows,
                flags & GRID_DRAW_PAST_LAST_ROW != 0,
            );
            Some(true)
        }
        // `0x530D50`, horizontal for 49 and vertical for 50.
        GRID_HORIZONTAL_SCROLL_METRICS | GRID_VERTICAL_SCROLL_METRICS => {
            let axis = usize::from(operation == GRID_VERTICAL_SCROLL_METRICS);
            let [visible, range, step] = registry.scroll_metrics(handle, axis, flags)?;
            *first = truncate_to_i32(visible);
            *second = truncate_to_i32(range);
            *third = truncate_to_low_u32(step);
            Some(true)
        }
        _ => None,
    }
}

impl WindowRegistry {
    /// `0x530D50`. With smooth scrolling: the cell area's width or height
    /// (slot `0x1C`), the size of the columns or rows up to the last cell
    /// (`0x526DD0`; an empty table gives `0x80000000`, so no columns) and
    /// the size of the first visible one. Without it: the visible count,
    /// the last cell plus one and 1.
    fn scroll_metrics(&mut self, grid: u32, axis: usize, flags: u32) -> Option<[f32; 3]> {
        let state = &self.grid_window(grid)?.grid;
        let last = if state.cells.is_empty() {
            i32::MIN
        } else {
            state.last_cell()[axis]
        };
        if flags & GRID_SMOOTH_SCROLLING == 0 {
            let visible = state.visible[axis];
            return Some([visible, last as f32 + 1.0, 1.0]);
        }
        let first = state.first[axis];
        let area = self.cell_area(grid)?;
        let visible = area[axis + 2] - area[axis];
        let range = self.track_sum(grid, axis, 0, last.wrapping_add(1))?;
        let step = self.track_size(grid, axis, first)?;
        Some([visible, range, step])
    }
}

/// `UIManager_GridGenericImpl` with the operations that reach the window
/// manager or scripts: clearing cells, placing a cell window and the layout
/// pass. The rest runs under the lock in [`grid_generic_with`].
#[allow(clippy::too_many_arguments)]
pub(super) fn grid_generic_events(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    operation: u32,
    first: &mut i32,
    second: &mut i32,
    third: &mut u32,
    fourth: &mut f32,
) -> Option<bool> {
    if lock(windows).grid_window(handle).is_none() {
        return Some(false);
    }
    match operation {
        GRID_CLEAR_CELL => clear_cell(windows, events, handle, *first, *second),
        GRID_CLEAR_ALL_CELLS => clear_all_cells(windows, events, handle),
        // `0x77C282`: `c` must be a window handle (prefix `0x30` in TS3W);
        // `f` other than zero stretches the window both ways.
        GRID_SET_CELL_WINDOW => {
            let window = *third;
            if !lock(windows).windows.contains_key(&window) {
                return Some(false);
            }
            set_cell_window(
                windows,
                events,
                handle,
                *first,
                *second,
                window,
                *fourth != 0.0,
            )
        }
        GRID_REFRESH => refresh(windows, events, handle),
        // `0x523B20`: stores the rule and the most cells, then clears the
        // selection (`0x527D30`).
        GRID_SET_SELECTION_RULE => {
            lock(windows).grid_mut(handle)?.selection = [*first, *second];
            clear_selection(windows, events, handle)?;
            Some(true)
        }
        GRID_SET_SELECTION => set_selection(windows, events, handle, *first, *second),
        GRID_CLEAR_SELECTION => {
            clear_selection(windows, events, handle)?;
            Some(true)
        }
        // `0x77C6F4`: `c` other than 0 selects, 0 unselects.
        GRID_ADD_TO_SELECTION => select_cell(windows, events, handle, *first, *second, *third != 0),
        GRID_SCROLL_CELL_H => scroll_cells(windows, events, handle, 0, *first),
        GRID_SCROLL_CELL_V => scroll_cells(windows, events, handle, 1, *first),
        GRID_SCROLL_UNITS_H => scroll_units(windows, events, handle, 0, *first),
        GRID_SCROLL_UNITS_V => scroll_units(windows, events, handle, 1, *first),
        GRID_MAKE_CELL_VISIBLE => make_cell_visible(windows, events, handle, *first, *second),
        GRID_SET_FIRST_VISIBLE_CELL => set_first_visible(windows, events, handle, *first, *second),
        _ => grid_generic_with(
            &mut lock(windows),
            handle,
            operation,
            first,
            second,
            third,
            fourth,
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::{
        load_event, AREA_PROPERTY, ATTACHED_FOLLOW_UP_MESSAGE, CUSTOM_PROXY_CLASSES, LOAD_EVENT,
        MAIN_WINDOW,
    };
    use super::*;

    struct Fixture {
        windows: Mutex<WindowRegistry>,
        grid: u32,
        inner: u32,
    }

    /// An attached grid with the constructor's fields and the given area.
    fn fixture(area: [f32; 4]) -> Fixture {
        let mut registry = WindowRegistry::new();
        let (grid, _) = registry.create(GRID_CLASS).unwrap();
        let inner = registry.windows[&grid].grid.inner.unwrap();
        let window = registry.windows.get_mut(&grid).unwrap();
        window
            .properties
            .insert(AREA_PROPERTY, PropertyValue::Rect(area));
        window.actual = Some(area);
        let windows = Mutex::new(registry);
        add_child(&windows, &|_| {}, MAIN_WINDOW, grid);
        Fixture {
            windows,
            grid,
            inner,
        }
    }

    fn cell_window(windows: &Mutex<WindowRegistry>, size: [f32; 2]) -> u32 {
        let mut registry = lock(windows);
        let (cell, _) = registry.create(CUSTOM_PROXY_CLASSES[0]).unwrap();
        let area = [0.0, 0.0, size[0], size[1]];
        let window = registry.windows.get_mut(&cell).unwrap();
        window
            .properties
            .insert(AREA_PROPERTY, PropertyValue::Rect(area));
        window.actual = Some(area);
        cell
    }

    fn call(
        fixture: &Fixture,
        events: &dyn Fn(UiEvent),
        operation: u32,
        a: i32,
        b: i32,
        c: u32,
        f: f32,
    ) -> (Option<bool>, i32, i32, u32, f32) {
        let (mut a, mut b, mut c, mut f) = (a, b, c, f);
        let result = grid_generic_events(
            &fixture.windows,
            events,
            fixture.grid,
            operation,
            &mut a,
            &mut b,
            &mut c,
            &mut f,
        );
        (result, a, b, c, f)
    }

    fn area_of(fixture: &Fixture, handle: u32) -> PropertyValue {
        lock(&fixture.windows).windows[&handle].properties[&AREA_PROPERTY].clone()
    }

    #[test]
    fn the_grid_constructor_makes_its_cell_window() {
        let mut registry = WindowRegistry::new();
        let (grid, _) = registry.create(GRID_CLASS).unwrap();
        let inner = registry.windows[&grid].grid.inner.unwrap();
        assert_eq!(registry.windows[&grid].children, [inner]);
        let window = &registry.windows[&inner];
        assert_eq!(window.class, WINDOW_CLASS);
        assert_eq!(window.parent, Some(grid));
        assert_eq!(window.flags, NEW_WINDOW_FLAGS | 0x10 | 0x400);
        assert_eq!(
            window.properties[&SHADE_COLOR_PROPERTY],
            PropertyValue::Unsigned(0)
        );
        // A factory grid has no cell window.
        registry.factories.insert(GRID_CLASS);
        let (factory, _) = registry.create(GRID_CLASS).unwrap();
        assert!(registry.windows[&factory].children.is_empty());
        assert_eq!(registry.windows[&factory].grid.inner, None);
    }

    #[test]
    fn set_cell_window_attaches_loads_and_places_the_window() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let cell = cell_window(&fixture.windows, [40.0, 30.0]);
        assert!(lock(&fixture.windows).windows[&fixture.inner].attached);

        // Stretched both ways (`f` other than 0): the cell inside the
        // gutters, column 100 wide, row 32 high (30 plus both gutters).
        assert_eq!(
            call(&fixture, &events, GRID_SET_CELL_WINDOW, 0, 0, cell, 1.0).0,
            Some(true)
        );
        assert!(posted.borrow().contains(&load_event(LOAD_EVENT, cell)));
        {
            let registry = lock(&fixture.windows);
            let window = &registry.windows[&cell];
            assert!(window.attached);
            assert_eq!(window.parent, Some(fixture.inner));
            assert_eq!(window.flags & 1, 1);
        }
        assert_eq!(
            area_of(&fixture, cell),
            PropertyValue::Rect([1.0, 1.0, 99.0, 31.0])
        );
        assert_eq!(
            call(&fixture, &events, GRID_GET_CELL_WINDOW, 0, 0, 0, 0.0),
            (Some(true), 0, 0, cell, 0.0)
        );
        assert_eq!(
            call(&fixture, &events, GRID_GET_CELL_WINDOW, 1, 0, 9, 0.0),
            (Some(false), 1, 0, 9, 0.0)
        );
        // The same window again, a window that does not exist and a cell
        // past a positive count.
        assert_eq!(
            call(&fixture, &events, GRID_SET_CELL_WINDOW, 1, 0, cell, 0.0).0,
            Some(false)
        );
        assert_eq!(
            call(&fixture, &events, GRID_SET_CELL_WINDOW, 1, 0, 0xdead, 0.0).0,
            Some(false)
        );
        lock(&fixture.windows)
            .windows
            .get_mut(&fixture.grid)
            .unwrap()
            .properties
            .insert(GRID_COLUMN_COUNT_PROPERTY, PropertyValue::Signed(2));
        let other = cell_window(&fixture.windows, [40.0, 30.0]);
        assert_eq!(
            call(&fixture, &events, GRID_SET_CELL_WINDOW, 2, 0, other, 0.0).0,
            Some(false)
        );
        // Row 1 is outside the one visible row: hidden until a refresh.
        assert_eq!(
            call(&fixture, &events, GRID_SET_CELL_WINDOW, 0, 1, other, 0.0).0,
            Some(true)
        );
        assert_eq!(lock(&fixture.windows).windows[&other].flags & 1, 0);
    }

    #[test]
    fn clearing_a_cell_detaches_its_window() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let cell = cell_window(&fixture.windows, [40.0, 30.0]);
        lock(&fixture.windows)
            .windows
            .get_mut(&cell)
            .unwrap()
            .events
            .insert(DETACH_MESSAGE);
        call(&fixture, &events, GRID_SET_CELL_WINDOW, 0, 0, cell, 1.0);
        posted.borrow_mut().clear();
        assert_eq!(
            call(&fixture, &events, GRID_CLEAR_CELL, 0, 0, 0, 0.0).0,
            Some(true)
        );
        assert_eq!(*posted.borrow(), [window_event(cell, DETACH_MESSAGE, 0)]);
        {
            let registry = lock(&fixture.windows);
            assert!(!registry.windows[&cell].attached);
            assert_eq!(registry.windows[&cell].parent, None);
            assert!(registry.windows[&fixture.inner].children.is_empty());
        }
        assert_eq!(
            call(&fixture, &events, GRID_CLEAR_CELL, 0, 0, 0, 0.0).0,
            Some(false)
        );
        // A null window clears the cell and succeeds.
        call(&fixture, &events, GRID_SET_CELL_WINDOW, 3, 4, cell, 1.0);
        let mut zero = (3, 4, 0_u32, 0.0_f32);
        let result = grid_generic_with(
            &mut lock(&fixture.windows),
            fixture.grid,
            GRID_GET_CELL_WINDOW,
            &mut zero.0,
            &mut zero.1,
            &mut zero.2,
            &mut zero.3,
        );
        assert_eq!((result, zero.2), (Some(true), cell));
        assert_eq!(
            call(&fixture, &events, GRID_CLEAR_ALL_CELLS, 0, 0, 0, 0.0).0,
            Some(true)
        );
        assert!(lock(&fixture.windows).windows[&fixture.grid]
            .grid
            .cells
            .is_empty());
    }

    #[test]
    fn refresh_counts_the_visible_cells_and_places_them() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let first = cell_window(&fixture.windows, [40.0, 30.0]);
        let second = cell_window(&fixture.windows, [40.0, 10.0]);
        call(&fixture, &events, GRID_SET_CELL_WINDOW, 0, 0, first, 1.0);
        call(&fixture, &events, GRID_SET_CELL_WINDOW, 1, 1, second, 0.0);
        assert_eq!(lock(&fixture.windows).windows[&second].flags & 1, 0);
        assert_eq!(
            call(&fixture, &events, GRID_REFRESH, 0, 0, 0, 0.0).0,
            Some(true)
        );
        let registry = lock(&fixture.windows);
        let grid = &registry.windows[&fixture.grid];
        assert_eq!(grid.flags & BUTTON_STATE_FLAG, 0);
        assert!(!grid.loaded_state);
        // 290 wide: two columns of 100 and 0.9 of the third; 190 high:
        // rows of 32, then 20 (DefaultRowHeight).
        let visible = grid.grid.visible;
        assert!((visible[0] - 2.9).abs() < 1e-5, "{visible:?}");
        assert!((visible[1] - 8.9).abs() < 1e-5, "{visible:?}");
        assert_eq!(grid.grid.extents, [290.0, 190.0, 290.0, 190.0]);
        assert_eq!(
            registry.windows[&fixture.inner].properties[&AREA_PROPERTY],
            PropertyValue::Rect([5.0, 5.0, 295.0, 195.0])
        );
        // Column 1 from 100, row 1 from 32 and 20 high; not stretched, so
        // the window keeps its size, starts inside the left gutter and is
        // centred between the gutters (33 to 51).
        assert_eq!(
            registry.windows[&second].properties[&AREA_PROPERTY],
            PropertyValue::Rect([101.0, 37.0, 141.0, 47.0])
        );
        assert_eq!(registry.windows[&second].flags & 1, 1);
    }

    #[test]
    fn sizes_and_extra_data_follow_their_scopes() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        let events = |_: UiEvent| {};
        let run = |operation, a, b, c, f| call(&fixture, &events, operation, a, b, c, f);
        assert_eq!(run(GRID_GET_COLUMN_WIDTH, 4, 0, 0, 0.0).4, 100.0);
        assert_eq!(run(GRID_GET_ROW_HEIGHT, 0, 4, 0, 0.0).4, 20.0);
        assert_eq!(run(GRID_SET_COLUMN_WIDTH, 2, 3, 0, 55.5).0, Some(true));
        assert_eq!(run(GRID_GET_COLUMN_WIDTH, 4, 0, 0, 0.0).4, 55.5);
        assert_eq!(run(GRID_GET_COLUMN_WIDTH, 5, 0, 0, 0.0).4, 100.0);
        run(GRID_SET_ROW_HEIGHT, 0, 1, 0, -3.0);
        assert_eq!(run(GRID_GET_ROW_HEIGHT, 0, 0, 0, 0.0).4, 0.0);

        // Grid, column, row, then cell scope.
        assert_eq!(run(GRID_SET_EXTRA_DATA, 1, 2, 10, 0.0).0, Some(true));
        assert_eq!(run(GRID_SET_EXTRA_DATA, 1, 2, 11, 1.0).0, Some(true));
        assert_eq!(run(GRID_SET_EXTRA_DATA, 1, 2, 12, 2.0).0, Some(true));
        assert_eq!(run(GRID_SET_EXTRA_DATA, 1, 2, 0, 3.0).0, Some(true));
        assert!(lock(&fixture.windows).windows[&fixture.grid]
            .grid
            .cells
            .is_empty());
        assert_eq!(run(GRID_SET_EXTRA_DATA, 1, 2, 13, 3.0).0, Some(true));
        assert_eq!(run(GRID_GET_EXTRA_DATA, 1, 2, 0, 0.0).3, 10);
        assert_eq!(run(GRID_GET_EXTRA_DATA, 1, 2, 0, 1.000_01).3, 11);
        assert_eq!(run(GRID_GET_EXTRA_DATA, 1, 2, 0, 2.0).3, 12);
        assert_eq!(run(GRID_GET_EXTRA_DATA, 1, 2, 0, 3.0).3, 13);
        assert_eq!(run(GRID_GET_EXTRA_DATA, 2, 2, 7, 3.0).3, 0);
        // The setter compares exactly: 1.00001 is a cell.
        run(GRID_SET_EXTRA_DATA, 5, 5, 14, 1.000_01);
        assert_eq!(run(GRID_GET_EXTRA_DATA, 5, 5, 0, 3.0).3, 14);
        // A data cell without a window widens its column by the gutters.
        assert_eq!(run(GRID_GET_COLUMN_WIDTH, 1, 0, 0, 0.0).4, 102.0);
        // Past a positive count, a column, row or cell is refused.
        lock(&fixture.windows)
            .windows
            .get_mut(&fixture.grid)
            .unwrap()
            .properties
            .insert(GRID_ROW_COUNT_PROPERTY, PropertyValue::Signed(2));
        assert_eq!(run(GRID_SET_EXTRA_DATA, 0, 2, 1, 2.0).0, Some(false));
        assert_eq!(run(GRID_SET_EXTRA_DATA, 0, 2, 1, 3.0).0, Some(false));
        assert_eq!(run(GRID_SET_EXTRA_DATA, 0, 2, 1, 1.0).0, Some(true));
    }

    #[test]
    fn the_older_operations_and_scroll_metrics_answer_as_ts3w_does() {
        let fixture = fixture([10.0, 0.0, 514.7, 150.0]);
        let events = |_: UiEvent| {};
        let run = |operation, a, b, c| call(&fixture, &events, operation, a, b, c, 0.0);
        // Not a grid, or an operation out of range: false.
        let mut plain = (0, 1, 7, 0.0);
        assert_eq!(
            grid_generic_events(
                &fixture.windows,
                &events,
                MAIN_WINDOW,
                8,
                &mut plain.0,
                &mut plain.1,
                &mut plain.2,
                &mut plain.3
            ),
            Some(false)
        );
        assert_eq!(run(0, 0, 1, 7).0, Some(false));
        assert_eq!(run(51, 0, 1, 7).0, Some(false));
        assert_eq!(run(GRID_SET_SELECTION_RULE, 2, 1, 7).0, Some(true));
        assert_eq!(
            lock(&fixture.windows).windows[&fixture.grid].grid.selection,
            [2, 1]
        );
        // Without smooth scrolling: the visible count, the last cell plus
        // one (an empty table counts from `0x80000000`) and 1.
        assert_eq!(
            run(GRID_VERTICAL_SCROLL_METRICS, 0, 0, 0),
            (Some(true), 1, i32::MIN, 1, 0.0)
        );
        // An item grid: smooth scrolling and gutters 2.
        {
            let mut registry = lock(&fixture.windows);
            let window = registry.windows.get_mut(&fixture.grid).unwrap();
            window
                .properties
                .insert(GRID_FLAGS_PROPERTY, PropertyValue::Unsigned(0x0201_1980));
            window
                .properties
                .insert(GRID_GUTTERS_PROPERTY, PropertyValue::Rect([2.0; 4]));
            window.properties.insert(
                GRID_DEFAULT_COLUMN_WIDTH_PROPERTY,
                PropertyValue::Float(250.5),
            );
        }
        // Vertical: the cell area's height, no rows, the first row's height.
        assert_eq!(
            run(GRID_VERTICAL_SCROLL_METRICS, 9, 9, 9),
            (Some(true), 146, 0, 20, 0.0)
        );
        assert_eq!(
            run(GRID_HORIZONTAL_SCROLL_METRICS, 9, 9, 9),
            (Some(true), 500, 0, 250, 0.0)
        );
        let cell = cell_window(&fixture.windows, [10.0, 10.0]);
        call(&fixture, &events, GRID_SET_CELL_WINDOW, 1, 2, cell, 1.0);
        assert_eq!(
            run(GRID_HORIZONTAL_SCROLL_METRICS, 9, 9, 9),
            (Some(true), 500, 501, 250, 0.0)
        );
        // Columns stop below the last cell plus one; rows go to zero.
        lock(&fixture.windows)
            .windows
            .get_mut(&fixture.grid)
            .unwrap()
            .grid
            .offset = [3.0, 4.0];
        assert_eq!(run(GRID_SCROLL_TO_CELL, 5, -5, 7).0, Some(true));
        let state = lock(&fixture.windows).windows[&fixture.grid].grid.clone();
        assert_eq!((state.first, state.offset), ([1, 0], [0.0; 2]));
        assert_eq!(
            run(GRID_GET_FIRST_VISIBLE_CELL, 9, 9, 7),
            (Some(true), 1, 0, 7, 0.0)
        );
        // Background colours start at zero; each has its own field.
        assert_eq!(run(39, 0, 0, 7).3, 0);
        assert_eq!(run(38, 0, 0, 7).0, Some(true));
        assert_eq!(run(39, 0, 0, 0).3, 7);
        assert_eq!(run(41, 0, 0, 7).3, 0);
        assert_eq!(truncate_to_i32(f32::NAN), i32::MIN);
        assert_eq!(truncate_to_i32(-2.9), -2);
        assert_eq!(truncate_to_low_u32(-1.5), u32::MAX);
        let _ = ATTACHED_FOLLOW_UP_MESSAGE;
    }

    fn set_field(fixture: &Fixture, property: u32, value: PropertyValue) {
        lock(&fixture.windows)
            .windows
            .get_mut(&fixture.grid)
            .unwrap()
            .properties
            .insert(property, value);
    }

    fn first_visible(fixture: &Fixture) -> [i32; 2] {
        lock(&fixture.windows).windows[&fixture.grid].grid.first
    }

    #[test]
    fn selection_forwards_draw_state_8_to_the_cell_window() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        set_field(
            &fixture,
            GRID_FLAGS_PROPERTY,
            PropertyValue::Unsigned(GRID_DEFAULT_FLAGS | GRID_FORWARD_DRAW_STATES),
        );
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let cells: Vec<u32> = (0..3)
            .map(|column| {
                let cell = cell_window(&fixture.windows, [10.0, 10.0]);
                lock(&fixture.windows)
                    .windows
                    .get_mut(&cell)
                    .unwrap()
                    .events
                    .insert(STATE_MESSAGE);
                call(
                    &fixture,
                    &events,
                    GRID_SET_CELL_WINDOW,
                    column,
                    0,
                    cell,
                    1.0,
                );
                cell
            })
            .collect();
        let state = |cell: u32| lock(&fixture.windows).windows[&cell].draw_state;
        let message = |cell: u32, new: i32, old: i32| UiEvent {
            second: old,
            ..window_event(cell, STATE_MESSAGE, new)
        };
        assert_eq!(
            call(&fixture, &events, GRID_SET_SELECTION_RULE, 2, 1, 0, 0.0).0,
            Some(true)
        );
        assert_eq!(
            call(&fixture, &events, GRID_GET_SELECTION, 7, 7, 0, 0.0),
            (Some(false), 7, 7, 0, 0.0)
        );
        posted.borrow_mut().clear();
        assert_eq!(
            call(&fixture, &events, GRID_SET_SELECTION, 1, 0, 0, 0.0).0,
            Some(true)
        );
        assert_eq!(state(cells[1]), 8);
        assert!(posted.borrow().contains(&message(cells[1], 8, 0)));
        assert_eq!(
            call(&fixture, &events, GRID_GET_SELECTION, 7, 7, 0, 0.0),
            (Some(true), 1, 0, 0, 0.0)
        );
        assert_eq!(
            call(&fixture, &events, GRID_IS_CELL_SELECTED, 1, 0, 0, 0.0).0,
            Some(true)
        );
        // Already the whole selection; one cell at most.
        assert_eq!(
            call(&fixture, &events, GRID_SET_SELECTION, 1, 0, 0, 0.0).0,
            Some(false)
        );
        assert_eq!(
            call(&fixture, &events, GRID_ADD_TO_SELECTION, 2, 0, 1, 0.0).0,
            Some(false)
        );
        posted.borrow_mut().clear();
        assert_eq!(
            call(&fixture, &events, GRID_CLEAR_SELECTION, 0, 0, 0, 0.0).0,
            Some(true)
        );
        assert_eq!(state(cells[1]), 0);
        assert!(posted.borrow().contains(&message(cells[1], 0, 8)));

        // Unselecting clears the draw state of the next entry, as TS3W does.
        call(&fixture, &events, GRID_SET_SELECTION_RULE, 2, 3, 0, 0.0);
        for column in [0, 2] {
            assert_eq!(
                call(&fixture, &events, GRID_ADD_TO_SELECTION, column, 0, 1, 0.0).0,
                Some(true)
            );
        }
        assert_eq!(
            call(&fixture, &events, GRID_ADD_TO_SELECTION, 0, 0, 0, 0.0).0,
            Some(true)
        );
        assert_eq!((state(cells[0]), state(cells[2])), (8, 0));
        assert_eq!(
            call(&fixture, &events, GRID_GET_SELECTION, 7, 7, 0, 0.0).1,
            2
        );
        // By rows any cell of the row counts; ClearCell unselects first.
        call(&fixture, &events, GRID_SET_SELECTION_RULE, 1, 3, 0, 0.0);
        call(&fixture, &events, GRID_ADD_TO_SELECTION, 2, 0, 1, 0.0);
        assert_eq!(
            call(&fixture, &events, GRID_IS_CELL_SELECTED, 0, 0, 0, 0.0).0,
            Some(true)
        );
        call(&fixture, &events, GRID_CLEAR_CELL, 0, 0, 0, 0.0);
        assert_eq!(
            call(&fixture, &events, GRID_IS_CELL_SELECTED, 2, 0, 0, 0.0).0,
            Some(false)
        );
    }

    #[test]
    fn cell_scrolling_clamps_and_fills_the_rows() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        // Without its own scroll bars, which OpenHood does not make.
        set_field(
            &fixture,
            GRID_FLAGS_PROPERTY,
            PropertyValue::Unsigned(
                GRID_DEFAULT_FLAGS & !(GRID_HORIZONTAL_SCROLLBAR | GRID_VERTICAL_SCROLLBAR),
            ),
        );
        let events = |_: UiEvent| {};
        let run = |operation, a| call(&fixture, &events, operation, a, 0, 0, 0.0).0;
        run(GRID_REFRESH, 0);
        // `RowCount` -1 with `DrawPastLastRow`: only zero bounds the row.
        assert_eq!(run(GRID_SCROLL_CELL_V, 50), Some(true));
        assert_eq!(first_visible(&fixture), [0, 50]);
        assert_eq!(run(GRID_SCROLL_CELL_V, -80), Some(true));
        assert_eq!(first_visible(&fixture), [0, 0]);
        set_field(&fixture, GRID_ROW_COUNT_PROPERTY, PropertyValue::Signed(20));
        set_field(
            &fixture,
            GRID_COLUMN_COUNT_PROPERTY,
            PropertyValue::Signed(20),
        );
        run(GRID_REFRESH, 0);
        run(GRID_SCROLL_CELL_V, 5);
        assert_eq!(first_visible(&fixture), [0, 5]);
        // Row 19 alone does not fill 190: back to row 10 (rows 10..20).
        run(GRID_SCROLL_CELL_V, 100);
        assert_eq!(first_visible(&fixture), [0, 10]);
        // Columns stop below the count and never fill back.
        run(GRID_SCROLL_CELL_H, 100);
        assert_eq!(first_visible(&fixture), [19, 10]);
        assert!(lock(&fixture.windows).windows[&fixture.grid].loaded_state);

        // Visibility and the first visible cell.
        assert_eq!(
            call(&fixture, &events, GRID_SET_FIRST_VISIBLE_CELL, 1, 2, 0, 0.0).0,
            Some(true)
        );
        assert_eq!(first_visible(&fixture), [1, 2]);
        assert_eq!(
            call(&fixture, &events, GRID_GET_VISIBLE_COUNT, 0, 0, 0, 0.0),
            (Some(true), 2, 9, 0, 0.0)
        );
        let visible = |a, b| call(&fixture, &events, GRID_IS_CELL_VISIBLE, a, b, 0, 0.0).0;
        assert_eq!(visible(1, 2), Some(true));
        assert_eq!(visible(3, 11), Some(true));
        assert_eq!(visible(4, 2), Some(false));
        assert_eq!(visible(1, 1), Some(false));
        // MakeCellVisible lays out the dirty grid, then scrolls the rows
        // and the columns.
        assert_eq!(
            call(&fixture, &events, GRID_MAKE_CELL_VISIBLE, 6, 14, 0, 0.0).0,
            Some(true)
        );
        assert_eq!(first_visible(&fixture), [5, 6]);
        assert_eq!(visible(6, 14), Some(true));
    }

    #[test]
    fn smooth_unit_scrolling_moves_the_offset_by_whole_rows() {
        let fixture = fixture([0.0, 0.0, 300.0, 200.0]);
        set_field(
            &fixture,
            GRID_FLAGS_PROPERTY,
            PropertyValue::Unsigned(GRID_DEFAULT_FLAGS | GRID_SMOOTH_SCROLLING),
        );
        let events = |_: UiEvent| {};
        let run = |operation, a| call(&fixture, &events, operation, a, 0, 0, 0.0).0;
        let offset = || lock(&fixture.windows).windows[&fixture.grid].grid.offset;
        assert_eq!(run(GRID_SCROLL_UNITS_V, 30), Some(false));
        assert_eq!((first_visible(&fixture), offset()), ([0, 1], [0.0, -10.0]));
        // Back up: TS3W takes the old first row's height.
        run(GRID_SCROLL_UNITS_V, -15);
        assert_eq!((first_visible(&fixture), offset()), ([0, 0], [0.0, -15.0]));
        // Without smooth scrolling this is cell scrolling.
        set_field(
            &fixture,
            GRID_FLAGS_PROPERTY,
            PropertyValue::Unsigned(GRID_DEFAULT_FLAGS),
        );
        assert_eq!(run(GRID_SCROLL_UNITS_V, 3), Some(true));
        assert_eq!(first_visible(&fixture), [0, 3]);
    }
}
