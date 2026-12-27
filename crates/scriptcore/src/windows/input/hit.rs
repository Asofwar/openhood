//! Input walks the front branch first. A clipping ancestor that fails its
//! own hit test suppresses all descendants, even if its mouse flag is off.
use super::*;

const IGNORE_MOUSE: u32 = 0x10;
const COMPLEX: u32 = 0x20;
const CLIP: u32 = 0x400;
const IGNORE_CHILDREN: u32 = 0x1000;

enum Step {
    Visit(u32),
    Accept(u32),
}

impl Router<'_> {
    pub(super) fn hit(&self, point: [f32; 2]) -> Option<u32> {
        let mut stack = vec![Step::Visit(MAIN_WINDOW)];
        while let Some(step) = stack.pop() {
            let handle = match step {
                Step::Visit(h) => h,
                Step::Accept(h) => {
                    if lock(self.windows)
                        .windows
                        .get(&h)
                        .is_some_and(|w| w.attached && w.flags & 1 != 0)
                    {
                        return Some(h);
                    }
                    continue;
                }
            };
            let Some((flags, local, inside)) = self.bounds(handle, point) else {
                continue;
            };
            let inside = inside
                && (flags & COMPLEX == 0
                    || self
                        .script(UiEvent {
                            area: [local[0], local[1], 0., 0.],
                            ..window_event(handle, HIT, 0)
                        })
                        .map_or(true, |reply| reply & 2 != 0));
            if !inside && flags & CLIP != 0 {
                continue;
            }
            if inside && flags & IGNORE_MOUSE == 0 {
                stack.push(Step::Accept(handle));
            }
            if flags & IGNORE_CHILDREN == 0 {
                if let Some(w) = lock(self.windows)
                    .windows
                    .get(&handle)
                    .filter(|w| w.attached)
                {
                    stack.extend(w.children.iter().rev().copied().map(Step::Visit));
                }
            }
        }
        None
    }

    fn bounds(&self, handle: u32, point: [f32; 2]) -> Option<(u32, [f32; 2], bool)> {
        let r = lock(self.windows);
        let w = r.windows.get(&handle)?;
        if !w.attached
            || w.flags & 1 == 0
            || r.cursor.active_window() == Some(handle)
            || r.anchors
                .get(&handle)
                .is_some_and(map_tags::Anchors::waiting_for_origin)
        {
            return None;
        }
        let (valid, local) = r.screen_to_window(handle, point)?;
        let [l, t, right, bottom] = w.actual?;
        let inside = valid
            && (0.0..=right - l).contains(&local[0])
            && (0.0..=bottom - t).contains(&local[1])
            && !r.passes_grid_margin(handle, local);
        Some((w.flags, local, inside))
    }
}

impl WindowRegistry {
    /// Drawing a grid narrows its clip to the client area, and a window below
    /// a clipping ancestor takes the pointer only within its clip. So the
    /// margins of such a grid leave the pointer to the windows behind it, as
    /// the arrows of `ItemGrid`. Without a clipping ancestor a grid keeps its
    /// whole area.
    pub(in crate::windows) fn passes_grid_margin(&self, handle: u32, point: [f32; 2]) -> bool {
        let Some(grid) = self.grid_window(handle) else {
            return false;
        };
        let mut parent = grid.parent.and_then(|p| self.windows.get(&p));
        while let Some(window) = parent {
            if window.flags & CLIP != 0 {
                return self.client_area(handle).is_some_and(|[l, t, r, b]| {
                    !(l..=r).contains(&point[0]) || !(t..=b).contains(&point[1])
                });
            }
            parent = window.parent.and_then(|p| self.windows.get(&p));
        }
        false
    }
}

pub(in crate::windows) fn window_at(point: [f32; 2]) -> Option<u32> {
    router().hit(point)
}
