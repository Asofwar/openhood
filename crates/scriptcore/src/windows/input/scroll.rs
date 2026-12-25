//! The scroll bar's own mouse procedure. A changed value goes out as a command
//! that a ScrollWindow or the script answers.
use super::*;
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) struct Press {
    handle: u32,
    part: usize,
    offset: f32,
    travel: f32,
    inside: bool,
    since: Instant,
}

impl Input {
    pub(super) fn cancel_scroll(&mut self, handle: u32) {
        if self.scroll_press.is_some_and(|p| p.handle == handle) {
            self.scroll_press = None;
        }
    }
}

impl WindowRegistry {
    fn scroll_axis(&self, handle: u32) -> Option<usize> {
        let bar = self.windows.get(&handle)?;
        if !bar.attached
            || family(bar) != Family::Scrollbar
            || bar.flags & 3 != 3
            // OpenHood does not move a grid with the bars the grid made.
            || self
                .grid_window(bar.parent?)
                .is_some_and(|grid| grid.grid.owns_bar(handle))
        {
            return None;
        }
        Some(usize::from(
            scrollbar_field(bar, SCROLLBAR_ORIENTATION) != 1,
        ))
    }

    /// Dragging and held-arrow repeat have their own clocks. Do not also
    /// interpolate toward the target on the same frame.
    pub(in crate::windows) fn scroll_held(&self, handle: u32) -> bool {
        self.input.scroll_press.is_some_and(|p| {
            p.handle == handle
                && (p.part == 3
                    || matches!(p.part, 1 | 6)
                        && self
                            .windows
                            .get(&handle)
                            .is_some_and(|bar| scrollbar_field(bar, SCROLLBAR_FLAGS) & 1 != 0))
        })
    }
}

fn part_at(regions: &[[f32; 4]; 7], point: [f32; 2]) -> Option<usize> {
    [3, 5, 2, 6, 1, 4, 0].into_iter().find(|&index| {
        let [l, t, r, b] = regions[index];
        (l..r).contains(&point[0]) && (t..b).contains(&point[1])
    })
}

impl Press {
    fn start(handle: u32, regions: &[[f32; 4]; 7], point: [f32; 2], axis: usize) -> Option<Self> {
        let thumb = regions[3];
        let track = regions[4];
        Some(Self {
            handle,
            part: part_at(regions, point)?,
            offset: point[axis] - thumb[axis] + track[axis],
            travel: (track[axis + 2] - track[axis]) - (thumb[axis + 2] - thumb[axis]),
            inside: true,
            since: Instant::now(),
        })
    }

    fn start_value(self, bar: &mut Window, sent: &mut Vec<UiEvent>) -> Option<()> {
        let get = |id| scrollbar_field(bar, id);
        let current = get(SCROLLBAR_VALUE);
        let step = get(SCROLLBAR_ARROW);
        let page = get(SCROLLBAR_VISIBLE).wrapping_sub(get(0xeec1_c005)).max(1);
        let flags = get(SCROLLBAR_FLAGS);
        let (value, delay) = match self.part {
            1 => (current.wrapping_sub(step), flags & 3),
            6 => (current.wrapping_add(step), flags & 3),
            2 => (current.wrapping_sub(page), flags & 2),
            5 => (current.wrapping_add(page), flags & 2),
            3 => {
                bar.scroll_motion = None;
                bar.properties
                    .insert(SCROLLBAR_TARGET, PropertyValue::Signed(current));
                return Some(());
            }
            _ => return Some(()),
        };
        scroll_to(bar, value).then_some(())?;
        if delay == 0 {
            let target = scrollbar_field(bar, SCROLLBAR_TARGET);
            bar_set_value(bar, self.handle, target, true, sent)?;
        } else if matches!(self.part, 1 | 6) && flags & 1 != 0 {
            bar.scroll_motion = None;
        }
        Some(())
    }

    fn drag(self, position: f32, bar: &mut Window, sent: &mut Vec<UiEvent>) -> Option<()> {
        let min = scrollbar_field(bar, SCROLLBAR_MIN);
        let span = scrollbar_field(bar, SCROLLBAR_TOP)
            .wrapping_sub(scrollbar_field(bar, SCROLLBAR_VISIBLE))
            .wrapping_sub(min);
        let delta = if self.travel > 0. {
            (f64::from(span) * f64::from(position - self.offset) / f64::from(self.travel) + 0.5)
                .floor() as i32
        } else {
            0
        };
        bar_set_value(bar, self.handle, min.wrapping_add(delta), true, sent)?;
        let current = scrollbar_field(bar, SCROLLBAR_VALUE);
        bar.properties
            .insert(SCROLLBAR_TARGET, PropertyValue::Signed(current));
        Some(())
    }
}

