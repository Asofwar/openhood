//! Display levels of lots: how high each lot is shown, and the active lot.
//!
//! Every lot keeps the level it shows, the level it was loaded at and its
//! level range. The shown level enables the floors from the lowest level up
//! to it for scene queries; a level below zero shows a basement. Setting a
//! level clamps it to the range, where the top may go one above the highest
//! level ("show everything") only when a roof starts on the highest level.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// The display level state of one lot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisplayLevels {
    pub(crate) current: i32,
    pub(crate) initial: i32,
    pub(crate) min: i32,
    pub(crate) max: i32,
    /// A roof starts on the highest level.
    pub(crate) roof_on_top: bool,
}

impl DisplayLevels {
    /// The state of a lot as loaded: the saved level is taken as it is,
    /// unclamped, and becomes the initial level too.
    pub(crate) fn loaded(saved: i32, [min, max]: [i32; 2], roof_on_top: bool) -> Self {
        Self {
            current: saved,
            initial: saved,
            min,
            max,
            roof_on_top,
        }
    }

    /// The highest level a set may reach.
    pub(crate) fn max_available(&self) -> i32 {
        self.max.saturating_add(i32::from(self.roof_on_top))
    }

    fn clamp(&self, level: i32) -> i32 {
        level.min(self.max_available()).max(self.min)
    }

    /// `World_LotSetDisplayLevelImpl`: clamp and apply; `false` when the
    /// level does not change.
    pub(crate) fn set(&mut self, level: i32) -> bool {
        let level = self.clamp(level);
        if level == self.current {
            return false;
        }
        self.current = level;
        true
    }

    /// `World_LotChangeDisplayLevelImpl`: one level up or down, clamped.
    /// The level is applied even when it stays the same.
    pub(crate) fn change(&mut self, up: bool) {
        let step = if up { 1 } else { -1 };
        self.current = self.clamp(self.current.saturating_add(step));
    }

    /// `LotDisplayLevelInfo`: current, lowest, highest, level count,
    /// initial and highest available level.
    pub(crate) fn info(&self) -> [i32; 6] {
        [
            self.current,
            self.min,
            self.max,
            self.max.saturating_sub(self.min).saturating_add(1),
            self.initial,
            self.max_available(),
        ]
    }

    /// A level below the ground is shown.
    pub(crate) fn basement_shown(&self) -> bool {
        self.current < 0
    }
}

/// Lots and the active lot of the mounted world.
#[derive(Debug, Default)]
struct State {
    lots: HashMap<u64, DisplayLevels>,
    /// Lots whose save holds no display levels, so polling skips the parse.
    unloadable: HashSet<u64>,
    active: Option<u64>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Forget every lot, as when a world mounts.
pub(crate) fn reset() {
    if let Ok(mut state) = STATE.lock() {
        *state = Some(State::default());
    }
}

/// Like [`with_lot`], but remembers a lot whose levels `load` could not read
/// (`Some(None)`) until the world remounts or the lot is removed. `None` from
/// `load` means its source is not ready yet and is not remembered.
pub(crate) fn with_cached_lot<T>(
    lot: u64,
    load: impl FnOnce() -> Option<Option<DisplayLevels>>,
    query: impl FnOnce(&mut DisplayLevels) -> T,
) -> Option<T> {
    STATE
        .lock()
        .ok()?
        .get_or_insert_with(State::default)
        .cached(lot, load, query)
}

impl State {
    fn cached<T>(
        &mut self,
        lot: u64,
        load: impl FnOnce() -> Option<Option<DisplayLevels>>,
        query: impl FnOnce(&mut DisplayLevels) -> T,
    ) -> Option<T> {
        if !self.lots.contains_key(&lot) {
            if self.unloadable.contains(&lot) {
                return None;
            }
            let levels = load()?;
            let Some(levels) = levels else {
                self.unloadable.insert(lot);
                return None;
            };
            self.lots.insert(lot, levels);
        }
        self.lots.get_mut(&lot).map(query)
    }
}

/// Run `query` on a lot's state, loading it with `load` the first time.
/// `None` when the lot cannot be loaded.
pub(crate) fn with_lot<T>(
    lot: u64,
    load: impl FnOnce() -> Option<DisplayLevels>,
    query: impl FnOnce(&mut DisplayLevels) -> T,
) -> Option<T> {
    let mut state = STATE.lock().ok()?;
    let state = state.get_or_insert_with(State::default);
    let levels = match state.lots.entry(lot) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::hash_map::Entry::Vacant(entry) => entry.insert(load()?),
    };
    Some(query(levels))
}

