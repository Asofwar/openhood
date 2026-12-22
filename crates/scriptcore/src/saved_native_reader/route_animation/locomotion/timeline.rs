//! One follower owns the phase cursor. The installed controller definitions
//! and decoded root channels are shared across followers.

use super::{
    clip_speed::{self, Delta, GaitClip, Motion},
    cycle::Track,
    fit::{fit, Fit},
    Animated, Phase, Table, Tgi, Unsupported, Variant,
};
use crate::{saved_sacs::ClipAction, sim_frame::SimSampleV1};
use std::{borrow::Cow, sync::Arc};

#[cfg(test)]
mod installed;
#[cfg(test)]
mod tests;

mod members;
mod schedule;
pub(super) use schedule::turn_time;

type Measure = fn(Tgi, bool) -> Result<Motion, Unsupported>;
type Load = fn(Tgi, bool) -> Result<GaitClip, Unsupported>;
/// An event of a clip, with the member of the group that plays it. `None`
/// stands for the follower itself.
pub(in crate::saved_native_reader) type Heard = (Option<u64>, ClipAction);

fn human(species: u32) -> bool {
    matches!(species, 0x100 | 0x10000 | 0x900 | 0xa00 | 0xb00)
}

#[derive(Clone)]
struct Program {
    table: Arc<Table>,
    profile: Animated,
    base: Variant,
    measure: Measure,
    load: Load,
}

#[derive(Clone, Copy)]
enum Style {
    Base,
    Requested,
    Transition(usize),
    Interrupt(usize),
}

impl Program {
    fn row(&self, style: Style) -> Result<Cow<'_, Variant>, Unsupported> {
        let origin = &self.profile.variant;
        // Transitions overlay the requested style. An immediate stop starts
        // with the initial style, including its emergency controller.
        let (level, parent) = match style {
            Style::Base => return Ok(Cow::Borrowed(&self.base)),
            Style::Requested => return Ok(Cow::Borrowed(origin)),
            Style::Transition(level) => (level, origin),
            Style::Interrupt(level) => (level, &self.base),
        };
        let step = self.profile.progression.get(level).ok_or(Unsupported)?;
        let p = origin.profile;
        let spec = [step.style, p.age, p.gender, p.species];
        self.table
            .selection(spec, true, Some(parent))
            .map(Cow::Owned)
    }

    fn track(
        &self,
        phase: Phase,
        row: &Variant,
        axes: [f32; 3],
    ) -> Result<Option<Track>, Unsupported> {
        let Some(&index) = row.phases.get(&phase) else {
            return Ok(None);
        };
        self.table.cycles[index].track(self.measure, self.load, axes)
    }
}

#[derive(Clone, Copy, Default)]
pub(in crate::saved_native_reader) struct Request {
    pub(in crate::saved_native_reader) remaining: f32,
    pub(in crate::saved_native_reader) initial_turn: f32,
    pub(in crate::saved_native_reader) final_turn: f32,
    pub(in crate::saved_native_reader) step: f32,
    pub(in crate::saved_native_reader) heading: f32,
    pub(in crate::saved_native_reader) stop: Option<i32>,
    /// Part of the path left out of `remaining`.
    pub(in crate::saved_native_reader) rear: f32,
    /// The scripts take over when the goal is out of reach of one step.
    pub(in crate::saved_native_reader) replans: bool,
    /// The scripts may forbid a quadruped's last turn or step.
    pub(in crate::saved_native_reader) guarded: bool,
    /// The path belongs to the end of the whole route.
    pub(in crate::saved_native_reader) last: bool,
    /// The path prescribes the final orientation.
    pub(in crate::saved_native_reader) oriented: bool,
}

/// What the scripts must hear before the last movement is chosen. The caller
/// drops the frame, passes the reply to the kept timeline and repeats it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::saved_native_reader) enum Ask {
    /// The body is too far from the goal for one step.
    OffPath,
    /// May the Sim turn to the final orientation?
    Turn,
    /// May the Sim step to the goal the way it stands now?
    Step,
}

/// How the final alignment was reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Arrival,
    /// The whole path was shorter than the shortest movement.
    Short,
    /// Only the part up to the rear offset was. The original first tries
    /// another alignment here, which is not modelled.
    ShortOfRear,
}

#[derive(Clone)]
struct Playing {
    phase: Phase,
    track: Arc<Track>,
    group: members::Tracks,
    clock: f32,
    sent: usize,
    rate: f32,
    gain: f32,
}

