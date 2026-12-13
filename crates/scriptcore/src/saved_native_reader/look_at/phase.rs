//! A turn takes time proportional to the arc, with a separate start and
//! completion edge on the return trip.

use super::rates::Rates;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub(super) enum Event {
    Towards = 0,
    Hold = 1,
    Away = 2,
    Finished = 3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Phase {
    Dormant,
    Queued,
    Towards { start: f32, duration: f32 },
    Holding { start: f32 },
    Returning { start: Option<f32>, duration: f32 },
    Finished,
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Target {
    pub(super) object: Option<u32>,
    pub(crate) slot: u32,
    pub(crate) offset: [f32; 3],
}

pub(crate) struct Task {
    pub(super) owner: u64,
    pub(super) priority: i32,
    pub(super) joints: u32,
    pub(super) public: bool,
    pub(super) enabled: bool,
    pub(super) started: bool,
    pub(super) handler: bool,
    pub(super) phase: Phase,
    pub(super) progress: f32,
    pub(crate) target: Target,
    pub(crate) rates: Rates,
    pub(crate) pitch: f32,
    pub(crate) yaw: f32,
    pub(crate) tilt: f32,
    pub(crate) hold_limits: bool,
    pub(crate) ignore_frustum: bool,
    pub(crate) blend_frames: u32,
}

impl Task {
    pub(super) fn new(owner: u64, priority: i32, joints: u32, rates: Rates) -> Self {
        Self {
            owner,
            priority,
            joints,
            rates,
            public: true,
            enabled: false,
            started: false,
            handler: false,
            phase: Phase::Dormant,
            progress: 0.,
            target: Target::default(),
            pitch: 1.,
            yaw: 1.,
            tilt: 0.,
            hold_limits: true,
            ignore_frustum: true,
            blend_frames: 5,
        }
    }

    pub(super) fn rebase(&mut self, seconds: f32) {
        match &mut self.phase {
            Phase::Towards { start, .. }
            | Phase::Holding { start }
            | Phase::Returning {
                start: Some(start), ..
            } => *start -= seconds,
            _ => {}
        }
    }

    pub(super) fn advance(&mut self, now: f32, angle: Option<f32>) -> Option<Event> {
        match self.phase {
            Phase::Queued => {
                let Some(angle) = angle else {
                    self.phase = Phase::Finished;
                    return None;
                };
                self.started = true;
                self.phase = Phase::Towards {
                    start: now,
                    duration: angle / self.rates.towards,
                };
                self.progress = 0.;
                return Some(Event::Towards);
            }
            Phase::Towards { start, duration } => {
                self.progress = (now - start) / duration;
                if self.progress > 1. {
                    let start = start + duration;
                    self.phase = Phase::Holding { start };
                    self.progress = now - start;
                    return Some(Event::Hold);
                }
            }
            Phase::Holding { start } => self.progress = now - start,
            Phase::Returning {
                start: None,
                duration,
            } => {
                self.phase = Phase::Returning {
                    start: Some(now),
                    duration,
                };
                return Some(Event::Away);
            }
            Phase::Returning {
                start: Some(start),
                duration,
            } => {
                if self.progress >= 1. {
                    return self.stop(true, None);
                }
                self.progress = (now - start) / duration;
                if self.progress > 1. {
                    self.progress = 1.;
                }
            }
            Phase::Dormant | Phase::Finished => {}
        }
        None
    }

    pub(super) fn stop(&mut self, immediate: bool, angle: Option<f32>) -> Option<Event> {
        if self.phase == Phase::Finished {
            return None;
        }
        if immediate {
            self.phase = Phase::Finished;
            return Some(Event::Finished);
        }
        if !matches!(self.phase, Phase::Returning { .. }) {
            let Some(angle) = angle else {
                self.phase = Phase::Finished;
                return None;
            };
            let mut duration = angle / self.rates.away;
            self.progress = 0.;
            // Interrupting the initial turn resets the fraction before
            // applying it to the return arc.
            if matches!(self.phase, Phase::Towards { .. }) {
                duration *= self.progress;
            }
            self.phase = Phase::Returning {
                start: None,
                duration,
            };
        }
        None
    }
}
