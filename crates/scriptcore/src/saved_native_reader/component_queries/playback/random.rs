//! A priority owns one random controller with its own two-entry sequence.
//! Reconfiguration leaves already selected clips alone. Graceful stop
//! inhibits refill until both clips already on the sequence have finished.
use super::{
    dispatch_finished, key_from_bytes, with_components, Actor, AnimationTracks, Known, SimSampleV1,
    Tgi,
};
use crate::{saved_sacs::next_serial, sim_frame::SimKeyV1};
use oh_world::native_objects::NativeTransform;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};

static RANDOM: AtomicU32 = AtomicU32::new(0);

fn seed() -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: RDTSC is available on the x86-64 game host.
        #[allow(unsafe_code)]
        unsafe {
            std::arch::x86_64::_rdtsc() as u32
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    }
}

fn draw() -> f64 {
    let mut current = RANDOM.load(Ordering::Relaxed);
    loop {
        let state = if current == 0 { seed() } else { current };
        let next = state.wrapping_mul(0x278d_de6d);
        match RANDOM.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return f64::from(next as i32) / 4294967296. + 0.5,
            Err(v) => current = v,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Choice {
    /// Kept for a save also when no package has the clip.
    key: Tgi,
    total: f32,
    repeat: f32,
    clip: Option<Actor>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Settings {
    blend: f32,
    mask: SimKeyV1,
    choices: Vec<Choice>,
}

impl Settings {
    fn read(blend: f32, key: Tgi, ids: Vec<u64>, weights: Vec<f32>, repeats: Vec<f32>) -> Self {
        let mut cumulative = 0.;
        let choices = ids
            .into_iter()
            .zip(weights)
            .zip(repeats)
            .map(|((instance, w), repeat)| {
                cumulative += w;
                let key = Tgi {
                    type_id: oh_formats::types::CLIP,
                    group: 0,
                    instance,
                };
                let clip = Actor::load(key, 1., false)
                    .ok()
                    .filter(|a| a.duration.is_some());
                Choice {
                    key,
                    clip,
                    repeat,
                    total: cumulative,
                }
            })
            .collect();
        let mask = if key.type_id == oh_formats::types::TRACK_MASK
            && crate::object_factory::saved_or_catalog(key)
                .ok()
                .flatten()
                .is_some()
        {
            key.into()
        } else {
            SimKeyV1::default()
        };
        Self {
            choices,
            blend,
            mask,
        }
    }
    fn choose(&self, unit: f64) -> Option<(&Actor, f32)> {
        let sample = (unit * f64::from(self.choices.last()?.total)) as f32;
        let i = self.choices.partition_point(|v| v.total < sample);
        let selected = self
            .choices
            .get(i)
            .filter(|c| c.clip.is_some())
            .or_else(|| self.choices.iter().find(|c| c.clip.is_some()))?;
        Some((selected.clip.as_ref()?, selected.repeat))
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Slot {
    actor: Actor,
    blend: f32,
    mask: SimKeyV1,
}

impl Slot {
    fn sample(&self, priority: u32, weight: f32) -> SimSampleV1 {
        SimSampleV1 {
            priority,
            clip_group: self.actor.key.group,
            clip_instance: self.actor.key.instance,
            mask: self.mask,
            seconds: self.actor.seconds,
            weight,
            mirror: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sequence {
    pub(super) id: u32,
    settings: Settings,
    queue: VecDeque<Slot>,
    previous: Option<Actor>,
    repeat: f32,
    pub(super) stopping: bool,
}

impl Sequence {
    /// The controller a save describes. It keeps neither the playing clip nor
    /// the mask and the length of the transitions, and the game chooses anew.
    pub(super) fn restored(id: u32, stopping: bool, clips: &[(Tgi, f32, f32)]) -> Self {
        let choices = clips.iter().map(|&(key, total, repeat)| Choice {
            total,
            repeat,
            clip: Actor::load(key, 1., false)
                .ok()
                .filter(|clip| clip.duration.is_some()),
            key,
        });
        let settings = Settings {
            choices: choices.collect(),
            ..Settings::default()
        };
        let mut sequence = Self {
            id,
            settings,
            stopping,
            ..Self::new()
        };
        sequence.fill();
        sequence
    }

    /// The choices the way a save keeps them.
    pub(super) fn clips(&self) -> Vec<(Tgi, f32, f32)> {
        let choices = self.settings.choices.iter();
        choices
            .map(|choice| (choice.key, choice.total, choice.repeat))
            .collect()
    }

    fn new() -> Self {
        Self {
            // A script keeps the number, also in its save.
            id: next_serial(),
            settings: Settings::default(),
            queue: VecDeque::new(),
            previous: None,
            repeat: 0.,
            stopping: false,
        }
    }
    fn configure(&mut self, settings: Settings) {
        self.settings = settings;
        self.stopping = false;
        self.fill();
    }

    fn fill(&mut self) {
        while !self.stopping && self.queue.len() < 2 {
            let again =
                self.previous.is_some() && self.repeat > 0. && draw() < f64::from(self.repeat);
            if !again && !self.settings.choices.is_empty() {
                if let Some((actor, repeat)) = self.settings.choose(draw()) {
                    self.previous = Some(actor.clone());
                    self.repeat = repeat;
                }
            }
            let Some(actor) = self.previous.clone() else {
                break;
            };
            self.queue.push_back(Slot {
                actor,
                blend: self.settings.blend,
                mask: self.settings.mask,
            });
        }
    }

    fn blend(&self) -> f32 {
        if self.queue.len() < 2 {
            return 0.;
        }
        let a = &self.queue[0];
        let b = &self.queue[1];
        let window = if a.blend == -1. {
            b.blend
        } else if b.blend == -1. {
            a.blend
        } else {
            a.blend.min(b.blend)
        };
        window.max(0.).min(a.actor.duration.unwrap_or_default())
    }

    pub(super) fn drained(&self) -> bool {
        self.stopping && self.queue.is_empty()
    }
    /// Tells `carry` how far each clip took its owner, with its weight.
    pub(super) fn advance(&mut self, dt: f32, mut carry: impl FnMut(f32, NativeTransform)) {
        self.fill();
        let blend = self.blend();
        let Some(slot) = self.queue.front_mut() else {
            return;
        };
        let end = slot.actor.duration.unwrap_or_default();
        let before = slot.actor.seconds;
        let step = slot.actor.travel(dt, end, false);
        slot.actor.seconds += dt;
        let left = end - before;
        let weight = if blend > 0. {
            ((left - dt) / blend).clamp(0., 1.)
        } else {
            1.
        };
        if let Some(step) = step {
            carry(weight, step);
        }
        if let Some(back) = self.queue.get_mut(1) {
            let dt = (dt - (left - blend).max(0.)).max(0.);
            let end = back.actor.duration.unwrap_or_default();
            if let Some(step) = back.actor.travel(dt, end, false) {
                carry(1. - weight, step);
            }
            back.actor.seconds += dt;
        }
        if dt >= left {
            self.queue.pop_front();
            self.fill();
        }
    }

    pub(super) fn publish(&self, samples: &mut Arc<[SimSampleV1]>, priority: u32) {
        let mut updated = samples.to_vec();
        updated.retain(|s| s.priority != priority);
        if let Some(a) = self.queue.front() {
            let blend = self.blend();
            let weight = if blend > 0. {
                ((a.actor.duration.unwrap_or_default() - a.actor.seconds) / blend).clamp(0., 1.)
            } else {
                1.
            };
            updated.push(a.sample(priority, weight));
            if let Some(b) = self.queue.get(1).filter(|_| weight < 1.) {
                updated.push(b.sample(priority, 1. - weight));
            }
        }
        updated.sort_by_key(|s| s.priority);
        *samples = updated.into();
    }
}

impl AnimationTracks {
    /// Lets the controller with this number run out. A script may ask for it
    /// before the saved controllers are taken up.
    pub(super) fn stop_random(&mut self, priority: u32, id: u32) {
        self.resume_clips();
        let track = self.playback.tracks.get_mut(&priority);
        let random = track.and_then(|track| track.random.as_mut());
        if let Some(controller) = random.filter(|random| random.id == id) {
            controller.stopping = true;
        }
    }

    fn sequence(&mut self, priority: u32, settings: Settings) -> u32 {
        self.resume_clips();
        if !self
            .playback
            .tracks
            .get(&priority)
            .is_some_and(|t| t.random.is_some())
        {
            self.stop(priority);
        }
        self.occupied.insert(priority);
        self.bind_pose = false;
        let slot = self.playback.tracks.entry(priority).or_default();
        let random = slot.random.get_or_insert_with(|| Box::new(Sequence::new()));
        random.configure(settings);
        random.publish(&mut self.samples, priority);
        random.id
    }
}

pub(crate) fn start(
    owner: u64,
    priority: u32,
    blend: f32,
    mask: [u8; 16],
    ids: Option<Option<Vec<u64>>>,
    weights: Option<Option<Vec<f32>>>,
    repeats: Option<Option<Vec<f32>>>,
) -> u32 {
    let (Some(ids), Some(weights), Some(repeats)) = (ids, weights, repeats) else {
        return 0;
    };
    let settings = Settings::read(
        blend,
        key_from_bytes(mask),
        ids.unwrap_or_default(),
        weights.unwrap_or_default(),
        repeats.unwrap_or_default(),
    );
    let Known::Saved(id) = with_components(owner, |c| {
        c.animation_mut()
            .map_or(0, |tracks| tracks.sequence(priority, settings))
    }) else {
        return 0;
    };
    dispatch_finished(owner);
    id
}

pub(crate) fn stop(owner: u64, priority: u32, id: u32) {
    with_components(owner, |c| {
        if let Some(tracks) = c.animation_mut() {
            tracks.stop_random(priority, id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(native_stubs)]
    #[allow(unsafe_code)]
    #[test]
    fn automation_clip_inputs_use_unsigned_ids_and_float_channels() {
        use crate::native::safearray;
        let ids = safearray::allocate(&[u64::MAX, 1u64 << 32]).unwrap();
        let weights = safearray::allocate(&[0.25f32]).unwrap();
        let repeats = safearray::allocate_allow_empty::<f32>(&[]).unwrap();
        let wrong = safearray::allocate(&[0u32]).unwrap();
        // SAFETY: the caller owns all four arrays. Reject a wrong VARTYPE
        // before querying the reader or trying to resolve installed clips.
        unsafe {
            assert_eq!(
                start(
                    0,
                    0,
                    0.,
                    [0; 16],
                    safearray::read::<u64>(ids),
                    safearray::read::<f32>(weights),
                    safearray::read::<f32>(wrong),
                ),
                0
            );
            let nodes = safearray::read::<u64>(ids).unwrap().unwrap();
            let gains = safearray::read::<f32>(weights).unwrap().unwrap();
            let loops = safearray::read::<f32>(repeats).unwrap().unwrap();
            for array in [ids, weights, repeats, wrong] {
                safearray::release(array).unwrap();
            }
            assert_eq!(nodes, [u64::MAX, 1u64 << 32]);
            assert_eq!(gains, [0.25]);
            let settings = Settings::read(0., key_from_bytes([0; 16]), nodes, gains, loops);
            assert!(settings.choices.is_empty());
        }
    }

    fn choice(instance: u64, total: f32) -> Choice {
        let key = Tgi {
            type_id: oh_formats::types::CLIP,
            group: 0,
            instance,
        };
        Choice {
            key,
            total,
            repeat: 0.,
            clip: Some(Actor {
                key,
                duration: Some(1.),
                speed: 1.,
                seconds: 0.,
                rounds: super::super::Rounds::default(),
                paced: true,
                notify: false,
                interruptible: true,
                yields: true,
                sent: -1,
                procedural: None,
                root: None,
                events: None,
                grips: None,
            }),
        }
    }
    #[test]
    fn cumulative_search_keeps_boundary_and_skips_missing_resources() {
        let mut settings = Settings {
            choices: vec![choice(7, 1.), choice(9, 4.)],
            ..Default::default()
        };
        assert_eq!(settings.choose(0.25).unwrap().0.key.instance, 7);
        assert_eq!(settings.choose(0.251).unwrap().0.key.instance, 9);
        settings.choices[1].clip = None;
        assert_eq!(settings.choose(0.75).unwrap().0.key.instance, 7);
    }
    /// A script may set a controller up again before the first frame. The game
    /// keeps the number then, by which another script stops it.
    #[test]
    fn a_saved_controller_that_is_set_up_at_once_keeps_its_number() {
        let mut state = AnimationTracks::default();
        let motion = oh_formats::lot::animation::TrackMotion::RandomClip {
            serial: 4322,
            stopping: false,
            clips: Vec::new(),
        };
        state.playback.saved.insert(42, Some(motion));
        assert_eq!(state.sequence(42, Settings::default()), 4322);
    }
    #[test]
    fn stop_drains_both_choices_before_releasing_the_priority() {
        let mut state = AnimationTracks::default();
        let settings = Settings {
            choices: vec![choice(8, 1.)],
            blend: 0.5,
            ..Default::default()
        };
        let id = state.sequence(42, settings.clone());
        assert_eq!(state.sequence(42, settings), id);
        state
            .playback
            .tracks
            .get_mut(&42)
            .unwrap()
            .random
            .as_mut()
            .unwrap()
            .stopping = true;
        state.advance(0.75);
        assert_eq!(state.samples.len(), 2);
        assert_eq!(state.samples[0].weight, 0.5);
        assert_eq!(state.samples[1].seconds, 0.25);
        state.advance(0.25);
        assert_eq!(state.samples.len(), 1);
        state.advance(0.5);
        assert!(state.samples.is_empty());
        assert!(!state.occupied.contains(&42));
    }
}