pub(in crate::saved_native_reader) struct Trace {
    pub(in crate::saved_native_reader) phase: String,
    pub(in crate::saved_native_reader) clock: f32,
    pub(in crate::saved_native_reader) duration: f32,
    pub(in crate::saved_native_reader) mirror: bool,
    pub(in crate::saved_native_reader) constituents: Vec<bool>,
    pub(in crate::saved_native_reader) rate: f32,
    pub(in crate::saved_native_reader) gain: f32,
}

pub(in crate::saved_native_reader) struct Frame {
    phase: Phase,
    delta: Delta,
    gain: f32,
    pub(in crate::saved_native_reader) samples: Vec<SimSampleV1>,
}

impl Frame {
    pub(in crate::saved_native_reader) fn path_distance(&self) -> Option<f32> {
        if matches!(self.phase, Phase::Step | Phase::Turn) {
            return None;
        }
        let [x, y, z] = self.delta.position;
        Some(((z * z + y * y) + x * x).sqrt() * self.gain)
    }

    pub(in crate::saved_native_reader) fn local(&self) -> ([f32; 3], [f32; 4]) {
        (self.delta.position, self.delta.rotation)
    }
}

impl Playing {
    fn ended(&self) -> bool {
        self.clock >= self.track.duration()
    }

    fn advance(&mut self, seconds: f32, heard: &mut Vec<Heard>) -> Result<Frame, Unsupported> {
        if !seconds.is_finite() || seconds < 0. {
            return Err(Unsupported);
        }
        let end = (self.clock + seconds * self.rate).min(self.track.duration());
        let mut samples = Vec::new();
        let delta = self.track.frame(self.clock, end, &mut samples)?;
        self.group
            .sample(self.clock, end, self.track.duration(), heard)?;
        self.clock = end;
        let events = self.track.events(&mut self.sent, end);
        heard.extend(events.map(|event| (None, event)));
        Ok(Frame {
            phase: self.phase,
            delta,
            gain: self.gain,
            samples,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Begin,
    Start,
    Walking,
    Slowing,
    Align,
    Step,
    Done,
}

#[derive(Clone)]
pub(in crate::saved_native_reader) struct Timeline {
    program: Arc<Program>,
    pending: Option<Arc<Program>>,
    members: Vec<(u64, Arc<Program>)>,
    stage: Stage,
    current: usize,
    target: usize,
    fit: Fit,
    played: u32,
    active: Option<Playing>,
    refit: bool,
    stopping: Option<i32>,
    entry: Entry,
    question: Option<Ask>,
    replies: [Option<bool>; 3],
    refused: bool,
    /// Nothing has been played since the Sim set out.
    fresh: bool,
    /// The rest of the path when a stop last fell short of the goal. `None`
    /// after a report that such passes bring the Sim no closer.
    shortfall: Option<f32>,
    /// A start or a loop has been launched on this route. A short route has
    /// only a turn and a step.
    launched: bool,
    /// What the clips have sent since the caller last asked. A dropped or
    /// repeated step takes its events with it.
    heard: Vec<Heard>,
}

impl Timeline {
    pub(in super::super) fn new(profile: Animated) -> Result<Self, Unsupported> {
        Self::build(
            Arc::clone(super::table()?),
            profile,
            clip_speed::motion,
            clip_speed::gait,
        )
    }

    fn build(
        table: Arc<Table>,
        profile: Animated,
        measure: Measure,
        load: Load,
    ) -> Result<Self, Unsupported> {
        let origin = &profile.variant;
        let p = origin.profile;
        let base = match profile.progression.first() {
            Some(step) => table.selection([step.style, p.age, p.gender, p.species], true, None)?,
            None => origin.clone(),
        };
        let target = profile.target;
        let program = Arc::new(Program {
            table,
            profile,
            base,
            measure,
            load,
        });
        Ok(Self {
            program,
            pending: None,
            members: Vec::new(),
            stage: Stage::Begin,
            current: 0,
            target,
            fit: Fit {
                cycles: 0,
                scale: 1.,
            },
            played: 0,
            active: None,
            refit: false,
            stopping: None,
            entry: Entry::Arrival,
            question: None,
            replies: [None; 3],
            refused: false,
            fresh: true,
            shortfall: Some(f32::INFINITY),
            launched: false,
            heard: Vec::new(),
        })
    }

    /// Keep the current clip and its phase listener together. The next
    /// scheduling boundary can select new transitions without restarting.
    pub(in crate::saved_native_reader) fn retarget(&mut self, next: Self) {
        self.members = next.members;
        if let Some(active) = &mut self.active {
            active.group.retain(&self.members);
        }
        self.pending = Some(next.program);
        if self.active.is_none() {
            self.apply_pending();
        }
    }

    fn apply_pending(&mut self) {
        let Some(next) = self.pending.take() else {
            return;
        };
        let previous = &self.program.profile;
        let style = previous
            .progression
            .get(self.current)
            .map_or(previous.variant.style, |step| step.style);
        self.current = next
            .profile
            .progression
            .iter()
            .position(|item| item.style == style)
            .unwrap_or(0);
        self.target = if self.stopping.is_none() {
            next.profile.target
        } else {
            0
        };
        self.program = next;
        self.restore();
    }

    pub(in crate::saved_native_reader) fn trace(&self) -> Option<Trace> {
        let active = self.active.as_ref()?;
        let mut constituents = Vec::new();
        active.track.mirrors(&mut constituents);
        Some(Trace {
            phase: format!("{:?}", active.phase),
            clock: active.clock,
            duration: active.track.duration(),
            mirror: constituents.contains(&true),
            constituents,
            rate: active.rate,
            gain: active.gain,
        })
    }

    pub(in crate::saved_native_reader) fn backwards(&self) -> bool {
        self.program.profile.backwards
    }

    pub(in crate::saved_native_reader) fn limited_turn(&self) -> bool {
        human(self.program.profile.variant.profile.species)
    }

    pub(in crate::saved_native_reader) fn playing(&self) -> bool {
        self.active.as_ref().is_some_and(|active| !active.ended())
    }

    pub(in crate::saved_native_reader) fn question(&self) -> Option<Ask> {
        self.question
    }

    pub(in crate::saved_native_reader) fn reply(&mut self, ask: Ask, allowed: bool) {
        self.replies[ask as usize] = Some(allowed);
    }

    /// The scripts forbade the last movement, so the Sim stays where it is.
    pub(in crate::saved_native_reader) fn refused(&self) -> bool {
        self.refused
    }

    /// Use up the reply, or leave the question for the caller.
    fn consult(&mut self, ask: Ask) -> Option<bool> {
        let reply = self.replies[ask as usize].take();
        if reply.is_none() {
            self.question = Some(ask);
        }
        reply
    }

    /// Another clip takes the track before this one has ended.
    fn cut(&mut self) {
        if let Some(active) = self.active.take() {
            active.group.cut(&mut self.heard);
            let events = active.track.cut(active.sent);
            self.heard.extend(events.map(|event| (None, event)));
        }
    }

    pub(in crate::saved_native_reader) fn interrupted(&mut self) {
        self.cut();
        self.apply_pending();
        self.restore();
    }

    pub(in crate::saved_native_reader) fn restore(&mut self) {
        if matches!(self.stage, Stage::Walking | Stage::Slowing) && self.stopping.is_none() {
            self.refit = true;
        }
    }

    /// Detachment removes the phase listener. The component still advances
    /// its current clip but cannot start another one until the next attach.
    pub(in crate::saved_native_reader) fn hidden(
        &mut self,
        seconds: f32,
    ) -> Result<Option<Vec<SimSampleV1>>, Unsupported> {
        let Some(active) = &mut self.active else {
            return Ok(None);
        };
        if active.ended() {
            return Ok(None);
        }
        let frame = active.advance(seconds, &mut self.heard)?;
        Ok(Some(frame.samples))
    }

    pub(in crate::saved_native_reader) fn take_events(&mut self) -> Vec<Heard> {
        std::mem::take(&mut self.heard)
    }

    pub(in crate::saved_native_reader) fn frame(
        &mut self,
        request: Request,
        seconds: f32,
    ) -> Result<Option<Frame>, Unsupported> {
        if self.active.as_ref().is_some_and(Playing::ended) {
            self.complete(request)?;
        }
        if let Some(mode) = request.stop {
            self.stop(mode);
        }
        if self.active.is_none() {
            self.apply_pending();
            self.schedule(request)?;
        }
        self.active
            .as_mut()
            .map(|active| active.advance(seconds, &mut self.heard))
            .transpose()
    }
}
