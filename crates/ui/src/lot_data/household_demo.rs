use std::{path::Path, time::Duration};

use anyhow::{ensure, Context, Result};
use oh_formats::motive_tuning::{parse_motives, MotiveTuning, KEY};
use oh_sim::{
    attendance::{AttendanceEvent, AttendanceKind, Schedule},
    clock::{CalendarEventKind, GameClock, GameSpeed},
    household::{Household, HouseholdCheckpoint},
    interactions::{EventKind, Outcome},
    locomotion::Walker,
    navigation::{Location, Navigation},
    social::{SocialAction, SocialEvent, SocialOutcome},
};
use oh_vfs::Vfs;
use oh_world::lot::LotSpec;
use serde::{Deserialize, Serialize};

use super::demo::{self, actions};

const MEMBERS: [u32; 2] = [actions::ACTOR, 2];

/// Replays two authored reciprocal requests and returns the resulting relationship events.
pub fn replay_social() -> Result<Vec<SocialEvent>> {
    let mut session = HouseholdSession::new(None)?;
    let [first, second] = MEMBERS;
    session.household.set_selected_autonomy(false)?;
    let greet = session
        .household
        .enqueue_social_selected(second, SocialAction::Greet)?;
    session.household.select(second)?;
    session.household.set_selected_autonomy(false)?;
    let disagree = session
        .household
        .enqueue_social_selected(first, SocialAction::Disagree)?;
    let mut events = Vec::new();
    for _ in 0..1_200 {
        session.tick()?;
        events.extend(session.household.scene_mut().take_social_events());
        if events.len() == 2 {
            ensure!(
                events[0].ticket == greet
                    && events[1].ticket == disagree
                    && events
                        .iter()
                        .all(|event| event.outcome == SocialOutcome::Completed),
                "unexpected social result"
            );
            return Ok(events);
        }
    }
    anyhow::bail!("social scenario timed out")
}

/// Whether local settings were available to the household at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TuningStatus {
    Authored,
    Missing,
    Invalid,
    Loaded,
}

/// Source and application statistics without resource payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuningReport {
    pub status: TuningStatus,
    pub fields_applied: usize,
    pub energy_from_install: bool,
    pub engagement_from_install: bool,
}

/// Completed authored actions for one member in one game day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemberActions {
    pub actor: u32,
    pub rests: u32,
    pub waters: u32,
    pub late_departures: u32,
    pub returns: u32,
    pub missed: u32,
    pub credit: u64,
    pub gardening_points: u8,
    pub gardening_level: u8,
}

/// Activity recorded between two consecutive day boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DaySummary {
    pub day: u64,
    pub members: [MemberActions; 2],
}

/// The two-member authored household and a navigation graph for its lot.
pub struct HouseholdSession {
    pub household: Household,
    pub tuning: TuningReport,
    nav: Navigation,
    lot: LotSpec,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HouseholdSave {
    lot: LotSpec,
    household: HouseholdCheckpoint,
    tuning: TuningReport,
}

impl HouseholdSession {
    /// Returns the authored lot used by this new or restored household.
    pub fn lot(&self) -> &LotSpec {
        &self.lot
    }

    /// Provides the current home navmesh for a trip that starts or ends on the lot.
    pub fn navigation(&self) -> &Navigation {
        &self.nav
    }

    /// Creates the household once from a winning VFS resource, or authored defaults.
    pub fn new(vfs: Option<&Vfs>) -> Result<Self> {
        Self::new_at(vfs, 0)
    }

    /// Starts the authored household at a chosen calendar minute.
    pub fn new_at(vfs: Option<&Vfs>, minute: u64) -> Result<Self> {
        Self::build(demo::courtyard(), vfs, minute)
    }

    fn build(lot: LotSpec, vfs: Option<&Vfs>, minute: u64) -> Result<Self> {
        let nav = demo::courtyard_navigation(&lot)?;
        let mut scene = actions::scene(&lot, &nav)?;
        scene.add_actor(
            2,
            Walker::courtyard(&nav, Location::new(1, [13., 15.]))?,
            35,
        )?;
        let (status, energy, engagement) = load_initial(vfs);
        for actor in MEMBERS {
            let mut profile = actions::needs_profile()?;
            profile.override_initial(energy, engagement)?;
            scene.configure_needs(actor, profile, true)?;
            scene.configure_gardening(actor, actions::WATER.0)?;
        }
        scene.set_calendar(GameClock::new(minute))?;
        for (actor, kind, start, end, credit, x) in [
            (
                actions::ACTOR,
                AttendanceKind::Work,
                9 * 60,
                17 * 60,
                80,
                12.,
            ),
            (2, AttendanceKind::School, 8 * 60, 15 * 60, 10, 13.),
        ] {
            scene.configure_attendance(
                &nav,
                actor,
                Schedule::weekdays(kind, start, start + 30, end, credit)?,
                Location::new(1, [x, 15.]),
            )?;
        }
        Ok(Self {
            household: Household::new(1, MEMBERS, actions::ACTOR, scene)?,
            tuning: TuningReport {
                status,
                energy_from_install: energy.is_some(),
                engagement_from_install: engagement.is_some(),
                fields_applied: 2
                    * (usize::from(energy.is_some()) + usize::from(engagement.is_some())),
            },
            nav,
            lot,
        })
    }

