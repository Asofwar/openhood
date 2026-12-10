use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::{ensure, Context, Result};

use crate::locomotion::TICKS_PER_SECOND;

/// Number of game minutes in a day, with day zero beginning at minute zero.
pub const MINUTES_PER_DAY: u64 = 24 * 60;

/// Calendar speed relative to one game minute per second at 60 fixed ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GameSpeed {
    Paused,
    #[default]
    Normal,
    Fast,
}

impl GameSpeed {
    fn units_per_tick(self) -> u64 {
        match self {
            Self::Paused => 0,
            Self::Normal => 1,
            Self::Fast => 4,
        }
    }
}

/// Notification raised when a fixed step crosses a calendar minute boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarEvent {
    pub tick: u64,
    pub minute: u64,
    pub kind: CalendarEventKind,
}

/// Midnight precedes the minute notification, then scheduled entries are sorted by ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarEventKind {
    DayStarted,
    MinuteStarted,
    Scheduled(u32),
}

/// Calendar advanced by the interaction scene's fixed ticks, with one-shot schedule entries.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameClock {
    minute: u64,
    units: u64,
    speed: GameSpeed,
    scheduled: BTreeMap<u64, BTreeSet<u32>>,
    #[serde(skip)]
    events: Vec<CalendarEvent>,
}

impl GameClock {
    pub(crate) fn valid_checkpoint(&self) -> bool {
        self.units < TICKS_PER_SECOND
            && self
                .scheduled
                .iter()
                .all(|(&minute, ids)| minute > self.minute && !ids.is_empty())
    }

    /// Starts at an absolute minute. The starting instant does not emit a boundary event.
    pub fn new(minute: u64) -> Self {
        Self {
            minute,
            units: 0,
            speed: GameSpeed::Normal,
            scheduled: BTreeMap::new(),
            events: Vec::new(),
        }
    }

    /// Returns the current absolute game minute.
    pub fn minute(&self) -> u64 {
        self.minute
    }

    /// Returns game time elapsed since a whole calendar minute, including partial minutes.
    pub fn elapsed_since_minute(&self, minute: u64) -> Option<Duration> {
        let seconds = self.minute.checked_sub(minute)?.checked_mul(60)?;
        let partial = Duration::from_nanos(self.units * 60_000_000_000 / TICKS_PER_SECOND);
        Duration::from_secs(seconds).checked_add(partial)
    }

    /// Returns the current speed or pause state.
    pub fn speed(&self) -> GameSpeed {
        self.speed
    }

    /// Changes the speed for subsequent ticks, preserving partial progress into the minute.
    pub fn set_speed(&mut self, speed: GameSpeed) {
        self.speed = speed;
    }

    /// Schedules one future notification. A `(minute, id)` pair must be unique.
    pub fn schedule(&mut self, minute: u64, id: u32) -> Result<()> {
        ensure!(minute > self.minute, "calendar entry must be in the future");
        ensure!(
            self.scheduled.entry(minute).or_default().insert(id),
            "duplicate calendar entry {id} at minute {minute}"
        );
        Ok(())
    }

    /// Drains pending notifications in chronological order.
    pub fn take_events(&mut self) -> impl Iterator<Item = CalendarEvent> + '_ {
        self.events.drain(..)
    }

    pub(crate) fn tick(&mut self, tick: u64) -> Result<()> {
        let units = self.units + self.speed.units_per_tick();
        if units < TICKS_PER_SECOND {
            self.units = units;
            return Ok(());
        }

        let minute = self.minute.checked_add(1).context("calendar exhausted")?;
        self.minute = minute;
        self.units = units - TICKS_PER_SECOND;
        let mut push = |kind| self.events.push(CalendarEvent { tick, minute, kind });
        if minute % MINUTES_PER_DAY == 0 {
            push(CalendarEventKind::DayStarted);
        }
        push(CalendarEventKind::MinuteStarted);
        if let Some(ids) = self.scheduled.remove(&minute) {
            for id in ids {
                push(CalendarEventKind::Scheduled(id));
            }
        }
        Ok(())
    }
}
