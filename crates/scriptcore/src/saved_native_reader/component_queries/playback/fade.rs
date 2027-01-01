//! The change from one clip to the next on a track. The old clip plays on
//! while the new one takes over in equal steps. Only the pose changes softly:
//! events, ends and root motion follow the new clip from its start. A clip
//! that gives way to a queued one in its last moments still sends its own
//! events and its end, and carries its owner to its end. On a track that is
//! empty the new clip takes over from nothing, and a clip that nothing follows
//! gives way to nothing: meanwhile the tracks below show through.

use super::root::Step;
use super::save::Part;
use super::{Actor, AnimationTracks, ClipAction, SimSampleV1, Track, ROUTE_PRIORITY};
use crate::saved_sacs::{ActiveClip, Change, Turn};
use oh_dbpf::Tgi;
use oh_formats::lot::animation::MovingFade;
use oh_world::native_objects::NativeTransform;
use std::sync::Arc;

/// Seconds by which the end of a transition and that of its clip may differ
/// although they are the same: both are sums of rounded steps.
const ROUNDING: f32 = 1e-3;

/// A clip on its way out.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fade {
    pub(super) clip: Actor,
    pub(super) part: Part,
    /// The driver that still waits for the end of the clip.
    pub(super) ticket: Option<Arc<ActiveClip>>,
    /// The clip has ended, and its last pose is left.
    pub(super) held: bool,
    /// The clip plays to its own end, with its events, its way and the notice
    /// of its end.
    pub(super) owes: bool,
    /// What shows of it. Only the pose a walk has left may be of several
    /// clips, whose weights stay as they were. Empty if the next clip takes
    /// over from nothing.
    samples: Vec<SimSampleV1>,
    /// How long the clip after this one takes over.
    pub(super) seconds: f32,
    /// The share of the clip after this one.
    pub(super) share: f32,
}

impl Fade {
    /// A clip that owes nobody anything any more.
    fn new(clip: &Actor, part: Part, held: bool, mut sample: SimSampleV1, seconds: f32) -> Self {
        if let Some(end) = clip.duration {
            sample.seconds = sample.seconds.min(end.max(0.));
        }
        sample.weight = 1.;
        let clip = Actor {
            events: None,
            grips: None,
            root: None,
            notify: false,
            ..clip.clone()
        };
        Self {
            clip,
            part,
            ticket: None,
            held,
            owes: false,
            samples: vec![sample],
            seconds,
            share: 0.,
        }
    }

    /// What `next` takes over from on an empty track. `None` where the
    /// original does not blend.
    pub(super) fn nothing(next: &Actor, priority: u32, ticket: &ActiveClip) -> Option<Self> {
        next.duration?;
        let seconds = ticket.change.enter;
        if !(seconds > 0. && seconds.is_finite()) || keeps_body(priority, ticket) {
            return None;
        }
        let fade = Self::new(next, Part::default(), true, SimSampleV1::default(), seconds);
        Some(Self {
            samples: Vec::new(),
            ..fade
        })
    }

    pub(super) fn is_nothing(&self) -> bool {
        self.samples.is_empty()
    }

    /// A clip whose last `seconds` the next one shares.
    pub(super) fn overlapping(
        clip: Actor,
        ticket: Option<Arc<ActiveClip>>,
        sample: SimSampleV1,
        seconds: f32,
    ) -> Self {
        let part = ticket.as_deref().map(Part::from).unwrap_or_default();
        let fade = Self::new(&clip, part, false, sample, seconds);
        Self { ticket, ..fade }.owing(clip)
    }

    /// The still pose in which a walk has ended. A save, which has room for
    /// one clip, gets the one that shows most.
    fn walked(shown: Vec<SimSampleV1>, seconds: f32) -> Option<Self> {
        let most = shown.iter().max_by(|a, b| a.weight.total_cmp(&b.weight));
        let most = *most?;
        let key = Tgi {
            type_id: oh_formats::types::CLIP,
            group: most.clip_group,
            instance: most.clip_instance,
        };
        let clip = Actor {
            seconds: most.seconds,
            ..Actor::load(key, 1., false).ok()?
        };
        let part = Part::still(most.mirror != 0);
        let fade = Self::new(&clip, part, true, most, seconds);
        Some(Self {
            samples: shown,
            ..fade
        })
    }

    /// Gives back what the clip still has to send.
    fn owing(self, clip: Actor) -> Self {
        let clip = Actor {
            grips: None,
            ..clip
        };
        Self {
            clip,
            owes: true,
            ..self
        }
    }

    /// The transition is over or cut short. Returns how many scripts slept
    /// until now.
    pub(super) fn end(mut self, fired: &mut Vec<ClipAction>) -> usize {
        let woken = self.clip.finish();
        self.clip.stop(fired);
        woken
    }

