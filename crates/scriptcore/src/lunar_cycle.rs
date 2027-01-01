//! The lunar cycle of the world: a phase per day of a cycle of 2 to 10
//! days, advanced once a game day two hours after sunrise, with script
//! natives that change the cycle or pin a phase. Phase 0 is the full moon
//! and 4 the new moon.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::sync::Mutex;

/// Product bit of the pack that adds the lunar cycle; without it every
/// phase query answers 0.
pub(crate) const PRODUCT_BIT: u32 = 0x4000;

/// Phases by cycle day for cycle modes 0 to 4, stored row after row so that
/// a day past the end of its row reads into the next one, as a cycle that
/// was shortened mid-cycle does until the next day change.
const PHASES: [i32; 30] = [
    4, 0, // 2 days
    4, 2, 0, 6, // 4 days
    4, 1, 3, 0, 5, 7, // 6 days
    4, 1, 2, 3, 0, 5, 6, 7, // 8 days
    4, 1, 2, 2, 3, 0, 5, 6, 6, 7, // 10 days
];
const ROWS: [(usize, u32); 5] = [(0, 2), (2, 4), (6, 6), (12, 8), (20, 10)];

/// Cycle mode of a new world (six days).
const DEFAULT_MODE: i32 = 2;
/// Hours after sunrise at which the cycle day advances.
const DAY_CHANGE_AFTER_SUNRISE: f32 = 2.;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Moon {
    mode: i32,
    /// A mode that takes over at the next day change, restarting the cycle.
    pending_mode: Option<i32>,
    day: u32,
    pinned_phase: i32,
    pinned: bool,
    /// `pinned` takes this value at the next day change.
    pin_next_day: bool,
    last_hours: f32,
}

impl Default for Moon {
    fn default() -> Self {
        Self {
            mode: DEFAULT_MODE,
            pending_mode: None,
            day: 0,
            pinned_phase: 0,
            pinned: false,
            pin_next_day: false,
            last_hours: 0.,
        }
    }
}

fn row(mode: i32) -> Option<(usize, u32)> {
    usize::try_from(mode)
        .ok()
        .and_then(|mode| ROWS.get(mode).copied())
}

impl Moon {
    /// Restart the day count of a world that was just loaded.
    pub(crate) fn load_day(&mut self, day: u32) {
        self.day = day;
        self.last_hours = 0.;
    }

    /// `World_ForceMoonCycleImpl`: switch the cycle now, keeping the day.
    pub(crate) fn force_cycle(&mut self, mode: i32) {
        self.mode = mode;
    }

    /// `World_SetMoonCycleImpl`: switch the cycle at the next day change;
    /// a pinned phase lapses then.
    pub(crate) fn set_cycle(&mut self, mode: i32) {
        self.pending_mode = Some(mode);
        self.pin_next_day = false;
    }

    /// `World_GetMoonCycleImpl`.
    pub(crate) fn cycle(&self) -> i32 {
        self.mode
    }

    /// `World_ForceMoonPhaseImpl`: pin a phase now.
    pub(crate) fn force_phase(&mut self, phase: i32) {
        self.pinned_phase = phase;
        self.pinned = true;
    }

    /// `World_SetMoonPhaseImpl`: pin a phase from the next day change and
    /// drop a pending cycle.
    pub(crate) fn set_phase(&mut self, phase: i32) {
        self.pinned_phase = phase;
        self.pin_next_day = true;
        self.pending_mode = None;
    }

    /// `World_GetMoonPhaseImpl`, also read by the `isfullmoon` input.
    pub(crate) fn phase(&self, installed: bool) -> i32 {
        if !installed || self.mode < 0 {
            return 0;
        }
        if self.pinned {
            return self.pinned_phase;
        }
        row(self.mode)
            .and_then(|(start, _)| PHASES.get(start + self.day as usize))
            .copied()
            .unwrap_or(0)
    }

    /// `World_GetNumDaysUntilFullMoonImpl`: days until phase 0 in the
    /// pending cycle (else the current one) counted from the current day;
    /// with a pinned phase 0 when it is full and -1 otherwise.
    pub(crate) fn days_until_full(&self) -> i32 {
        let mode = self.pending_mode.unwrap_or(self.mode);
        let Some((start, length)) = row(mode) else {
            return 0;
        };
        if self.pinned {
            return if self.pinned_phase == 0 { 0 } else { -1 };
        }
        let phase = |day: u32| PHASES.get(start + day as usize).copied().unwrap_or(0);
        let (mut day, mut days) = (self.day, 0);
        while phase(day) != 0 && days < length {
            day = (day + 1) % length;
            days += 1;
        }
        days as i32
    }

