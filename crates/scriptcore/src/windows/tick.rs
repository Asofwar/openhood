//! Script tick subscriptions are driven by presented UI frames.
use super::*;

#[cfg(test)]
mod tests;

const TICK: u32 = 12;

/// Order on the manager's tick list is independent of draw order. A flag
/// can place a window on the list before the script starts listening.
#[derive(Default)]
pub(super) struct TickList {
    next: u64,
    listeners: BTreeMap<u64, u32>,
}

impl TickList {
    pub(super) fn remove(&mut self, window: &Window) {
        if let Some(slot) = window.tick_slot {
            self.listeners.remove(&slot);
        }
    }
}

impl WindowRegistry {
    pub(super) fn set_registration(&mut self, handle: u32, kind: u32, enabled: bool) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        if enabled {
            // The first type installs the script procedure in front.
            if window.events.is_empty() {
                window.before_script = 0;
            }
            window.events.insert(kind);
        } else {
            window.events.remove(&kind);
        }
        if kind == TICK {
            self.sync_tick(handle);
        }
    }

    /// Removing the script procedure leaves other window procedures intact.
    /// The native tick flag can keep the window in the manager's list.
    pub(super) fn deregister_all_events(&mut self, handle: u32) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        if !window.events.is_empty() {
            window.events.clear();
            self.sync_tick(handle);
        }
    }

    pub(super) fn sync_tick(&mut self, handle: u32) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        let listens = window.events.contains(&TICK);
        if !window.attached || (!listens && window.flags & BUTTON_STATE_FLAG == 0) {
            self.ticks.remove(window);
            window.tick_slot = None;
            return;
        }
        let slot = *window.tick_slot.get_or_insert_with(|| {
            self.ticks.next += 1;
            self.ticks.next
        });
        if listens {
            self.ticks.listeners.insert(slot, handle);
        } else {
            self.ticks.listeners.remove(&slot);
        }
    }
}

/// Read the next listener after each callback. A callback can rearrange
/// the list, detach a subtree or replace its own subscription.
fn dispatch(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent)) {
    let mut cursor = 0;
    let mut sent = BTreeSet::new();
    loop {
        let mut registry = lock(windows);
        let Some((&slot, &handle)) = registry.ticks.listeners.range((cursor + 1)..).next() else {
            break;
        };
        cursor = slot;
        if !sent.insert(handle) {
            continue;
        }
        // ProcessEventCallback releases the recipient in its finally block.
        // The destination wrapper owns a second, independent reference.
        let window = registry.retain_result(Some(handle));
        let destination = registry.retain_result(Some(handle));
        drop(registry);
        events(UiEvent {
            window,
            kind: TICK,
            source: 0,
            destination,
            argument: 0,
            second: 0,
            third: 0,
            area: [0.; 4],
        });
    }
}

pub(super) fn process() {
    if SCRIPT_EVENTS.get().is_some() {
        dispatch(&WINDOWS, &send_to_script);
    }
}