impl Router<'_> {
    pub(super) fn scroll_control(&self, event: UiEvent) -> bool {
        if !matches!(event.kind, DOWN | MOVE | UP) {
            return false;
        }
        let handle = event.window;
        let Some(axis) = lock(self.windows).scroll_axis(handle) else {
            return false;
        };
        let local = [event.area[0], event.area[1]];
        let mut sent = Vec::new();
        if event.kind == UP {
            let press = lock(self.windows)
                .input
                .scroll_press
                .filter(|p| p.handle == handle);
            self.release(MOUSE, handle);
            if press.is_some_and(|p| p.part == 3) {
                if let Some(bar) = lock(self.windows).windows.get_mut(&handle) {
                    let value = scrollbar_field(bar, SCROLLBAR_VALUE);
                    if !scroll_to(bar, value) {
                        crate::saved_native_reader::record_initialization_stub(
                            "UIManager_SetupScrollbarsImpl",
                        );
                    }
                }
            }
            return true;
        }
        if event.kind == DOWN {
            let Some(regions) = image_frame::scrollbar_regions(self.windows, handle) else {
                return false;
            };
            let Some(press) = Press::start(handle, &regions, local, axis) else {
                return true;
            };
            self.capture(MOUSE, Some(handle), false);
            let mut registry = lock(self.windows);
            if registry.input.slots[MOUSE].capture != Some(handle)
                || registry.scroll_axis(handle).is_none()
            {
                return true;
            }
            registry.input.scroll_press = Some(press);
            if let Some(bar) = registry.windows.get_mut(&handle) {
                if press.start_value(bar, &mut sent).is_none() {
                    crate::saved_native_reader::record_initialization_stub(
                        "UIManager_SetupScrollbarsImpl",
                    );
                }
            }
            deliver(
                self.windows,
                registry,
                &|e| {
                    (self.callback)(e);
                },
                handle,
                sent,
            );
        } else {
            let Some(press) = lock(self.windows)
                .input
                .scroll_press
                .filter(|p| p.handle == handle)
            else {
                return true;
            };
            if press.part == 3 {
                let mut registry = lock(self.windows);
                if let Some(bar) = registry.windows.get_mut(&handle) {
                    if press.drag(local[axis], bar, &mut sent).is_none() {
                        crate::saved_native_reader::record_initialization_stub(
                            "UIManager_SetupScrollbarsImpl",
                        );
                    }
                }
                deliver(
                    self.windows,
                    registry,
                    &|e| {
                        (self.callback)(e);
                    },
                    handle,
                    sent,
                );
            } else if matches!(press.part, 1 | 6) {
                let over = image_frame::scrollbar_regions(self.windows, handle)
                    .and_then(|regions| part_at(&regions, local));
                if let Some(held) = lock(self.windows)
                    .input
                    .scroll_press
                    .as_mut()
                    .filter(|p| p.handle == handle)
                {
                    held.inside = over == Some(press.part);
                }
            }
        }
        true
    }

    pub(super) fn held_arrow(&self, now: Instant) {
        let mut registry = lock(self.windows);
        let Some(press) = registry.input.scroll_press else {
            return;
        };
        let handle = press.handle;
        if !matches!(press.part, 1 | 6)
            || !registry.scroll_held(handle)
            || registry.scroll_axis(handle).is_none()
        {
            return;
        }
        let step = scrollbar_field(&registry.windows[&handle], SCROLLBAR_ARROW);
        let elapsed = now.saturating_duration_since(press.since).as_secs_f64();
        let advance = truncate((elapsed * f64::from(step)) as f32);
        if advance < 1 {
            return;
        }
        if let Some(held) = registry.input.scroll_press.as_mut() {
            held.since = now;
        }
        if !press.inside {
            return;
        }
        let Some(bar) = registry.windows.get_mut(&handle) else {
            return;
        };
        let current = scrollbar_field(bar, SCROLLBAR_VALUE);
        let value = if press.part == 1 {
            current.wrapping_sub(advance)
        } else {
            current.wrapping_add(advance)
        };
        let mut sent = Vec::new();
        if bar_set_value(bar, handle, value, true, &mut sent).is_none() {
            crate::saved_native_reader::record_initialization_stub("UIManager_SetupScrollbarsImpl");
        }
        deliver(
            self.windows,
            registry,
            &|e| {
                (self.callback)(e);
            },
            handle,
            sent,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// `ItemGrid` keeps its scroll bars beside the grid and scrolls it itself.
    #[test]
    fn a_bar_beside_a_grid_reports_its_value_to_the_script() {
        use std::cell::RefCell;
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 200., 80.]);
        let (h, _) = r.create(SCROLLBAR_CLASS).unwrap();
        let bar = r.windows.get_mut(&h).unwrap();
        bar.set_requested_area([0., 0., 16., 80.]);
        bar.properties.extend(
            [
                (SCROLLBAR_ORIENTATION, 2),
                (SCROLLBAR_MIN, 0),
                (SCROLLBAR_TOP, 10),
                (SCROLLBAR_VISIBLE, 2),
                (SCROLLBAR_VALUE, 3),
                (SCROLLBAR_ARROW, 1),
            ]
            .map(|(id, value)| (id, PropertyValue::Signed(value))),
        );
        bar.events.insert(scroll_window::CHANGED);
        let windows = Mutex::new(r);
        add_child(&windows, &|_| {}, MAIN_WINDOW, h);
        let sent = RefCell::new(Vec::new());
        let callback = |event: UiEvent| {
            sent.borrow_mut().push(event.kind);
            1
        };
        let router = Router {
            windows: &windows,
            callback: &callback,
        };
        for kind in [DOWN, UP] {
            assert!(router.scroll_control(UiEvent {
                area: [8., 79., 0., 0.],
                ..window_event(h, kind, 1000)
            }));
        }
        let value = scrollbar_field(&lock(&windows).windows[&h], SCROLLBAR_VALUE);
        assert_eq!(value, 4);
        assert_eq!(sent.take(), [scroll_window::CHANGED]);
    }

    #[test]
    fn dragging_and_holding_use_the_same_track_and_release_capture() {
        let mut r = WindowRegistry::new();
        let screen = [0., 0., 200., 80.];
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some(screen);
        let (panel, _) = r.create(WINDOW_CLASS).unwrap();
        let (item, _) = r.create(WINDOW_CLASS).unwrap();
        r.windows
            .get_mut(&panel)
            .unwrap()
            .set_requested_area(screen);
        r.windows
            .get_mut(&item)
            .unwrap()
            .set_requested_area([0., 0., 400., 80.]);
        r.insert_child(panel, item).unwrap();
        let windows = Mutex::new(r);
        assert!(setup_scrollbars_with(&windows, &|_| {}, panel, [2, 1]));
        add_child(&windows, &|_| {}, MAIN_WINDOW, panel);
        let h = lock(&windows)
            .child(panel, SCROLLBAR_IDS[0], false)
            .unwrap();
        let router = Router {
            windows: &windows,
            callback: &|_| 0,
        };
        let mouse = |kind, x| {
            router.scroll_control(UiEvent {
                area: [x, 9., 0., 0.],
                ..window_event(h, kind, 1000)
            })
        };
        assert!(mouse(DOWN, 36.));
        assert_eq!(router.slot(MOUSE).capture, Some(h));
        assert!(mouse(MOVE, 202.));
        assert_eq!(lock(&windows).requested(item), Some([-200., 0., 200., 80.]));
        assert!(mouse(UP, 202.));
        assert_eq!(router.slot(MOUSE).capture, None);
        lock(&windows)
            .windows
            .get_mut(&h)
            .unwrap()
            .properties
            .extend([
                (SCROLLBAR_ARROW, PropertyValue::Signed(20)),
                (SCROLLBAR_FLAGS, PropertyValue::Unsigned(1)),
            ]);
        assert!(mouse(DOWN, 4.));
        let start = lock(&windows).input.scroll_press.unwrap().since;
        router.held_arrow(start + Duration::from_millis(250));
        assert_eq!(lock(&windows).requested(item), Some([-195., 0., 205., 80.]));
        assert!(mouse(MOVE, 95.));
        router.held_arrow(start + Duration::from_secs(1));
        assert_eq!(lock(&windows).requested(item), Some([-195., 0., 205., 80.]));
        router.release(MOUSE, h);
        assert!(!lock(&windows).scroll_held(h));
    }
}