    /// One sky update at `hours` into the day: the cycle day advances when
    /// the clock passes two hours after `sunrise`.
    pub(crate) fn advance(&mut self, hours: f32, sunrise: f32) {
        let change = sunrise + DAY_CHANGE_AFTER_SUNRISE;
        let last = std::mem::replace(&mut self.last_hours, hours);
        if last == 0. || last >= change || hours < change {
            return;
        }
        if let Some(mode) = self.pending_mode.take() {
            self.mode = mode;
            self.day = 0;
        }
        self.pinned = self.pin_next_day;
        if let Some((_, length)) = row(self.mode) {
            self.day = (self.day + 1) % length;
        }
    }
}

static MOON: Mutex<Option<Moon>> = Mutex::new(None);

/// Run `f` on the world's lunar cycle.
pub(crate) fn with<R>(f: impl FnOnce(&mut Moon) -> R) -> R {
    let mut moon = MOON.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(moon.get_or_insert_with(Moon::default))
}

/// Whether the pack with the lunar cycle is installed.
#[cfg(native_stubs)]
pub(crate) fn installed() -> bool {
    crate::resources::installed_product_flags() & PRODUCT_BIT != 0
}

#[cfg(native_stubs)]
pub(crate) fn force_cycle(mode: i32) {
    with(|moon| moon.force_cycle(mode));
}

#[cfg(native_stubs)]
pub(crate) fn set_cycle(mode: i32) {
    with(|moon| moon.set_cycle(mode));
}

#[cfg(native_stubs)]
pub(crate) fn cycle() -> i32 {
    with(|moon| moon.cycle())
}

#[cfg(native_stubs)]
pub(crate) fn force_phase(phase: i32) {
    with(|moon| moon.force_phase(phase));
}

#[cfg(native_stubs)]
pub(crate) fn set_phase(phase: i32) {
    with(|moon| moon.set_phase(phase));
}

#[cfg(native_stubs)]
pub(crate) fn phase() -> i32 {
    let installed = installed();
    with(|moon| moon.phase(installed))
}

/// The phase in the sky, none without the pack.
#[cfg(native_stubs)]
pub(crate) fn shown() -> Option<i32> {
    installed().then(phase)
}

#[cfg(native_stubs)]
pub(crate) fn days_until_full() -> i32 {
    with(|moon| moon.days_until_full())
}

/// The saved world state resource that keeps the cycle day.
#[cfg(native_stubs)]
pub(crate) const WORLD_STATE_KEY: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: 0xA237_7025,
    group: 1,
    instance: 1,
};

/// The world state record of this moment: the cycle day and the world's mode.
#[cfg(native_stubs)]
pub(crate) fn state_record() -> Vec<u8> {
    let mode = crate::weather::with(|settings| settings.world_mode());
    record(with(|moon| moon.day), mode)
}

/// `mode` is 0 when a script has named the invalid one.
#[cfg(any(native_stubs, test))]
fn record(day: u32, mode: u32) -> Vec<u8> {
    let mode = if mode == 0 {
        crate::weather::ORDINARY_WORLD
    } else {
        mode
    };
    [4, day, mode].map(u32::to_le_bytes).concat()
}

/// The cycle day stored in the world state resource: a little-endian
/// version word, then from version 3 the day. Older or short records have
/// no day.
pub(crate) fn saved_day(bytes: &[u8]) -> Option<u32> {
    let version = u32::from_le_bytes(*bytes.first_chunk()?);
    if version < 3 {
        return None;
    }
    Some(u32::from_le_bytes(*bytes.get(4..)?.first_chunk()?))
}

/// The world mode of an Into the Future world in the world state resource:
/// from version 4 the word after the cycle day.
pub(crate) fn saved_world_mode(bytes: &[u8]) -> Option<u32> {
    let version = u32::from_le_bytes(*bytes.first_chunk()?);
    if version < 4 {
        return None;
    }
    Some(u32::from_le_bytes(*bytes.get(8..)?.first_chunk()?))
}

