use anyhow::{ensure, Result};

use crate::clock::MINUTES_PER_DAY;

/// The obligation that takes the member off the lot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttendanceKind {
    Work,
    School,
}

/// One weekday time window, in minutes from midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Schedule {
    kind: AttendanceKind,
    start: u64,
    deadline: u64,
    end: u64,
    credit: u32,
}

impl Schedule {
    /// Schedules Monday through Friday with a deadline exclusive to departures.
    pub fn weekdays(
        kind: AttendanceKind,
        start: u64,
        deadline: u64,
        end: u64,
        credit: u32,
    ) -> Result<Self> {
        ensure!(
            start < deadline && deadline < end && end < MINUTES_PER_DAY && credit > 0,
            "invalid attendance window"
        );
        Ok(Self {
            kind,
            start,
            deadline,
            end,
            credit,
        })
    }
}

/// Whether the member can take actions on the lot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Presence {
    Home,
    Waiting,
    Away,
}

/// An attendance transition at an observed calendar minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttendanceEvent {
    Departed { late: bool },
    Missed,
    Returned { credit: u32 },
}

/// Counts of visits finished, visits finished after a late start and visits missed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttendanceSummary {
    pub attended: u64,
    pub late: u64,
    pub missed: u64,
    pub credit: u64,
}

/// Progress for one member's work or school schedule.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attendance {
    schedule: Schedule,
    minute: u64,
    presence: Presence,
    late: bool,
    summary: AttendanceSummary,
}

impl Attendance {
    pub(crate) fn validate_checkpoint(&self, minute: u64) -> Result<()> {
        let s = self.schedule;
        Schedule::weekdays(s.kind, s.start, s.deadline, s.end, s.credit)?;
        let time = minute % MINUTES_PER_DAY;
        let expected = match self.presence {
            Presence::Home => true,
            Presence::Waiting => (s.start..s.deadline).contains(&time),
            Presence::Away => (s.start..s.end).contains(&time),
        };
        ensure!(
            self.minute == minute
                && expected
                && self.summary.late <= self.summary.attended
                && self.summary.attended.saturating_add(self.summary.missed)
                    <= minute / MINUTES_PER_DAY + 1,
            "invalid attendance checkpoint"
        );
        Ok(())
    }

    /// Initializes a member on the lot at the current calendar minute.
    pub fn new(schedule: Schedule, minute: u64) -> Self {
        let waiting = minute / MINUTES_PER_DAY % 7 < 5
            && (schedule.start..schedule.deadline).contains(&(minute % MINUTES_PER_DAY));
        Self {
            schedule,
            minute,
            presence: if waiting {
                Presence::Waiting
            } else {
                Presence::Home
            },
            late: false,
            summary: AttendanceSummary::default(),
        }
    }

    /// Returns the member's scheduled obligation.
    pub fn kind(&self) -> AttendanceKind {
        self.schedule.kind
    }

    /// Returns the member's current presence on the lot.
    pub fn presence(&self) -> Presence {
        self.presence
    }

    /// Returns the accumulated results for this member.
    pub fn summary(&self) -> AttendanceSummary {
        self.summary
    }

    /// Returns the next scheduled start, departure deadline or return.
    pub fn next_minute(&self) -> Option<u64> {
        let day = self.minute / MINUTES_PER_DAY;
        let midnight = day * MINUTES_PER_DAY;
        match self.presence {
            Presence::Away => midnight.checked_add(self.schedule.end),
            Presence::Waiting => midnight.checked_add(self.schedule.deadline),
            Presence::Home => (day..=day + 3).filter(|day| day % 7 < 5).find_map(|day| {
                let start = day
                    .checked_mul(MINUTES_PER_DAY)?
                    .checked_add(self.schedule.start)?;
                (start > self.minute).then_some(start)
            }),
        }
    }

    /// Observes one calendar boundary. Duplicate or earlier notifications are ignored.
    pub fn observe_minute(&mut self, minute: u64, ready: bool) -> Result<Option<AttendanceEvent>> {
        if minute <= self.minute {
            return Ok(None);
        }
        ensure!(
            minute - self.minute == 1,
            "attendance observation skipped a minute"
        );
        self.minute = minute;
        let time = minute % MINUTES_PER_DAY;
        if minute / MINUTES_PER_DAY % 7 >= 5 {
            return Ok(None);
        }
        let event = match self.presence {
            Presence::Away if time == self.schedule.end => {
                self.presence = Presence::Home;
                self.summary.attended += 1;
                self.summary.late += u64::from(self.late);
                let credit = if self.late {
                    (u64::from(self.schedule.credit) * 3 / 4) as u32
                } else {
                    self.schedule.credit
                };
                self.summary.credit = self.summary.credit.saturating_add(u64::from(credit));
                Some(AttendanceEvent::Returned { credit })
            }
            Presence::Home | Presence::Waiting
                if (self.schedule.start..self.schedule.deadline).contains(&time) =>
            {
                if ready {
                    self.presence = Presence::Away;
                    self.late = time > self.schedule.start;
                    Some(AttendanceEvent::Departed { late: self.late })
                } else {
                    self.presence = Presence::Waiting;
                    None
                }
            }
            Presence::Waiting if time == self.schedule.deadline => {
                self.presence = Presence::Home;
                self.summary.missed += 1;
                Some(AttendanceEvent::Missed)
            }
            _ => None,
        };
        Ok(event)
    }
}
