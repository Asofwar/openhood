//! A combo owns the value vector. The temporary selection grid holds the
//! labels as they stood when it opened, including duplicate captions.
use super::*;

const HOVER: u32 = 4;
const IGNORE_MOUSE: u32 = 0x10;
const SCROLL_DRAWABLE: u32 = 0xaf58_f7d7;
const TEXT_COLOR: u32 = 0x6f43_fccd;

/// The drag offset is relative to the track, so grabbing the thumb in
/// the middle or at an edge keeps the same point under the pointer.
#[derive(Clone, Copy)]
struct BarPress {
    part: usize,
    offset: f32,
    travel: f32,
}

impl BarPress {
    fn new([x, y]: [f32; 2], regions: [[f32; 4]; 7]) -> Option<Self> {
        let part = [3, 1, 6, 2, 5].into_iter().find(|&index| {
            let [l, t, r, b] = regions[index];
            (l..r).contains(&x) && (t..b).contains(&y)
        })?;
        let [_, start, _, end] = regions[4];
        let [_, top, _, bottom] = regions[3];
        Some(Self {
            part,
            offset: y - top + start,
            travel: (end - start) - (bottom - top),
        })
    }

    fn value(self, y: f32, bar: &Window, down: bool) -> Option<usize> {
        let get = |field| scrollbar_field(bar, field);
        let visible = get(SCROLLBAR_VISIBLE);
        let last = get(SCROLLBAR_TOP) - visible;
        let current = get(SCROLLBAR_VALUE);
        let arrow = get(SCROLLBAR_ARROW);
        let page = (visible - get(0xeec1_c005)).max(1);
        // The popup grid starts at row zero. The thumb moves only on
        // motion, whereas an arrow or track click advances on press.
        let next = match self.part {
            1 if down => current.saturating_sub(arrow),
            2 if down => current.saturating_sub(page),
            5 if down => current.saturating_add(page),
            6 if down => current.saturating_add(arrow),
            3 if !down && self.travel > 0. => {
                (f64::from(last) * f64::from(y - self.offset) / f64::from(self.travel) + 0.5)
                    .floor() as i32
            }
            3 if !down => 0,
            _ => return None,
        };
        Some(next.clamp(0, last.max(0)) as usize)
    }
}

pub(super) struct Popup {
    owner: u32,
    frame: u32,
    grid: u32,
    bar: Option<u32>,
    bar_press: Option<BarPress>,
    on_hover: bool,
    current: Option<u32>,
    hot: Option<u32>,
    pressed: Option<u32>,
    first: usize,
    visible: usize,
    rows: Vec<(u32, f32)>,
    colors: [u32; 6],
}

impl Input {
    pub(in crate::windows) fn open_combo(&self) -> Option<u32> {
        self.popup.as_ref().map(|p| p.owner)
    }

    /// The combo box whose list, opened by a press, has this outer window.
    pub(in crate::windows) fn list_owner(&self, frame: u32) -> Option<u32> {
        self.popup
            .as_ref()
            .filter(|p| p.frame == frame && !p.on_hover)
            .map(|p| p.owner)
    }
}

impl WindowRegistry {
    /// The list borrows the owner's live artwork, including changes made
    /// by Opened. Its removal must not release the owner's image handles.
    pub(in crate::windows) fn popup_drawable(&self, handle: u32) -> Option<&DrawableObject> {
        if let Some(drawable) = self.text_bar_drawable(handle) {
            return Some(drawable);
        }
        let p = self.input.popup.as_ref()?;
        let property = if handle == p.frame && p.frame != p.grid {
            combo::LIST_DRAWABLE
        } else if Some(handle) == p.bar {
            SCROLL_DRAWABLE
        } else {
            return None;
        };
        match self.windows.get(&p.owner)?.properties.get(&property)? {
            PropertyValue::Drawable(object) => Some(object),
            _ => None,
        }
    }

    fn popup_child(&mut self, parent: u32, class: u32, area: [f32; 4]) -> Option<u32> {
        let (handle, _) = self.create(class)?;
        self.insert_child(parent, handle)?;
        let w = self.attach_instance(handle)?;
        w.actual = Some(area);
        w.properties
            .insert(AREA_PROPERTY, PropertyValue::Rect(area));
        Some(handle)
    }
}