    /// The transition a save caught, `None` if no package has its clip.
    pub(super) fn restored(saved: &MovingFade) -> Option<Self> {
        let clip = Actor::restored(&saved.from)?;
        let ticket = super::restore::ticket(&saved.from);
        let sample = SimSampleV1 {
            clip_group: clip.key.group,
            clip_instance: clip.key.instance,
            seconds: clip.seconds,
            mask: ticket.mask.map(Into::into).unwrap_or_default(),
            mirror: ticket.mirrored.into(),
            ..SimSampleV1::default()
        };
        let part = Part::from(&*ticket);
        let fade = Self::new(&clip, part, saved.held, sample, saved.seconds);
        let fade = Self {
            share: saved.share,
            ..fade
        };
        if !saved.owes() {
            return Some(fade);
        }
        // Its driver may ask for it, and what it had not sent is still due.
        let ticket = Some(ticket);
        Some(Self { ticket, ..fade }.owing(clip))
    }

    /// Returns where the clip carries its owner.
    fn advance(&mut self, seconds: f32, fired: &mut Vec<ClipAction>) -> Option<NativeTransform> {
        self.share = (self.share + seconds / self.seconds).clamp(0., 1.);
        let end = self.clip.duration.filter(|_| !self.held)?;
        let delta = (seconds * self.clip.speed).max(0.);
        let way = self.clip.travel(delta, end, self.part.mirrored());
        self.clip.seconds += delta;
        self.clip.fire(fired);
        self.clip.tell(self.ticket.as_ref());
        // Past the last round its end shows.
        self.clip.next_round(end, fired);
        let left = end - self.clip.seconds;
        if self.owes && self.share >= 1. && left > 0. && left < ROUNDING {
            // No other step follows that could reach the end.
            self.clip.seconds = end;
            if let Some(events) = &mut self.clip.events {
                events.reach(end + 1., fired);
            }
        }
        self.clip.seconds = self.clip.seconds.min(end);
        for sample in &mut self.samples {
            sample.seconds = self.clip.seconds;
        }
        way
    }
}

/// The track of the whole body never changes to or from nothing on an object
/// with a state machine. There every clip holds its pose.
fn keeps_body(priority: u32, ticket: &ActiveClip) -> bool {
    priority == ROUTE_PRIORITY && ticket.holds_pose
}

/// Moves the transitions of one track on. Behind one that is over nothing
/// older shows. Adds to `steps` where the clips on their way out carry their
/// owner, each by the mask it shows with.
pub(super) fn advance(
    fades: &mut Vec<Fade>,
    priority: u32,
    seconds: f32,
    fired: &mut Vec<ClipAction>,
    finished: &mut usize,
    steps: &mut Vec<Step>,
) {
    for fade in fades.iter_mut() {
        if let Some(way) = fade.advance(seconds.max(0.), fired) {
            // A clip that still plays shows alone.
            let share = fade.samples.first().map_or(1., super::root::share);
            steps.push((priority, share, way));
        }
    }
    if let Some(over) = fades.iter().rposition(|fade| fade.share >= 1.) {
        for fade in fades.drain(..=over) {
            *finished += fade.end(fired);
        }
    }
}

/// Puts the clips on their way out behind the present one, which is the first
/// sample of its priority: IK targets go to that one.
pub(super) fn publish(fades: &[Fade], samples: &mut Arc<[SimSampleV1]>, priority: u32) {
    let Some(at) = samples.iter().position(|s| s.priority == priority) else {
        return;
    };
    let others = |s: &&SimSampleV1| s.priority != priority;
    let mut updated = Vec::with_capacity(samples.len() + fades.len());
    updated.extend_from_slice(&samples[..=at]);
    let mut free = 1.;
    let mut share = fades.last().map_or(1., |fade| fade.share);
    updated[at].weight = share;
    for (index, fade) in fades.iter().enumerate().rev() {
        free *= 1. - share;
        share = index.checked_sub(1).map_or(1., |older| fades[older].share);
        updated.extend(fade.samples.iter().map(|sample| SimSampleV1 {
            priority,
            weight: free * share * sample.weight,
            ..*sample
        }));
    }
    updated.extend(samples[at..].iter().filter(others));
    *samples = updated.into();
}

impl Track {
    /// Whether the last clip has ended and does not hold its pose.
    pub(super) fn emptied(&self) -> bool {
        (self.ended.as_ref()).is_some_and(|ended| !ended.holds_pose())
    }

    /// How long a clip that takes this track now shares it with the present
    /// one. `None` where the original does not blend.
    fn change_seconds(&self, turn: Turn, next: &Change) -> Option<f32> {
        // A clip that has waited for the end starts from the held pose at once.
        let waited = (self.ended.is_some() || self.walked) && turn != Turn::AtOnce;
        (!waited).then_some(next.enter)
    }