/// The mode a world starts in. A world without a saved mode is an ordinary
/// one, and so is one that saved the invalid mode 0.
pub(crate) fn starting_world_mode(state: Option<&[u8]>) -> u32 {
    state
        .and_then(saved_world_mode)
        .filter(|&mode| mode != 0)
        .unwrap_or(crate::weather::ORDINARY_WORLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passing_days(moon: &mut Moon, days: u32) {
        for _ in 0..days {
            moon.advance(7.9, 6.);
            moon.advance(8.1, 6.);
        }
    }

    #[test]
    fn a_new_world_reaches_the_full_moon_on_its_fourth_cycle_day() {
        let mut moon = Moon::default();
        assert_eq!(moon.phase(true), 4);
        assert_eq!(moon.days_until_full(), 3);
        passing_days(&mut moon, 3);
        assert_eq!(moon.phase(true), 0);
        assert_eq!(moon.days_until_full(), 0);
        passing_days(&mut moon, 3);
        assert_eq!(moon.phase(true), 4);
    }

    #[test]
    fn without_the_pack_every_phase_is_full() {
        let moon = Moon::default();
        assert_eq!(moon.phase(false), 0);
    }

    #[test]
    fn the_day_changes_once_when_the_clock_passes_two_hours_after_sunrise() {
        let mut moon = Moon::default();
        // The first update has no previous time and never changes the day.
        moon.advance(9., 6.);
        assert_eq!(moon.day, 0);
        moon.advance(9.5, 6.);
        assert_eq!(moon.day, 0);
        moon.advance(7., 6.);
        moon.advance(8., 6.);
        assert_eq!(moon.day, 1);
        moon.advance(8.5, 6.);
        assert_eq!(moon.day, 1);
    }

    #[test]
    fn a_set_cycle_starts_at_its_second_day_after_the_change() {
        let mut moon = Moon::default();
        moon.set_cycle(0);
        assert_eq!(moon.cycle(), 2);
        passing_days(&mut moon, 1);
        assert_eq!((moon.cycle(), moon.day), (0, 1));
        assert_eq!(moon.phase(true), 0);
    }

    #[test]
    fn pinned_phases_hold_until_a_new_cycle_lets_them_lapse() {
        let mut moon = Moon::default();
        moon.force_phase(6);
        assert_eq!(moon.phase(true), 6);
        assert_eq!(moon.days_until_full(), -1);
        // Forced alone, the pin lapses at the next day change.
        passing_days(&mut moon, 1);
        assert_eq!(moon.phase(true), 1);

        moon.set_phase(0);
        assert_eq!(moon.phase(true), 1);
        passing_days(&mut moon, 2);
        assert_eq!(moon.phase(true), 0);
        assert_eq!(moon.days_until_full(), 0);
        moon.set_cycle(2);
        passing_days(&mut moon, 1);
        assert_eq!(moon.phase(true), 1);
    }

    #[test]
    fn a_shortened_cycle_reads_past_its_row_until_the_day_wraps() {
        let mut moon = Moon::default();
        passing_days(&mut moon, 3);
        moon.force_cycle(0);
        // Day 3 of the two-day row reads the four-day row's second entry.
        assert_eq!(moon.phase(true), 2);
        passing_days(&mut moon, 1);
        assert_eq!(moon.day, 0);
        assert_eq!(moon.phase(true), 4);
    }

    #[test]
    fn days_until_full_use_the_pending_cycle_from_the_current_day() {
        let mut moon = Moon::default();
        passing_days(&mut moon, 1);
        moon.set_cycle(1);
        // Four-day row from day 1: 2, 0.
        assert_eq!(moon.days_until_full(), 1);
        moon.force_cycle(-1);
        moon.pending_mode = None;
        assert_eq!(moon.days_until_full(), 0);
        assert_eq!(moon.phase(true), 0);
    }

    #[test]
    fn the_saved_world_mode_needs_version_four() {
        assert_eq!(
            saved_world_mode(&[3, 0, 0, 0, 5, 0, 0, 0, 1, 0, 0, 0]),
            None
        );
        assert_eq!(
            saved_world_mode(&[4, 0, 0, 0, 5, 0, 0, 0, 2, 0, 0, 0]),
            Some(2)
        );
        assert_eq!(saved_world_mode(&[4, 0, 0, 0, 5, 0, 0, 0]), None);
    }

    #[test]
    fn a_world_without_a_saved_mode_starts_as_an_ordinary_one() {
        assert_eq!(starting_world_mode(None), 4);
        assert_eq!(starting_world_mode(Some(&[3, 0, 0, 0, 5, 0, 0, 0])), 4);
        let state = |mode: u8| [4, 0, 0, 0, 5, 0, 0, 0, mode, 0, 0, 0];
        assert_eq!(starting_world_mode(Some(&state(0))), 4);
        assert_eq!(starting_world_mode(Some(&state(1))), 1);
    }

    #[test]
    fn a_written_state_has_the_day_and_the_mode() {
        let new = record(2, 0);
        assert_eq!(new, [4, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0]);
        assert_eq!(saved_day(&new), Some(2));
        assert_eq!(saved_world_mode(&record(3, 1)), Some(1));
    }

    #[test]
    fn the_saved_day_needs_version_three() {
        assert_eq!(saved_day(&[2, 0, 0, 0, 5, 0, 0, 0]), None);
        assert_eq!(saved_day(&[4, 0, 0, 0, 5, 0, 0, 0]), Some(5));
        assert_eq!(saved_day(&[4, 0, 0]), None);
        assert_eq!(saved_day(&[3, 0, 0, 0, 1]), None);
    }
}