impl Popup {
    fn create(
        r: &mut WindowRegistry,
        owner: u32,
        style: Option<text::TextMetrics<'_>>,
    ) -> Option<Self> {
        let w = r.windows.get(&owner)?;
        let state = w.combo.as_ref()?;
        let [l, _, right, bottom] = w.actual?;
        let flags = w.word_or(combo::FLAGS, 1);
        let rows = w.combo_values().len();
        if rows == 0 || w.flags & 3 != 3 || !w.attached || r.input.popup.is_some() {
            return None;
        }
        // Reserve enough counter space before attaching anything, including
        // the grid's own cell window, optional background and scroll bar.
        r.next
            .checked_add(u32::try_from(rows).ok()?)?
            .checked_add(4)?;
        let selected = (state.selection < rows as u32).then_some(state.selection);
        let visible = rows
            .min(w.word_or(combo::VISIBLE_COUNT, u32::MAX) as usize)
            .max(1);
        let first = (selected.unwrap_or_default() as usize + 1).saturating_sub(visible);
        let font = w.word_or(combo::FONT, 1);
        let colors = w.combo_colors();
        let background = matches!(
            w.properties.get(&combo::LIST_DRAWABLE),
            Some(PropertyValue::Drawable(_))
        );
        let rect = |field, default| match w.properties.get(&field) {
            Some(PropertyValue::Rect(rect)) => *rect,
            _ => [default; 4],
        };
        let border = (flags & 1) as f32;
        let gutter = rect(combo::GUTTERS, 2.).map(|n| n + border);
        let offsets = rect(combo::SCROLL_OFFSETS, 0.);
        let offset = match w.properties.get(&combo::OFFSET) {
            Some(PropertyValue::Float(n)) => *n,
            _ => 0.,
        };
        let [x, y] = r.window_to_screen(w.parent?, [l, bottom - border + offset])?;
        let screen_h = hud::display_area(r)?[3];
        let width = right - l;
        let bar_width = if visible < rows {
            grid::BAR_THICKNESS
        } else {
            0.
        };
        let inner_width = width - gutter[0] - gutter[2] - bar_width;
        let labels: Vec<_> = w
            .combo_values()
            .iter()
            .map(|s| {
                let height = style
                    .as_ref()
                    .and_then(|m| m.measure(s, Some(f32::INFINITY)))
                    .filter(|h| *h > 0.)
                    .unwrap_or(grid::DEFAULT_ROW_HEIGHT);
                (s.clone(), height + 4.)
            })
            .collect();
        let height =
            (gutter[1] + gutter[3] + labels.iter().take(visible).map(|(_, h)| *h).sum::<f32>())
                .min(screen_h);
        let y = y.min(screen_h - height);
        if ![x, y, width, height, inner_width]
            .iter()
            .all(|n| n.is_finite())
            || width <= 0.
            || height <= 0.
        {
            return None;
        }
        let area = [x, y, x + width, y + height];
        let frame = r.popup_child(
            MAIN_WINDOW,
            if background { WINDOW_CLASS } else { GRID_CLASS },
            area,
        )?;
        let grid = if background {
            r.windows.get_mut(&frame)?.flags |= IGNORE_MOUSE;
            r.popup_child(frame, GRID_CLASS, [0., 0., width, height])?
        } else {
            frame
        };
        let inner = r.windows.get(&grid)?.grid.inner?;
        let body = r.attach_instance(inner)?;
        body.actual = Some([
            gutter[0],
            gutter[1],
            width - gutter[2] - bar_width,
            height - gutter[3],
        ]);
        let bar = if visible < rows {
            let area = [
                width - gutter[2] - bar_width + offsets[0],
                gutter[1] + offsets[1],
                width - gutter[2] - offsets[2],
                height - gutter[3] - offsets[3],
            ];
            let bar = r.popup_child(grid, SCROLLBAR_CLASS, area)?;
            let w = r.windows.get_mut(&bar)?;
            for (field, value) in [(SCROLLBAR_VISIBLE, visible), (SCROLLBAR_TOP, rows)] {
                w.properties
                    .insert(field, PropertyValue::Signed(value as i32));
            }
            Some(bar)
        } else {
            None
        };
        let mut cells = Vec::with_capacity(rows);
        for (text, height) in labels {
            let row = r.popup_child(inner, TEXT_CLASS, [0., 0., inner_width, height])?;
            let w = r.windows.get_mut(&row)?;
            w.flags |= IGNORE_MOUSE;
            w.properties.extend([
                (CAPTION_PROPERTY, PropertyValue::Text(text)),
                (combo::FONT, PropertyValue::Unsigned(font)),
                (0x6f43_fcce, PropertyValue::Rect([2.; 4])),
                (0x6f43_fccf, PropertyValue::Unsigned(1)),
                (0x6f43_fcd1, PropertyValue::Unsigned(0)),
                (0x6f43_fcd2, PropertyValue::Unsigned(2)),
            ]);
            cells.push((row, height));
        }
        let w = r.windows.get_mut(&grid)?;
        w.properties.extend([
            (hud::FILL_COLOR, PropertyValue::Unsigned(colors[1])),
            (combo::FONT, PropertyValue::Unsigned(font)),
            (grid::GRID_GUTTERS_PROPERTY, PropertyValue::Rect(gutter)),
            (
                grid::GRID_CELL_GUTTER_PROPERTY,
                PropertyValue::Rect([2.; 4]),
            ),
            (
                grid::GRID_SCROLLBAR_OFFSETS_PROPERTY,
                PropertyValue::Rect(offsets),
            ),
            (
                grid::GRID_FLAGS_PROPERTY,
                PropertyValue::Unsigned(
                    0x0800_2080 | ((flags & 1) << 9) | (u32::from(bar.is_some()) << 2),
                ),
            ),
        ]);
        w.grid.format.colors = [colors[1], colors[5], colors[3], 0];
        w.grid.selection = [1, 1];
        w.grid.first = [0, first as i32];
        w.grid.visible = [1., visible as f32];
        w.grid.selected = selected.map(|i| (0, i as i32)).into_iter().collect();
        for (i, &(row, height)) in cells.iter().enumerate() {
            w.grid.cells.insert(
                (0, i as i32),
                grid::Cell {
                    window: Some(row),
                    stretch: [true, true],
                    ..Default::default()
                },
            );
            w.grid.rows.insert(
                i as i32,
                grid::Track {
                    size: height,
                    cached: height,
                },
            );
        }
        let p = Self {
            owner,
            frame,
            grid,
            bar,
            bar_press: None,
            on_hover: flags & HOVER != 0,
            current: selected,
            hot: None,
            pressed: None,
            first,
            visible,
            rows: cells,
            colors,
        };
        p.paint(&mut r.windows);
        Some(p)
    }

