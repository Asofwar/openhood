//! Tracks as a save left them. Their clips play on from the saved instant.

use super::fade::Fade;
use super::{Actor, Queued, Rounds, Track};
use super::{AnimationTracks, Listener, SimSampleV1};
use crate::saved_native_reader::Reader;
use crate::saved_sacs::{reserve_serial, ActiveClip, Change, RestoredClip};
use oh_dbpf::Tgi;
use oh_formats::lot::animation::{
    BoneMove, LinkSettings, MovingClip, MovingFade, SavedMotion, TrackMotion, Waiting,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// A script sleeps until a clip it plays itself ends, unless another clip may
/// cut this one short.
fn wakes_script(clip: &MovingClip) -> bool {
    clip.speed.is_some() && clip.settings.flags & LinkSettings::INTERRUPTIBLE == 0
}

/// How many scripts sleep until clips of this track end.
pub(super) fn sleepers(motion: &TrackMotion) -> usize {
    match motion {
        TrackMotion::Clips {
            current,
            queue,
            fade,
        } => {
            let leaving = fade
                .iter()
                .filter(|fade| fade.owes())
                .map(|fade| &fade.from);
            let waiting = queue.iter().filter_map(Waiting::clip);
            let clips = current.iter().chain(waiting).chain(leaving);
            clips.filter(|clip| wakes_script(clip)).count()
        }
        TrackMotion::RandomClip { .. } | TrackMotion::Transform { .. } => 0,
    }
}

impl Actor {
    /// The clip at its saved instant, `None` if no package has it.
    pub(super) fn restored(saved: &MovingClip) -> Option<Self> {
        let at = saved.playback;
        let mut actor =
            Self::load(saved.clip, saved.speed.unwrap_or(1.), wakes_script(saved)).ok()?;
        let duration = actor.duration?;
        actor.paced = saved.speed.is_some();
        // A clip without frames has a negative length.
        actor.seconds = at.seconds.clamp(0., duration.max(0.));
        let flags = saved.settings.flags;
        actor.yields = flags & LinkSettings::INTERRUPTIBLE != 0;
        actor.rounds = Rounds {
            asked: at.rounds,
            played: at.played,
            before: (at.total - at.seconds).max(0.),
            events: Vec::new(),
        };
        actor.sent = at.event;
        actor.skip_sent_events();
        Some(actor)
    }

    /// Leaves the events for this round that the save had not sent.
    fn skip_sent_events(&mut self) {
        let Some(events) = &mut self.events else {
            return;
        };
        if !self.rounds.on_last() {
            self.rounds.events = events.queue.iter().cloned().collect();
        }
        events.queue.retain(|event| event.index > self.sent);
    }
}

pub(super) fn ticket(saved: &MovingClip) -> Arc<ActiveClip> {
    let holds_pose = saved.settings.flags & LinkSettings::HOLDS_POSE != 0;
    let playback = saved.playback;
    let settings = saved.settings;
    let ticket = ActiveClip {
        change: Change {
            enter: settings.blend_in.max(0.),
            leave: Some(settings.blend_out).filter(|&seconds| seconds >= 0.),
            yields: settings.flags & LinkSettings::INTERRUPTIBLE != 0,
        },
        ..ActiveClip::restored(saved.serial, saved.mask, playback.mirrored, holds_pose)
    };
    if playback.started {
        ticket.begin();
    }
    Arc::new(ticket)
}

impl AnimationTracks {
    /// Tracks as a save left them. A script may have gone to sleep until one
    /// of them ends, and only that notice wakes it. A clip that plays on
    /// sends it at its end; for one that has ended or cannot go on, the
    /// notice is owed on the next update or call.
    pub(in super::super) fn restored(
        occupied: BTreeSet<u32>,
        samples: Arc<[SimSampleV1]>,
        motions: &[SavedMotion],
    ) -> Self {
        let mut tracks = Self {
            occupied,
            samples,
            ..Self::default()
        };
        let asleep: usize = motions.iter().map(|saved| sleepers(&saved.motion)).sum();
        tracks.playback.finished = usize::from(!tracks.occupied.is_empty() && asleep == 0);
        tracks.playback.saved = tracks.occupied.iter().map(|&p| (p, None)).collect();
        for saved in motions {
            let motion = saved.motion.clone();
            tracks.playback.saved.insert(saved.priority, Some(motion));
        }
        tracks
    }

    /// Sets the saved clips in motion. This reads their resources, so it
    /// waits until something plays.
    pub(super) fn resume_clips(&mut self) {
        let waiting = |motion: &Option<TrackMotion>| {
            motion
                .as_ref()
                .is_some_and(|motion| !matches!(motion, TrackMotion::Transform { .. }))
        };
        let saved = &mut self.playback.saved;
        let motions: Vec<_> = saved
            .iter_mut()
            .filter(|(_, motion)| waiting(motion))
            .filter_map(|(&priority, motion)| Some((priority, motion.take()?)))
            .collect();
        for (priority, motion) in motions {
            match &motion {
                TrackMotion::Clips {
                    current,
                    queue,
                    fade,
                } => {
                    if !self.resume_track(priority, current.as_ref(), queue, fade.as_deref()) {
                        // The record stays as it is, and so does the pose.
                        self.playback.finished += sleepers(&motion);
                        if super::super::super::sacs::query_trace() {
                            eprintln!("SAVED_CLIP_ABSENT priority={priority} motion={motion:?}");
                        }
                    }
                }
                TrackMotion::RandomClip {
                    serial,
                    stopping,
                    clips,
                } => {
                    reserve_serial(*serial);
                    let sequence = super::random::Sequence::restored(*serial, *stopping, clips);
                    sequence.publish(&mut self.samples, priority);
                    let track = Track {
                        random: Some(Box::new(sequence)),
                        ..Track::default()
                    };
                    self.playback.tracks.insert(priority, track);
                }
                TrackMotion::Transform { .. } => {}
            }
        }
    }

    /// Takes away the saved poses whose clips `absent` finds in no package.
    /// Their records stay for the next save. A track that plays on has loaded
    /// its clip already.
    pub(super) fn drop_absent_poses(&mut self, absent: impl Fn(Tgi) -> bool) {
        let gone = |sample: &SimSampleV1| {
            let clip = Tgi {
                type_id: oh_formats::types::CLIP,
                group: sample.clip_group,
                instance: sample.clip_instance,
            };
            self.playback.saved.contains_key(&sample.priority)
                && !self.playback.tracks.contains_key(&sample.priority)
                && absent(clip)
        };
        let kept: Vec<_> = self.samples.iter().filter(|s| !gone(s)).copied().collect();
        if kept.len() != self.samples.len() {
            self.samples = kept.into();
        }
    }

    /// A transition the save caught goes on. Without the clip it leaves, the
    /// one that takes over shows at once.
    fn resume_track(
        &mut self,
        priority: u32,
        current: Option<&MovingClip>,
        queue: &[Waiting],
        fade: Option<&MovingFade>,
    ) -> bool {
        let playing = current.map(Actor::restored);
        if matches!(playing, Some(None)) {
            return false;
        }
        let queued = |saved: &Waiting| match saved {
            Waiting::Clip(clip) => Some(Queued::Clip(Actor::restored(clip)?, Some(ticket(clip)))),
            &Waiting::Stop { serial, settings } => {
                reserve_serial(serial);
                Some(Queued::Stop(serial, Some(settings)))
            }
        };
        let Some(queue) = queue.iter().map(queued).collect() else {
            return false;
        };
        let mut track = Track {
            current: playing.flatten(),
            queue,
            sacs: current.map(ticket),
            ..Track::default()
        };
        if let (Some(actor), Some(ticket)) = (&track.current, &track.sacs) {
            let clip = actor.contributes();
            super::replace_sample(&mut self.samples, &mut self.occupied, priority, clip);
            Self::apply_ticket(&mut self.samples, priority, ticket);
            let samples = Arc::make_mut(&mut self.samples);
            if let Some(sample) = samples.iter_mut().find(|s| s.priority == priority) {
                sample.seconds = actor.seconds;
            }
            if actor.duration.is_some() {
                track.fades.extend(fade.and_then(Fade::restored));
            }
        }
        if let Some(fade) = fade.filter(|fade| fade.owes() && track.fades.is_empty()) {
            self.playback.finished += usize::from(wakes_script(&fade.from));
        }
        if !track.fades.is_empty() {
            super::fade::publish(&track.fades, &mut self.samples, priority);
        }
        self.playback.tracks.insert(priority, track);
        true
    }

    /// Hands a restored clip to the driver that waits for it. From now on its
    /// events and its end go there.
    pub(in crate::saved_native_reader) fn adopt_clip(
        &mut self,
        clip: RestoredClip,
        listener: Listener,
    ) -> Option<(u32, Arc<ActiveClip>)> {
        self.resume_clips();
        let RestoredClip {
            serial,
            awaited,
            names,
            ..
        } = clip;
        for (&priority, track) in &mut self.playback.tracks {
            let playing = (track.current.as_mut(), &mut track.sacs);
            let waiting = track.queue.iter_mut();
            let waiting = waiting.filter_map(|queued| match queued {
                Queued::Clip(actor, ticket) => Some((Some(actor), ticket)),
                Queued::Stop(..) => None,
            });
            let leaving = track.fades.iter_mut();
            let leaving = leaving.map(|fade| (Some(&mut fade.clip), &mut fade.ticket));
            for (actor, slot) in std::iter::once(playing).chain(waiting).chain(leaving) {
                let (Some(actor), Some(old)) = (actor, slot.as_ref()) else {
                    continue;
                };
                if actor.paced || old.serial() != serial {
                    continue;
                }
                let ticket = Arc::new(old.adopted(names));
                if let Ok(heard) = Actor::load_for(Some((listener, &ticket)), actor.key, 1., false)
                {
                    actor.events = heard.events;
                    actor.grips = heard.grips;
                    actor.skip_sent_events();
                }
                if actor
                    .events
                    .as_ref()
                    .is_some_and(super::PendingEvents::name_roles)
                {
                    ticket.names_roles.get_or_init(|| ());
                }
                if awaited {
                    // The game goes on at the end of a round. Here a looping
                    // state starts its clip anew for that.
                    actor.rounds.end_here();
                }
                *slot = Some(Arc::clone(&ticket));
                return Some((priority, ticket));
            }
        }
        None
    }
}

impl super::Playback {
    /// Hands out the saved moves of the bones, once.
    pub(in super::super) fn saved_transform(&mut self, priority: u32) -> Option<Vec<BoneMove>> {
        let motion = self.saved.get_mut(&priority)?;
        if !matches!(motion, Some(TrackMotion::Transform { .. })) {
            return None;
        }
        match motion.take()? {
            TrackMotion::Transform { bones, .. } => Some(bones),
            _ => None,
        }
    }
}

/// Sets all saved tracks in motion with the first live update.
pub(in crate::saved_native_reader) fn resume(reader: &mut Reader) {
    let Reader {
        components,
        animation_rigs,
        ..
    } = reader;
    for (owner, components) in components {
        let Some(tracks) = components.animation_mut() else {
            continue;
        };
        tracks.resume_clips();
        tracks.drop_absent_poses(super::clip_absent);
        let rig = animation_rigs.get(owner).map(|&(rig, _)| rig);
        tracks.resume_transform(rig);
    }
}

/// Finds the clip a restored driver waits for on the tracks of its objects.
pub(in crate::saved_native_reader) fn find_clip(
    components: &mut std::collections::HashMap<u64, super::super::SavedComponents>,
    ordinal: usize,
    clip: RestoredClip,
) -> Option<(u32, Arc<ActiveClip>)> {
    let tracks = components.get_mut(&clip.object)?.animation_mut()?;
    tracks.adopt_clip(clip, Listener::Saved(ordinal))
}
