use anyhow::{ensure, Context, Result};

use crate::{
    attendance::{
        Attendance, AttendanceEvent, AttendanceKind, AttendanceSummary, Presence, Schedule,
    },
    locomotion::Walker,
    navigation::{Location, Navigation},
};

use super::{Actor, InteractionScene};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Commitment {
    pub(super) state: Attendance,
    pub(super) return_at: Location,
}

/// An actor's obligation, current presence and most recent attendance totals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttendanceSnapshot {
    pub kind: AttendanceKind,
    pub presence: Presence,
    pub next_minute: Option<u64>,
    pub summary: AttendanceSummary,
}

/// A departure, missed obligation or return observed by the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttendanceRecord {
    pub minute: u64,
    pub actor: u32,
    pub event: AttendanceEvent,
}

impl InteractionScene {
    /// Assigns one weekday obligation and validates its return point on the lot.
    pub fn configure_attendance(
        &mut self,
        nav: &Navigation,
        id: u32,
        schedule: Schedule,
        return_at: Location,
    ) -> Result<()> {
        let minute = self
            .calendar()
            .context("attendance requires a calendar")?
            .minute();
        let actor = self.actors.get_mut(&id).context("unknown actor")?;
        ensure!(actor.commitment.is_none(), "actor already has a schedule");
        nav.route(return_at, &[return_at])
            .context("invalid attendance return point")?;
        actor.commitment = Some(Commitment {
            state: Attendance::new(schedule, minute),
            return_at,
        });
        Ok(())
    }

    /// Returns an authored obligation and the next calendar event for its participant.
    pub fn attendance(&self, id: u32) -> Option<AttendanceSnapshot> {
        let state = &self.actors.get(&id)?.commitment.as_ref()?.state;
        Some(AttendanceSnapshot {
            kind: state.kind(),
            presence: state.presence(),
            next_minute: state.next_minute(),
            summary: state.summary(),
        })
    }

    /// Takes attendance notifications in calendar and actor order.
    pub fn take_attendance_events(&mut self) -> Vec<AttendanceRecord> {
        std::mem::take(&mut self.attendance_events)
    }

    pub(super) fn advance_attendance(&mut self, nav: &Navigation, minute: u64) -> Result<()> {
        for (&id, actor) in &mut self.actors {
            let Some(visit) = actor.commitment.as_mut() else {
                continue;
            };
            let ready = actor.active.is_none()
                && actor.pending.is_empty()
                && !actor.walker.needs_ticks()
                && !self.world.social.listeners.contains_key(&id);
            if let Some(event) = visit.state.observe_minute(minute, ready)? {
                if matches!(event, AttendanceEvent::Returned { .. }) {
                    // Keep the last supported position if the return point was subsequently blocked.
                    if let Ok(walker) = Walker::courtyard(nav, visit.return_at) {
                        actor.walker = walker;
                    }
                }
                self.attendance_events.push(AttendanceRecord {
                    minute,
                    actor: id,
                    event,
                });
            }
        }
        Ok(())
    }
}

impl Actor {
    pub(super) fn presence(&self) -> Presence {
        self.commitment
            .as_ref()
            .map_or(Presence::Home, |visit| visit.state.presence())
    }

    pub(super) fn away(&self) -> bool {
        self.presence() == Presence::Away
    }
}