    fn paint(&self, windows: &mut std::collections::BTreeMap<u32, Window>) {
        let mut top = 0.;
        for (i, &(handle, height)) in self.rows.iter().enumerate() {
            let Some(row) = windows.get_mut(&handle) else {
                continue;
            };
            if !(self.first..self.first + self.visible).contains(&i) {
                row.flags &= !1;
                continue;
            }
            row.flags |= 1;
            if let Some(area) = &mut row.actual {
                area[1] = top;
                area[3] = top + height;
            }
            top += height;
            let color = if self.hot == Some(i as u32) {
                2
            } else if self.current == Some(i as u32) {
                4
            } else {
                0
            };
            row.properties
                .insert(TEXT_COLOR, PropertyValue::Unsigned(self.colors[color]));
            row.properties.insert(
                hud::FILL_COLOR,
                PropertyValue::Unsigned(self.colors[color + 1]),
            );
        }
        if let Some(grid) = windows.get_mut(&self.grid) {
            grid.grid.first[1] = self.first as i32;
        }
        if let Some(bar) = self.bar.and_then(|b| windows.get_mut(&b)) {
            bar.scroll_target = self.first as i32;
            for field in [SCROLLBAR_VALUE, SCROLLBAR_TARGET] {
                bar.properties
                    .insert(field, PropertyValue::Signed(bar.scroll_target));
            }
        }
    }

    fn row_at(&self, r: &WindowRegistry, point: [f32; 2]) -> Option<u32> {
        let inner = r.windows.get(&self.grid)?.grid.inner?;
        let (valid, [x, y]) = r.screen_to_window(inner, point)?;
        let [l, t, right, b] = r.windows.get(&inner)?.actual?;
        if !valid || !(0.0..right - l).contains(&x) || !(0.0..b - t).contains(&y) {
            return None;
        }
        self.rows
            .iter()
            .enumerate()
            .skip(self.first)
            .take(self.visible)
            .find_map(|(i, (h, _))| {
                let [_, top, _, bottom] = r.windows.get(h)?.actual?;
                (top..bottom).contains(&y).then_some(i as u32)
            })
    }
}