    /// Advances exactly one simulation tick using the authored script evaluator.
    pub fn tick(&mut self) -> Result<()> {
        self.household
            .scene_mut()
            .tick(&self.nav, oh_script::evaluate)
    }

    /// Advances the household by elapsed presentation time using the scene's fixed step.
    pub fn advance(&mut self, elapsed: Duration) -> Result<()> {
        self.household
            .scene_mut()
            .advance(&self.nav, elapsed, oh_script::evaluate)
    }

    /// Writes the current authoritative household and lot to a save slot.
    pub fn save(&self, path: &Path) -> Result<()> {
        Ok(oh_save::write(
            path,
            &HouseholdSave {
                lot: self.lot.clone(),
                household: self.household.checkpoint(),
                tuning: self.tuning,
            },
        )?)
    }

    /// Rebuilds and validates a saved household before returning it to the application.
    pub fn load(path: &Path) -> Result<Self> {
        let HouseholdSave {
            lot,
            household,
            tuning,
        } = oh_save::read(path)?;
        ensure!(
            tuning.fields_applied
                == 2 * (usize::from(tuning.energy_from_install)
                    + usize::from(tuning.engagement_from_install))
                && (tuning.status == TuningStatus::Loaded || tuning.fields_applied == 0),
            "invalid tuning source checkpoint"
        );
        let mut session = Self::build(lot, None, 0)?;
        session.household = session
            .household
            .restore_checkpoint(&session.nav, household)?;
        session.tuning = tuning;
        Ok(session)
    }

    /// Runs up to the requested number of day boundaries without wall-clock waits.
    pub fn run_days(&mut self, days: u8) -> Result<Vec<DaySummary>> {
        self.household
            .scene_mut()
            .calendar_mut()
            .context("missing household calendar")?
            .set_speed(GameSpeed::Fast);
        let empty_counts = || {
            MEMBERS.map(|actor| MemberActions {
                actor,
                ..MemberActions::default()
            })
        };
        let mut summary = Vec::with_capacity(days.into());
        let mut members = empty_counts();
        while summary.len() < usize::from(days) {
            self.tick()?;
            let scene = self.household.scene_mut();
            for event in scene.take_events() {
                if event.kind != EventKind::Finished(Outcome::Completed) {
                    continue;
                }
                if let Some(member) = members
                    .iter_mut()
                    .find(|member| member.actor == event.actor)
                {
                    match event.action {
                        action if action == actions::REST.0 => member.rests += 1,
                        action if action == actions::WATER.0 => member.waters += 1,
                        _ => {}
                    }
                }
            }
            scene.take_need_events();
            scene.take_audio_events().for_each(drop);
            scene.take_skill_events();
            for record in scene.take_attendance_events() {
                if let Some(member) = members
                    .iter_mut()
                    .find(|member| member.actor == record.actor)
                {
                    match record.event {
                        AttendanceEvent::Departed { late } => {
                            member.late_departures += u32::from(late)
                        }
                        AttendanceEvent::Returned { credit } => {
                            member.returns += 1;
                            member.credit += u64::from(credit);
                        }
                        AttendanceEvent::Missed => member.missed += 1,
                    }
                }
            }
            let clock = scene.calendar_mut().context("missing household calendar")?;
            let mut ended_day = None;
            for event in clock.take_events() {
                if event.kind == CalendarEventKind::DayStarted {
                    ended_day = Some(event.minute / oh_sim::clock::MINUTES_PER_DAY - 1);
                }
            }
            if let Some(day) = ended_day {
                for member in &mut members {
                    let progress = scene
                        .gardening(member.actor)
                        .context("missing gardening skill")?;
                    member.gardening_points = progress.points;
                    member.gardening_level = progress.level;
                }
                summary.push(DaySummary {
                    day,
                    members: std::mem::replace(&mut members, empty_counts()),
                });
            }
        }
        Ok(summary)
    }
}

fn load_initial(vfs: Option<&Vfs>) -> (TuningStatus, Option<u8>, Option<u8>) {
    let Some(vfs) = vfs else {
        return (TuningStatus::Authored, None, None);
    };
    let Some(entry) = vfs.get(&KEY) else {
        return (TuningStatus::Missing, None, None);
    };
    let Ok(bytes) = vfs.read(&entry) else {
        return (TuningStatus::Invalid, None, None);
    };
    let Ok(motives) = parse_motives(&bytes) else {
        return (TuningStatus::Invalid, None, None);
    };
    (
        TuningStatus::Loaded,
        motives.energy.and_then(initial_points),
        motives.engagement.and_then(initial_points),
    )
}

fn initial_points(motive: MotiveTuning) -> Option<u8> {
    let [low, high] = [motive.initial_min?, motive.initial_max?];
    if !(-100.0..=100.0).contains(&low) || !(-100.0..=100.0).contains(&high) || low > high {
        return None;
    }
    // Map the midpoint of the imported range onto the authored 0–100 scale.
    Some(((low + high + 200.) / 4.).round() as u8)
}