    /// The playing clip and the seconds left of it, once the queued one has to
    /// come in over them.
    pub(super) fn overlap(&self) -> Option<(Actor, f32)> {
        let (current, queued) = (self.current.as_ref()?, self.queue.front()?);
        let next = queued.actor()?;
        // The way of a pet jump belongs to the playing clip alone.
        if !self.fades.is_empty()
            || self.out.is_some()
            || current.procedural.is_some()
            || !current.rounds.on_last()
        {
            return None;
        }
        next.duration?;
        let change = |ticket: Option<&Arc<ActiveClip>>| ticket.map(|ticket| ticket.change);
        let enter = change(queued.ticket()).map_or(0., |change| change.enter);
        let leave = change(self.sacs.as_ref()).and_then(|change| change.leave);
        // A clip a script plays itself has no length of its own and takes
        // that of the clip before it.
        let shared = if enter == 0. && next.paced {
            leave?
        } else {
            enter.min(leave.unwrap_or(f32::MAX))
        };
        let left = current.left()?;
        (left > 0. && left <= shared).then(|| (current.clone(), left))
    }

    /// Lets a clip that nothing follows die away over its way out, even one
    /// that holds its pose. Without a track `below` it stays: what shows then
    /// is not established.
    pub(super) fn die_away(&mut self, priority: u32, below: bool) {
        if !below {
            self.out = None;
        } else if self.out.is_none() && self.queue.is_empty() && self.fades.is_empty() {
            self.out = self.way_out(priority);
        }
    }

    /// The seconds left of the playing clip, once its way out has begun.
    fn way_out(&self, priority: u32) -> Option<f32> {
        let current = self.current.as_ref()?;
        let ticket = self.sacs.as_deref()?;
        if !current.rounds.on_last() || keeps_body(priority, ticket) {
            return None;
        }
        let (left, leave) = (current.left()?, ticket.change.leave?);
        (left > 0. && left <= leave).then_some(left)
    }
}

impl AnimationTracks {
    /// The clips that go on to show on `priority` below one that starts now.
    pub(super) fn leave(
        &mut self,
        priority: u32,
        turn: Turn,
        next: &Actor,
        ticket: &ActiveClip,
    ) -> Vec<Fade> {
        let below = self.samples.iter().any(|s| s.priority < priority);
        let nothing = || Fade::nothing(next, priority, ticket).filter(|_| below);
        let sample = self.samples.iter().find(|s| s.priority == priority);
        let Some(track) = self.playback.tracks.get_mut(&priority) else {
            let empty = sample.is_none();
            return nothing().filter(|_| empty).into_iter().collect();
        };
        if track.route.is_some() || track.random.is_some() {
            return Vec::new();
        }
        let Some(sample) = sample else {
            return nothing().into_iter().collect();
        };
        if let Some(seconds) = track.out {
            // The new clip takes over from the whole way out.
            let Some(nothing) = nothing() else {
                return Vec::new();
            };
            let (Some(clip), None) = (&track.current, &track.ended) else {
                return vec![nothing];
            };
            let part = track.sacs.as_deref().map(Part::from).unwrap_or_default();
            let old = Fade {
                share: 1. - sample.weight,
                ..Fade::new(clip, part, false, *sample, seconds)
            };
            return vec![old, nothing];
        }
        if turn != Turn::AtOnce && track.emptied() {
            return nothing().into_iter().collect();
        }
        let seconds = track.change_seconds(turn, &ticket.change);
        let Some(seconds) = seconds.filter(|&s| s > 0. && s.is_finite()) else {
            return Vec::new();
        };
        let fade = match (&track.ended, &track.current) {
            (Some(ended), _) if ended.holds_pose() => {
                let part = ended.part().clone();
                Fade::new(ended.actor(), part, true, *sample, seconds)
            }
            (None, Some(clip)) => {
                let part = track.sacs.as_deref().map(Part::from);
                Fade::new(clip, part.unwrap_or_default(), false, *sample, seconds)
            }
            (None, None) if track.walked => {
                let shown = self.samples.iter().filter(|s| s.priority == priority);
                match Fade::walked(shown.copied().collect(), seconds) {
                    Some(fade) => fade,
                    None => return Vec::new(),
                }
            }
            // A pose that a script has set.
            (None, None) => {
                let key = Tgi {
                    type_id: oh_formats::types::CLIP,
                    group: sample.clip_group,
                    instance: sample.clip_instance,
                };
                let Ok(clip) = Actor::load(key, 1., false) else {
                    return Vec::new();
                };
                Fade::new(&clip, Part::default(), true, *sample, seconds)
            }
            _ => return Vec::new(),
        };
        let mut fades = std::mem::take(&mut track.fades);
        fades.push(fade);
        fades
    }

    pub(super) fn fades(&self) -> bool {
        let mut tracks = self.playback.tracks.values();
        tracks.any(|track| track.out.is_some() || !track.fades.is_empty())
    }

    /// Leaves in `samples` what the tracks show once their changes are over.
    pub(super) fn settle(&self, samples: &mut Vec<SimSampleV1>) {
        for (&priority, track) in &self.playback.tracks {
            if track.out.is_none() && track.fades.is_empty() {
                continue;
            }
            let mut first = true;
            samples.retain_mut(|sample| {
                if sample.priority != priority {
                    return true;
                }
                sample.weight = 1.;
                std::mem::take(&mut first)
            });
        }
    }
}