impl Router<'_> {
    fn open_combo(&self, owner: u32) -> bool {
        let font = {
            let r = lock(self.windows);
            let Some(w) = r.windows.get(&owner) else {
                return false;
            };
            if w.combo.is_none() || w.combo_values().is_empty() || r.input.popup.is_some() {
                return false;
            }
            w.word_or(combo::FONT, 1)
        };
        let metrics = (font != 0).then(|| text::style_metrics(font)).flatten();
        let (grid, hover) = {
            let mut r = lock(self.windows);
            let Some(p) = Popup::create(&mut r, owner, metrics) else {
                return false;
            };
            let result = (p.grid, p.on_hover);
            r.input.popup = Some(Box::new(p));
            result
        };
        // Hover lists keep mouse focus available for their owner and do
        // not take keyboard focus. A click list is activated explicitly.
        self.capture(MOUSE, Some(grid), true);
        if !hover {
            self.focus(0, Some(grid));
        }
        if lock(self.windows).input.open_combo() == Some(owner) {
            combo::notify(self.windows, self.callback, owner, combo::OPENED, 1);
        }
        true
    }

    pub(super) fn close_combo(&self, choice: Option<u32>) {
        let Some(p) = lock(self.windows).input.popup.take() else {
            return;
        };
        if let Some(bar) = p.bar {
            self.release(MOUSE, bar);
        }
        self.release(MOUSE, p.grid);
        let current = lock(self.windows)
            .windows
            .get(&p.owner)
            .and_then(|w| w.combo.as_ref())
            .map(|s| s.selection);
        if let Some(index) = choice.or(p.current) {
            if current == Some(index) {
                combo::notify(self.windows, self.callback, p.owner, combo::TOOLTIP, index);
            } else {
                combo::select(self.windows, self.callback, p.owner, index);
            }
        }
        grid::remove_child(
            self.windows,
            &|event| {
                self.script(event);
            },
            MAIN_WINDOW,
            p.frame,
        );
        {
            let mut r = lock(self.windows);
            r.release_windows(vec![p.frame]);
            if let Some(state) = r.windows.get_mut(&p.owner).and_then(|w| w.combo.as_mut()) {
                state.hot = None;
                state.pressed = None;
                r.invalidate(p.owner);
            }
        }
        combo::notify(self.windows, self.callback, p.owner, combo::OPENED, 0);
    }

    pub(super) fn detach_combo(&self, handle: u32) {
        let closing = lock(self.windows)
            .input
            .popup
            .as_ref()
            .is_some_and(|p| p.owner == handle || p.grid == handle);
        if closing {
            self.close_combo(None);
        }
    }

    pub(super) fn close_hidden_combo(&self) {
        let owner = lock(self.windows).input.open_combo();
        if owner.is_some_and(|h| !Self::eligible(&lock(self.windows), MOUSE, h)) {
            self.close_combo(None);
        }
    }

    pub(super) fn combo_focus(&self, handle: u32, gained: bool) {
        let mut r = lock(self.windows);
        let Some(w) = r.windows.get_mut(&handle) else {
            return;
        };
        let hover = w.word_or(combo::FLAGS, 1) & HOVER != 0;
        let Some(state) = w.combo.as_mut() else {
            return;
        };
        if !gained && state.hot.take().is_some() {
            r.invalidate(handle);
        }
        if gained && hover && r.input.slots[MOUSE].capture.is_none() {
            drop(r);
            self.open_combo(handle);
        }
    }

    pub(super) fn combo_control(&self, event: UiEvent) -> bool {
        let mut r = lock(self.windows);
        let handle = event.window;
        let Some(w) = r.windows.get_mut(&handle) else {
            return false;
        };
        if w.combo.is_none() || !matches!(event.kind, MOVE | DOWN | UP) {
            return false;
        }
        if w.flags & 2 == 0 {
            drop(r);
            // A choice may have disabled its own combo box before this release.
            if event.kind == UP {
                self.release(MOUSE, handle);
            }
            return true;
        }
        let regions = image_frame::combo_regions(w);
        let [x, y, _, _] = event.area;
        let part = (0..=2).rev().find(|&i| {
            let [l, t, right, bottom] = regions[i];
            (l..right).contains(&x) && (t..bottom).contains(&y)
        });
        let hover = w.word_or(combo::FLAGS, 1) & HOVER != 0;
        let state = w.combo.as_mut().unwrap();
        if event.kind == DOWN {
            state.pressed = part;
        }
        if event.kind == UP {
            state.pressed = None;
        }
        state.hot = part;
        r.invalidate(handle);
        drop(r);
        if event.kind == DOWN && part.is_some() && !hover && !self.open_combo(handle) {
            self.capture(MOUSE, Some(handle), false);
        } else if event.kind == UP {
            self.release(MOUSE, handle);
        }
        true
    }

    fn combo_bar(&self, grid: u32, bar: u32, point: [f32; 2], kind: u32) {
        let regions = (kind == DOWN)
            .then(|| image_frame::control_regions(self.windows, bar))
            .flatten();
        let mut registry = lock(self.windows);
        let r = &mut *registry;
        let Some((_, local)) = r.screen_to_window(bar, point) else {
            return;
        };
        let Some(p) = r
            .input
            .popup
            .as_mut()
            .filter(|p| p.grid == grid && p.bar == Some(bar))
        else {
            return;
        };
        p.hot = None;
        p.pressed = None;
        if kind == UP {
            p.bar_press = None;
            drop(registry);
            self.capture(MOUSE, Some(grid), true);
            return;
        }
        if let Some(regions) = regions {
            p.bar_press = BarPress::new(local, regions);
        }
        let Some(press) = p.bar_press else { return };
        if let Some(value) = press.value(local[1], &r.windows[&bar], kind == DOWN) {
            p.first = value.min(p.rows.len() - p.visible);
        }
        p.paint(&mut r.windows);
        drop(registry);
        if kind == DOWN {
            self.capture(MOUSE, Some(bar), false);
        }
    }

    pub(super) fn combo_pointer(
        &self,
        input: UiMouseV1,
        point: [f32; 2],
        hit: Option<u32>,
    ) -> bool {
        let (owner, grid, bar, hover, held) = {
            let r = lock(self.windows);
            let Some(p) = r.input.popup.as_ref() else {
                return false;
            };
            (p.owner, p.grid, p.bar, p.on_hover, p.bar_press.is_some())
        };
        if let Some(bar) = bar.filter(|&b| held || (input.kind == DOWN && hit == Some(b))) {
            if matches!(input.kind, DOWN | MOVE | UP) {
                self.combo_bar(grid, bar, point, input.kind);
            }
            return true;
        }
        let over_grid = hit == Some(grid) || hit.is_some() && hit == bar;
        if !over_grid && (hit != Some(owner) && hover || input.kind == DOWN) {
            self.close_combo(None);
            return matches!(input.kind, DOWN | UP);
        }
        self.focus(MOUSE, hit);
        if !over_grid {
            return matches!(input.kind, DOWN | UP);
        }
        let (tooltip, choice) = {
            let mut r = lock(self.windows);
            let Some(p) = r.input.popup.as_ref().filter(|p| p.grid == grid) else {
                return true;
            };
            let row = p.row_at(&r, point);
            if input.kind == DOWN && !hover {
                drop(r);
                self.close_combo(row);
                // The release belongs to the combo box, not to the control
                // that was under the list. A script may have taken the mouse.
                if self.slot(MOUSE).capture.is_none() {
                    self.capture(MOUSE, Some(owner), false);
                }
                return true;
            }
            let r = &mut *r;
            let p = r.input.popup.as_mut().unwrap();
            let tooltip = if hover && row != p.hot { row } else { None };
            p.hot = row;
            let mut choice = None;
            match input.kind {
                DOWN => p.pressed = row,
                UP if p.pressed.take() == row => choice = row,
                UiMouseV1::WHEEL => {
                    let limit = p.rows.len() - p.visible;
                    p.first = p
                        .first
                        .saturating_add_signed(-input.key.signum() as isize)
                        .min(limit);
                }
                _ => {}
            }
            p.paint(&mut r.windows);
            (tooltip, choice)
        };
        if let Some(index) = tooltip {
            combo::notify(self.windows, self.callback, owner, combo::TOOLTIP, index);
        }
        if choice.is_some()
            && lock(self.windows)
                .input
                .popup
                .as_ref()
                .is_some_and(|p| p.grid == grid)
        {
            self.close_combo(choice);
        }
        true
    }
}
