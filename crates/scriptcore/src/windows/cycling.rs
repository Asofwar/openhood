//! One visible child layer at a time. The ordinary window tree, focus and
//! script visibility flags are not altered by the renderer.
use super::*;
use std::cell::Cell;
use std::time::Instant;

pub(super) struct Renderer {
    interval: f32,
    frame: Cell<(Instant, usize)>,
}

impl Renderer {
    fn new(interval: f32, now: Instant) -> Self {
        Self {
            interval,
            frame: Cell::new((now, 0)),
        }
    }

    pub(super) fn child(&self, r: &WindowRegistry, owner: &Window, now: Instant) -> Option<u32> {
        let mut children = owner.children.iter().rev().copied().filter(|&h| {
            r.windows
                .get(&h)
                .is_some_and(|w| w.flags & 1 != 0 || r.effects.transitioning(h))
        });
        let (last, index) = self.frame.get();
        let (last, index) = if now.saturating_duration_since(last).as_secs_f32() > self.interval {
            (now, index.saturating_add(1))
        } else {
            (last, index)
        };
        if let Some(handle) = children.clone().nth(index) {
            self.frame.set((last, index));
            return Some(handle);
        }
        self.frame.set((last, 0));
        children.next()
    }
}

pub(crate) fn set(handle: u32, interval: Option<f32>) {
    let mut r = lock(&WINDOWS);
    if let Some(w) = r.windows.get_mut(&handle) {
        w.cycle = interval.map(|seconds| Box::new(Renderer::new(seconds, Instant::now())));
        r.invalidate(handle);
    }
}

pub(crate) fn attach_flash(handle: u32) {
    if let Some(w) = lock(&WINDOWS).windows.get_mut(&handle) {
        w.camera_flash = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn cycles_in_paint_order_one_step_per_draw_and_restarts_after_the_last() {
        let mut r = WindowRegistry::new();
        let parent = r.add_native(0, 3, false).unwrap();
        let first = r.add_native(3, 4, false).unwrap();
        let other = r.add_native(3, 5, false).unwrap();
        let now = Instant::now();
        let cycle = Renderer::new(1., now);
        let child =
            |seconds| cycle.child(&r, &r.windows[&parent], now + Duration::from_secs(seconds));
        assert_eq!(child(0), Some(first));
        assert_eq!(child(1), Some(first));
        assert_eq!(child(4), Some(other));
        assert_eq!(child(4), Some(other));
        assert_eq!(child(6), Some(first));
        assert_eq!(r.windows[&parent].children, [other, first]);
    }
}
