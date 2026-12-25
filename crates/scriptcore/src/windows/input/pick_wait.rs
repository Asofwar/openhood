//! A build or buy tool reads the surface under the point of each mouse event.
//! The renderer names it only after a frame drawn with the pointer there, so
//! an event over the scene waits until that sample arrives.
use super::*;
use std::time::{Duration, Instant};

/// A viewport that draws no frames must not hold the input back for longer.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

pub(super) struct PickWait {
    position: [f32; 2],
    since: Instant,
}

impl Router<'_> {
    /// Dispatches the events in order. Returns those that still wait, the
    /// first of them for its sample.
    pub(super) fn drain(
        &self,
        queue: Vec<Packet>,
        tool: &dyn Fn() -> bool,
        now: Instant,
    ) -> Vec<Packet> {
        let mut queue = queue.into_iter().peekable();
        while let Some(packet) = queue.next() {
            if let Packet::Mouse(input) = packet {
                // The renderer samples one point per frame. While a tool
                // follows the pointer, only its last place matters.
                let passed = input.kind == MOVE
                    && matches!(queue.peek(), Some(Packet::Mouse(next)) if next.kind == MOVE);
                if tool() && (passed || self.awaits_pick(input, now)) {
                    if passed {
                        continue;
                    }
                    return std::iter::once(packet).chain(queue).collect();
                }
            }
            lock(self.windows).input.pick_wait = None;
            self.dispatch(packet);
        }
        Vec::new()
    }

    /// Whether the scene under the event has no sample of its point yet.
    /// Moves the pointer there, so that the next frame takes one.
    fn awaits_pick(&self, input: UiMouseV1, now: Instant) -> bool {
        if !matches!(input.kind, DOWN | UP | MOVE)
            || !input.position.iter().all(|n| (0.0..1.0).contains(n))
        {
            return false;
        }
        let Some((point, root_size)) = self.point(input.position) else {
            return false;
        };
        let hit = self.hit(point);
        let mut r = lock(self.windows);
        let Some(handle) = r.modal_target(hit) else {
            return false;
        };
        let Some(sampled) = r
            .windows
            .get(&handle)
            .and_then(|window| window.scene_pick.as_deref())
            .map(|sample| sample.at(point))
        else {
            return false;
        };
        if sampled {
            return false;
        }
        r.cursor.pointer = Some(LivePointerV1 {
            handle,
            position: point,
            root_size,
            scene: 1,
        });
        let wait = r
            .input
            .pick_wait
            .take()
            .filter(|wait| wait.position == input.position)
            .unwrap_or(PickWait {
                position: input.position,
                since: now,
            });
        let waited = now.duration_since(wait.since);
        r.input.pick_wait = Some(wait);
        drop(r);
        if waited >= LONGEST_WAIT && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            eprintln!(
                "UI_FAIL entry=scene_pick kind={} point={point:?}",
                input.kind
            );
        }
        waited < LONGEST_WAIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_pick::{kind, ScenePickV1};
    use std::cell::RefCell;

    #[test]
    fn a_tool_event_waits_for_the_surface_under_its_own_point() {
        let mut r = WindowRegistry::new();
        r.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some([0., 0., 640., 480.]);
        let windows = Mutex::new(r);
        let scene = init_scene_with(&windows, &|_| {}, 640, 480).unwrap();
        lock(&windows)
            .windows
            .get_mut(&scene)
            .unwrap()
            .events
            .extend([DOWN, UP, MOVE]);
        let seen = RefCell::new(Vec::new());
        let callback = |event: UiEvent| {
            let sample =
                pick::tool_hit_in(&windows, [event.area[0], event.area[1]].map(|v| v as i32));
            seen.borrow_mut().push((event.kind, sample.map(|s| s.2[0])));
            1
        };
        let router = Router {
            windows: &windows,
            callback: &callback,
        };
        let packet = |kind, x: f32| {
            Packet::Mouse(UiMouseV1 {
                kind,
                position: [x / 640., 0.5],
                key: if kind == MOVE { 0 } else { 1000 },
                modifiers: 0,
            })
        };
        let draw = || {
            let pointer = lock(&windows).cursor.pointer.unwrap();
            let sample = ScenePickV1 {
                pointer,
                kind: kind::FLOOR,
                object: 0,
                world: [pointer.position[0], 0., 0.],
                cas_id: -1,
            };
            assert_eq!(pick::publish(&windows, sample), 1);
        };
        let start = Instant::now();
        let on = || true;
        // A quick drag: the whole gesture arrives between two frames.
        let gesture = [
            (MOVE, 32.),
            (DOWN, 32.),
            (MOVE, 64.),
            (MOVE, 128.),
            (UP, 128.),
        ];
        let mut rest = gesture.map(|(kind, x)| packet(kind, x)).into();
        rest = router.drain(rest, &on, start);
        assert_eq!(rest.len(), 5);
        assert!(seen.borrow().is_empty());
        draw();
        rest = router.drain(rest, &on, start);
        assert_eq!(seen.take(), [(MOVE, Some(32.)), (DOWN, Some(32.))]);
        draw();
        rest = router.drain(rest, &on, start);
        assert_eq!(seen.take(), [(MOVE, Some(128.)), (UP, Some(128.))]);
        assert!(rest.is_empty());
        // Without frames the event goes on alone after the longest wait.
        rest = router.drain(vec![packet(DOWN, 256.)], &on, start);
        assert_eq!(rest.len(), 1);
        rest = router.drain(rest, &on, start + LONGEST_WAIT);
        assert!(rest.is_empty());
        assert_eq!(seen.take(), [(DOWN, None)]);
        // Live mode reads the last finished frame and never waits.
        rest = router.drain(vec![packet(UP, 320.)], &|| false, start);
        assert!(rest.is_empty());
        assert_eq!(seen.take(), [(UP, None)]);
    }
}
