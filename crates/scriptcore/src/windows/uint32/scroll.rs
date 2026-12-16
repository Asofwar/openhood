//! The target setter and an attached scroll bar's frame clock share the
//! same start value. A new target begins at the last published value.

use super::*;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_millis(150);

#[derive(Clone, Copy)]
pub(in crate::windows) struct Motion {
    origin: i32,
    since: Instant,
}

pub(in crate::windows) fn target(bar: &mut Window, value: i32) {
    let origin = scrollbar_field(bar, SCROLLBAR_VALUE);
    bar.scroll_motion = (origin != value).then(|| Motion {
        origin,
        since: Instant::now(),
    });
}

fn tick(bar: &mut Window, handle: u32, now: Instant, sent: &mut Vec<UiEvent>) -> bool {
    let goal = scrollbar_field(bar, SCROLLBAR_TARGET);
    if scrollbar_field(bar, SCROLLBAR_FLAGS) as u32 & SCROLLBAR_SNAP == 0
        || goal == scrollbar_field(bar, SCROLLBAR_VALUE)
    {
        bar.scroll_motion = None;
        return true;
    }
    let Some(motion) = bar.scroll_motion else {
        // A layout or a released drag can supply a target before the first tick.
        if !scroll_to(bar, goal) {
            return false;
        }
        if let Some(motion) = &mut bar.scroll_motion {
            motion.since = now;
        }
        return true;
    };
    let elapsed = now.saturating_duration_since(motion.since);
    let next = if elapsed >= INTERVAL {
        bar.scroll_motion = None;
        goal
    } else {
        let fraction = elapsed.as_secs_f64() / INTERVAL.as_secs_f64();
        let delta = goal.wrapping_sub(motion.origin);
        truncate((f64::from(motion.origin) + f64::from(delta) * fraction) as f32)
    };
    bar_set_value(bar, handle, next, true, sent).is_some()
}

pub(in crate::windows) fn advance() {
    let now = Instant::now();
    let bars = lock(&WINDOWS)
        .windows
        .iter()
        .filter_map(|(&id, w)| {
            (family(w) == Family::Scrollbar
                && w.attached
                && w.flags & BUTTON_STATE_FLAG != 0
                && (w.scroll_motion.is_some()
                    || (scrollbar_field(w, SCROLLBAR_FLAGS) as u32 & SCROLLBAR_SNAP != 0
                        && scrollbar_field(w, SCROLLBAR_TARGET)
                            != scrollbar_field(w, SCROLLBAR_VALUE))))
            .then_some(id)
        })
        .collect::<Vec<_>>();
    for handle in bars {
        // A change callback can destroy, reparent or start dragging another bar.
        let mut registry = lock(&WINDOWS);
        if registry.scroll_held(handle) {
            continue;
        }
        let Some(bar) = registry.windows.get_mut(&handle).filter(|w| w.attached) else {
            continue;
        };
        let mut sent = Vec::new();
        if !tick(bar, handle, now, &mut sent) {
            drop(registry);
            crate::saved_native_reader::record_initialization_stub(
                "UIManager_SetUInt32PropertyImpl",
            );
        } else if !sent.is_empty() {
            registry.invalidate(handle);
            deliver(&WINDOWS, registry, &send_to_script, handle, sent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_target_restarts_from_the_last_value_and_reports_each_change_once() {
        let mut bar = Window::new(SCROLLBAR_CLASS);
        bar.attached = true;
        bar.id = 19;
        bar.properties
            .insert(SCROLLBAR_FLAGS, PropertyValue::Unsigned(SCROLLBAR_SNAP));
        assert!(scroll_to(&mut bar, 45));
        let first = bar.scroll_motion.unwrap().since;
        let mut sent = Vec::new();
        for _ in 0..2 {
            assert!(tick(&mut bar, 7, first + INTERVAL / 2, &mut sent));
        }
        assert_eq!(scrollbar_field(&bar, SCROLLBAR_VALUE), 22);
        assert_eq!(sent.len(), 1);
        assert_eq!(
            (sent[0].argument, sent[0].second, sent[0].third),
            (19, 0, 22)
        );
        assert!(scroll_to(&mut bar, 12));
        let second = bar.scroll_motion.unwrap().since;
        assert!(tick(&mut bar, 7, second + INTERVAL / 2, &mut sent));
        assert_eq!(scrollbar_field(&bar, SCROLLBAR_VALUE), 17);
        assert!(tick(&mut bar, 7, second + INTERVAL, &mut sent));
        assert_eq!(scrollbar_field(&bar, SCROLLBAR_VALUE), 12);
        assert_eq!(scrollbar_field(&bar, SCROLLBAR_TARGET), 12);
        assert!(bar.scroll_motion.is_none());
        assert_eq!(sent.len(), 3);
    }

    #[test]
    fn target_without_smoothing_does_not_change_the_current_value() {
        let mut bar = Window::new(SCROLLBAR_CLASS);
        assert!(scroll_to(&mut bar, 27));
        let mut sent = Vec::new();
        let now = Instant::now();
        assert!(tick(&mut bar, 2, now + INTERVAL, &mut sent));
        assert_eq!(scrollbar_field(&bar, SCROLLBAR_TARGET), 27);
        assert_eq!(scrollbar_field(&bar, SCROLLBAR_VALUE), 0);
        assert!(sent.is_empty());
    }
}