/// `World_SetActiveLotImpl`.
pub(crate) fn set_active(lot: u64) {
    if let Ok(mut state) = STATE.lock() {
        state.get_or_insert_with(State::default).active = Some(lot);
    }
}

pub(crate) fn active() -> Option<u64> {
    active_notification().filter(|&id| id != 0)
}

#[cfg(native_stubs)]
pub(crate) fn remove_lot(id: u64) {
    if let Ok(mut state) = STATE.lock() {
        if let Some(current) = state.as_mut() {
            current.lots.remove(&id);
            current.unloadable.remove(&id);
            if current.active == Some(id) {
                current.active = Some(0);
            }
        }
    }
}

/// The scene distinguishes an explicit clear from a world with no messages yet.
pub(crate) fn active_notification() -> Option<u64> {
    STATE.lock().ok()?.as_ref()?.active
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lot_without_levels_is_parsed_once_and_an_unready_source_again() {
        let mut state = State::default();
        let levels = DisplayLevels::loaded(1, [0, 1], false);
        let loads = std::cell::Cell::new(0);
        let read = |state: &mut State, result| {
            state.cached(
                4,
                || {
                    loads.set(loads.get() + 1);
                    result
                },
                |l| l.current,
            )
        };
        // The source is not ready: nothing is remembered.
        assert_eq!(read(&mut state, None), None);
        assert_eq!(read(&mut state, Some(None)), None);
        assert_eq!(read(&mut state, Some(Some(levels))), None);
        assert_eq!(loads.get(), 2);
        let mut ready = State::default();
        assert_eq!(read(&mut ready, Some(Some(levels))), Some(1));
        assert_eq!(read(&mut ready, Some(None)), Some(1));
        assert_eq!(loads.get(), 3);
    }

    #[test]
    fn loading_keeps_the_saved_level_unclamped() {
        let levels = DisplayLevels::loaded(7, [-1, 2], false);
        assert_eq!(levels.info(), [7, -1, 2, 4, 7, 2]);
    }

    #[test]
    fn set_clamps_to_the_range_and_a_roofed_top_allows_one_more() {
        let mut levels = DisplayLevels::loaded(1, [-1, 2], false);
        assert!(levels.set(9));
        assert_eq!(levels.current, 2);
        assert!(!levels.set(2));
        assert!(levels.set(-5));
        assert_eq!(levels.current, -1);
        assert!(levels.basement_shown());
        let mut roofed = DisplayLevels::loaded(1, [0, 2], true);
        assert!(roofed.set(9));
        assert_eq!(roofed.current, 3);
        assert_eq!(roofed.info()[5], 3);
    }

    #[test]
    fn roof_up_is_a_set_one_above_the_highest_level() {
        let roof_up = |levels: &mut DisplayLevels| levels.set(levels.max + 1);
        let mut plain = DisplayLevels::loaded(0, [0, 2], false);
        assert!(roof_up(&mut plain));
        assert_eq!(plain.current, 2);
        assert!(!roof_up(&mut plain));
        let mut roofed = DisplayLevels::loaded(0, [0, 2], true);
        assert!(roof_up(&mut roofed));
        assert_eq!(roofed.current, 3);
    }

    #[test]
    fn change_steps_one_level_and_stops_at_the_ends() {
        let mut levels = DisplayLevels::loaded(0, [-1, 1], false);
        levels.change(false);
        assert_eq!(levels.current, -1);
        levels.change(false);
        assert_eq!(levels.current, -1);
        levels.change(true);
        levels.change(true);
        levels.change(true);
        assert_eq!(levels.current, 1);
    }
}
