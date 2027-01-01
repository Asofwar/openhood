use std::collections::{HashMap, VecDeque};

use crate::effects::{Effects, VoiceEffects};
use crate::{
    pan::{fold_to_stereo, rechannel, RampedGains},
    resident::Voice,
    spatial::{DistanceFilters, Listener},
    Clip, OutputMode, Pan2D1, ResidentPcm, ResponseCurve, Spatial,
};

/// How many IDs each pool holds.
const POOL_IDS: u32 = 1000;
const OWNER_LIMIT: usize = 8;
/// Output frames a positional voice that is out of range waits for the
/// listener before it fails: five seconds.
const WAIT_FRAMES: u64 = 5 * 48_000;
/// Level under which a positional voice counts as inaudible.
const INAUDIBLE: f32 = 1e-6;

/// How many voices of one event may sound at once and what a further
/// start does (`polyphony`, `polyphonymode` and `isvirtual` in the
/// event's tuning).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Polyphony {
    /// Voices of the event that may sound at the same time.
    pub limit: u32,
    /// A start past the limit replaces an older or quieter voice of the
    /// event instead of being refused.
    pub steal: bool,
    /// The voice is admitted past every limit and is never replaced.
    pub virtual_voice: bool,
    /// The mixer's voice type (`soundtype` index).
    pub sound_type: usize,
    /// Voices of that type that may sound at once, across all events.
    pub type_limit: u32,
}

impl Default for Polyphony {
    /// The values a voice takes when its tuning does not set them.
    fn default() -> Self {
        Self {
            limit: 2,
            steal: false,
            virtual_voice: false,
            sound_type: 0,
            type_limit: u32::MAX,
        }
    }
}

struct Sound {
    /// Effect settings waiting for the voice; taken when it first sounds.
    effect_settings: Option<VoiceEffects>,
    effects: Effects,
    /// The event's own pitch ratio (`pitch`).
    event_pitch: f32,
    /// Pitch shift at constant length (the sim's voice), if any.
    shift: Option<f32>,
    owner: Option<u64>,
    effect_position: Option<[f32; 3]>,
    spatial: Option<Spatial>,
    gains: RampedGains,
    /// One stage per source channel, ahead of the panner.
    filters: [DistanceFilters; 6],
    handle: u32,
    /// The event the mixer plays; name modifiers can make it differ from
    /// `saved_name`.
    event: String,
    /// The name the owner's record keeps for a later start; a script stop
    /// clears it.
    saved_name: String,
    retain_on_finish: bool,
    /// The voice of the object: a later one ends it.
    vocal: bool,
    /// The sound plays on while its object is outside the scene.
    persistent: bool,
    state: State,
    /// `None` leaves the voice outside the per-event voice limit.
    polyphony: Option<Polyphony>,
    /// Weight at the start, compared when a voice is replaced.
    priority: f32,
    /// Output frames played, compared when a voice is replaced.
    age: u64,
    /// Gain the voice was started with.
    gain: f32,
    /// Start order, to find the latest instance of a virtual group.
    started: u64,
    /// Handle of the voice that sounds for this instance of a virtual
    /// event; set only while the sound is [`State::Joined`].
    parent: Option<u32>,
    /// The event plays its samples one after another until stopped.
    playlist: bool,
    /// The voice is held while inaudible.
    paused: bool,
    /// Curves of game inputs that scale the voice's gain.
    primitives: Vec<GainPrimitive>,
    /// The voice fades out before its sample ends (flag `6257EB2A`).
    early_fade: Option<EarlyFade>,
    /// Fade-in at start and fade-out at a script stop.
    envelope: Envelope,
    /// A script stop is fading the voice out; it completes at the end.
    stopping: bool,
    /// Mix groups, script properties, muting and pauses.
    mix: Mix,
}

/// Frames of the fades of muting and of pauses (0.25 s).
pub const MIX_FADE: u64 = 12_000;

/// Property keys of `Audio_SetSoundPropertyImpl` the mixer uses.
pub mod property {
    /// Gain factor: a voice's script gain or a group's gain.
    pub const GAIN: u32 = 0x25DF_0108;
    /// Resampling rate factor.
    pub const PITCH: u32 = 0x71BC_3009;
    /// 1 fades the voice out over [`super::MIX_FADE`]; anything else back in.
    pub const MUTED: u32 = 0xE1F8_72F2;
    /// Non-zero adds a pause, zero takes one away.
    pub const PAUSE: u32 = 0xB855_23E5;
}

/// A level that moves linearly to 0 or 1 over [`MIX_FADE`] frames, counted
/// in whole frames so a fade ends exactly on time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fader {
    /// Frames up from silence, `0..=MIX_FADE`.
    position: u64,
    open: bool,
}

impl Default for Fader {
    fn default() -> Self {
        Self {
            position: MIX_FADE,
            open: true,
        }
    }
}

impl Fader {
    fn open(&mut self, open: bool) {
        self.open = open;
    }

    /// Silence at once.
    fn shut(&mut self) {
        self.open = false;
        self.position = 0;
    }

    fn advance(&mut self, frames: u64) {
        self.position = if self.open {
            self.position.saturating_add(frames).min(MIX_FADE)
        } else {
            self.position.saturating_sub(frames)
        };
    }

    fn value(&self) -> f32 {
        self.position as f32 / MIX_FADE as f32
    }

    /// Faded all the way out and staying there.
    fn closed(&self) -> bool {
        self.position == 0 && !self.open
    }
}

/// What the mix groups and script properties do to one voice.
#[derive(Clone, Debug, Default, PartialEq)]
struct Mix {
    /// The groups of the event (`groups`), by name hash.
    groups: Vec<u32>,
    /// The event's explicit loop or playlist flag, independent of sample loops.
    continuing: bool,
    /// `None` until the script sets the factor.
    gain: Option<f32>,
    pitch: Option<f32>,
    /// Pauses the script set on the voice itself.
    pauses: u32,
    mute: Fader,
    pause: Fader,
}

impl Mix {
    /// Held at zero by a pause: the voice neither sounds nor advances.
    fn held(&self) -> bool {
        self.pause.closed()
    }

    fn advance(&mut self, frames: u64) {
        self.mute.advance(frames);
        self.pause.advance(frames);
    }

    fn level(&self) -> f32 {
        self.mute.value() * self.pause.value()
    }
}

/// A mix group (`groups` of the events): every voice in it takes its gain
/// as one more factor, and it pauses its voices while its pause count is
/// above zero. Groups have no bus of their own.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Group {
    disabled: bool,
    gain: f32,
    pitch: f32,
    pauses: u32,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            disabled: false,
            gain: 1.,
            pitch: 1.,
            pauses: 0,
        }
    }
}

/// Envelope lengths of an event's voices, in output frames: every voice
/// fades in over `attack` (`fadein`), and a voice the script stops fades
/// out over `release` (`fadeout`) when the event has one. Without a
/// release the stop is immediate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Envelope {
    pub attack: u64,
    pub release: Option<u64>,
}

/// Envelope lengths, in output frames, of an event that fades out before
/// its sample ends: the release starts `release` frames before the end and
/// a playlist's next sample fades in over `attack` frames meanwhile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EarlyFade {
    pub attack: u64,
    pub release: u64,
}

/// The fading end of a playlist sample after the next one took its ID: it
/// plays out at its last gains without notifications.
struct Tail {
    voice: Voice,
    gains: crate::pan::Gains,
    filters: [DistanceFilters; 6],
    effects: Effects,
}

/// A game input mapped through a curve onto the gain of a voice (an event
/// primitive with target `gain`). The gain primitives of a voice multiply.
#[derive(Clone, Debug, PartialEq)]
pub struct GainPrimitive {
    /// Lower-case input name (see [`ObjectSounds::set_input`]).
    pub input: String,
    /// `None` passes the input through.
    pub curve: Option<ResponseCurve>,
}

impl GainPrimitive {
    fn value(&self, inputs: &HashMap<String, f32>) -> f32 {
        let input = inputs.get(&self.input).copied().unwrap_or(0.);
        self.curve
            .as_ref()
            .map_or(input, |curve| curve.evaluate(input))
    }
}

enum State {
    Reserved,
    /// Started, while the samples of its event are still being read.
    Reading,
    CompletionPending,
    Finished,
    Playing(Voice),
    /// A started instance of a virtual event whose first instance sounds
    /// for it: it has no voice of its own.
    Joined,
    /// A positional voice out of the listener's range, waiting to start.
    Waiting {
        clip: ResidentPcm,
        gain: f32,
        waited: u64,
    },
    /// A playlist voice whose sample ended, waiting for its next sample.
    Restarting,
}

impl Sound {
    fn finish(&mut self) -> bool {
        self.state = State::Finished;
        self.retain_on_finish && !self.persistent && !self.saved_name.is_empty()
    }
}

/// Whose sounds an ID pool numbers. The pools are consecutive ranges, so
/// an ID names its pool.
#[derive(Clone, Copy)]
enum Pool {
    /// Sounds of an object's audio component and of the world's ambient
    /// layers: 1-1000.
    Object,
    /// Sounds the scripts start without an owner: 1001-2000.
    Script,
    /// Children of the script sound arrays, whose IDs no script sees:
    /// 2001-3000.
    Internal,
}

/// Free IDs of the three pools. Each is served in order, and a returned ID
/// goes to the end of its pool.
struct IdPools {
    free: [VecDeque<u32>; 3],
    /// Script IDs of stopped sound arrays, given out only when no other
    /// script ID is free: a script can stop an array again much later, and
    /// that must not reach another array.
    retired: VecDeque<u32>,
}

impl IdPools {
    fn new() -> Self {
        Self {
            free: std::array::from_fn(|pool| {
                let first = pool as u32 * POOL_IDS + 1;
                (first..first + POOL_IDS).collect()
            }),
            retired: VecDeque::new(),
        }
    }

    fn take(&mut self, pool: Pool) -> Option<u32> {
        let id = self.free[pool as usize].pop_front();
        match pool {
            Pool::Script => id.or_else(|| self.retired.pop_front()),
            Pool::Object | Pool::Internal => id,
        }
    }

    /// Return an ID to its pool. Swarm effects number their voices above
    /// the pools; those IDs are not reused.
    fn put(&mut self, handle: u32) {
        if let Some(pool) = self.free.get_mut(((handle - 1) / POOL_IDS) as usize) {
            pool.push_back(handle);
        }
    }
}

/// Session-wide object sound IDs and the owner records that refer to them.
pub struct ObjectSounds {
    /// Suppresses only this mixer's output. Sources and completions keep time.
    output_muted: bool,
    ids: IdPools,
    next_effect: u32,
    completions: VecDeque<u32>,
    /// Mix groups by name hash.
    groups: HashMap<u32, Group>,
    /// Sounds that completed since the last [`ObjectSounds::take_finished`],
    /// with their owners, in order: the script finished callbacks.
    finished: Vec<(u32, Option<u64>)>,
    /// Objects whose sounds the script muted (`Audio_MuteAllObjectSoundsImpl`).
    muted_owners: std::collections::HashSet<u64>,
    sounds: Vec<Sound>,
    listener: Option<Listener>,
    mode: OutputMode,
    /// Panners by source channel count; three channels have none.
    panners: [Option<Pan2D1>; 7],
    frame: Vec<f32>,
    /// Voices started so far.
    starts: u64,
    /// Playlist voices whose sample ended, in order.
    restarts: VecDeque<u32>,
    /// Game inputs of the gain primitives; an input never set reads zero.
    inputs: HashMap<String, f32>,
    /// Playlist samples fading out under the next one.
    tails: Vec<Tail>,
}

fn panners(mode: OutputMode) -> [Option<Pan2D1>; 7] {
    std::array::from_fn(|inputs| Pan2D1::new(inputs, mode))
}

impl Default for ObjectSounds {
    fn default() -> Self {
        Self {
            output_muted: false,
            ids: IdPools::new(),
            next_effect: 3 * POOL_IDS + 1,
            completions: VecDeque::new(),
            groups: HashMap::new(),
            finished: Vec::new(),
            muted_owners: Default::default(),
            sounds: Vec::new(),
            listener: None,
            mode: OutputMode::Stereo,
            panners: panners(OutputMode::Stereo),
            frame: vec![0.; OutputMode::Stereo.channels()],
            starts: 0,
            restarts: VecDeque::new(),
            inputs: HashMap::new(),
            tails: Vec::new(),
        }
    }
}

impl ObjectSounds {
    /// Reserve a native handle before submitting a play command.
    pub fn reserve(&mut self, owner: u64, name: &str) -> u32 {
        self.reserve_event(owner, name, false)
    }

    /// Record whether the native object will keep its event name on completion.
    pub fn reserve_event(&mut self, owner: u64, name: &str, retain_on_finish: bool) -> u32 {
        if self
            .sounds
            .iter()
            .filter(|s| s.owner == Some(owner))
            .count()
            >= OWNER_LIMIT
        {
            return 0;
        }
        self.reserve_in(Pool::Object, Some(owner), name, None, retain_on_finish)
    }

    /// Whether the object holds any sound, saved event names included.
    pub fn has_sounds(&self, owner: u64) -> bool {
        self.sounds.iter().any(|s| s.owner == Some(owner))
    }

    /// Mark an object's sound as its voice (see [`Self::end_other_voices`]).
    pub fn mark_vocal(&mut self, owner: u64, handle: u32) {
        if let Some(sound) = self.owned(owner, handle) {
            sound.vocal = true;
        }
    }

    /// Set the event a reserved sound plays when it is not the one its
    /// request named. The owner's record keeps the requested name.
    pub fn set_event(&mut self, owner: u64, handle: u32, event: &str) {
        if let Some(sound) = self.owned(owner, handle) {
            event.clone_into(&mut sound.event);
        }
    }

    /// Drop an object's sound without a completion if a sound before it
    /// outlived the object's absence: one that played on or a saved event.
    pub fn drop_behind_another(&mut self, owner: u64, handle: u32) -> bool {
        let mut before = false;
        for (index, sound) in self.sounds.iter().enumerate() {
            if sound.owner != Some(owner) {
                continue;
            }
            if sound.handle == handle {
                if before {
                    self.sounds.remove(index);
                    self.ids.put(handle);
                }
                return before;
            }
            before |= sound.persistent || (sound.retain_on_finish && !sound.saved_name.is_empty());
        }
        false
    }

    /// Let an object's sound play on while the object is outside the scene.
    /// Its return does not start the sound again, and its end frees the ID.
    pub fn keep_outside_scene(&mut self, owner: u64, handle: u32) {
        if let Some(sound) = self.owned(owner, handle) {
            sound.persistent = true;
        }
    }

    fn owned(&mut self, owner: u64, handle: u32) -> Option<&mut Sound> {
        self.sounds
            .iter_mut()
            .find(|s| s.owner == Some(owner) && s.handle == handle)
    }

    /// Stop the object's voices other than `handle`, with their events'
    /// fade-out. Saved event names stay.
    pub fn end_other_voices(&mut self, owner: u64, handle: u32) {
        self.stop_owned(owner, |sound| sound.vocal && sound.handle != handle);
    }

    fn stop_owned(&mut self, owner: u64, select: impl Fn(&Sound) -> bool) {
        for index in 0..self.sounds.len() {
            let sound = &self.sounds[index];
            if sound.owner == Some(owner) && select(sound) {
                self.stop_index(index);
            }
        }
    }

    /// Reserve a script sound's ID for a sound placed at a point
    /// (`Audio_StartSoundAtPositionImpl`), outside any object's limit.
    pub fn reserve_positioned(&mut self, name: &str, position: [f32; 3]) -> u32 {
        self.reserve_ownerless(Pool::Script, name, Some(position))
    }

    /// Reserve a script sound's ID for a sound without owner or position.
    pub fn reserve_global(&mut self, name: &str) -> u32 {
        self.reserve_ownerless(Pool::Script, name, None)
    }

    /// Reserve an ID for a world ambient layer's voice, at a point or
    /// without one. It plays like a sound from [`Self::reserve_positioned`]
    /// or [`Self::reserve_global`], but shares the pool of object sounds.
    pub fn reserve_ambient(&mut self, name: &str, position: Option<[f32; 3]>) -> u32 {
        self.reserve_ownerless(Pool::Object, name, position)
    }

    /// Reserve an ID for a sound array child's voice, at a point or without
    /// one. It plays like a sound from [`Self::reserve_positioned`] or
    /// [`Self::reserve_global`].
    pub fn reserve_internal(&mut self, name: &str, position: Option<[f32; 3]>) -> u32 {
        self.reserve_ownerless(Pool::Internal, name, position)
    }

    fn reserve_ownerless(&mut self, pool: Pool, name: &str, position: Option<[f32; 3]>) -> u32 {
        if !position.iter().flatten().all(|x| x.is_finite()) {
            return 0;
        }
        self.reserve_in(pool, None, name, position, false)
    }

    /// Zero when the pool is exhausted.
    fn reserve_in(
        &mut self,
        pool: Pool,
        owner: Option<u64>,
        name: &str,
        position: Option<[f32; 3]>,
        retain_on_finish: bool,
    ) -> u32 {
        let Some(handle) = self.ids.take(pool) else {
            return 0;
        };
        self.sounds.push(Sound {
            owner,
            effect_position: position,
            spatial: None,
            gains: RampedGains::default(),
            filters: Default::default(),
            handle,
            event: name.into(),
            saved_name: name.into(),
            retain_on_finish,
            vocal: false,
            persistent: false,
            state: State::Reserved,
            polyphony: None,
            priority: 0.,
            age: 0,
            gain: 0.,
            started: 0,
            parent: None,
            playlist: false,
            paused: false,
            primitives: Vec::new(),
            early_fade: None,
            envelope: Envelope::default(),
            stopping: false,
            mix: Mix::default(),
            effect_settings: None,
            effects: Effects::default(),
            event_pitch: 1.,
            shift: None,
        });
        handle
    }

    /// Drop the reserved sound that holds a script sound array's ID,
    /// without a completion. The ID is given out again only when no other
    /// script ID is free.
    pub fn release_array(&mut self, handle: u32) -> bool {
        let Some(index) = self.sounds.iter().position(|s| {
            s.handle == handle && s.owner.is_none() && matches!(s.state, State::Reserved)
        }) else {
            return false;
        };
        self.sounds.remove(index);
        self.ids.retired.push_back(handle);
        true
    }

    /// Report the end of a start that found no sound under its ID. No ID
    /// is returned to a pool.
    pub fn report_missing(&mut self, handle: u32) {
        self.finished.push((handle, None));
    }

    /// Start a resident voice without position on a handle reserved without
    /// an owner. A reserved point is dropped: the event does not use it.
    /// A voice past its limits completes instead.
    pub fn play_global(&mut self, handle: u32, clip: ResidentPcm, gain: f32) -> bool {
        if !gain.is_finite() {
            return false;
        }
        let Some(index) = self.sounds.iter().position(|s| {
            s.owner.is_none() && s.handle == handle && matches!(s.state, State::Reserved)
        }) else {
            return false;
        };
        self.sounds[index].effect_position = None;
        if !self.admit(index, gain, false) {
            return self.submit_unavailable_for(None, handle);
        }
        self.start(index, clip, gain);
        true
    }

    /// Whether a handle still names a reserved or playing sound.
    pub fn is_active(&self, handle: u32) -> bool {
        self.sounds.iter().any(|s| {
            s.handle == handle
                && matches!(
                    s.state,
                    State::Reserved
                        | State::Reading
                        | State::Playing(_)
                        | State::Joined
                        | State::Waiting { .. }
                        | State::Restarting
                )
        })
    }

    /// A visual effect owns its voice directly, outside object audio component limits.
    pub fn play_effect(
        &mut self,
        clip: ResidentPcm,
        gain: f32,
        attack_frames: u64,
        position: [f32; 3],
        spatial: Option<Spatial>,
    ) -> Option<u32> {
        if !gain.is_finite()
            || !position.iter().all(|x| x.is_finite())
            || spatial.as_ref().is_some_and(|s| !s.valid())
        {
            return None;
        }
        // Swarm sends its component identity directly to the audio system.
        // Its instances do not reserve IDs from the pools.
        let handle = self.next_effect;
        self.next_effect = handle.checked_add(1)?;
        let mut voice = Voice::resident(clip, gain);
        voice.attack(attack_frames);
        self.sounds.push(Sound {
            owner: None,
            effect_position: Some(position),
            spatial,
            gains: RampedGains::default(),
            filters: Default::default(),
            handle,
            event: String::new(),
            saved_name: String::new(),
            retain_on_finish: false,
            vocal: false,
            persistent: false,
            state: State::Playing(voice),
            polyphony: None,
            priority: 0.,
            age: 0,
            gain: 0.,
            started: 0,
            parent: None,
            playlist: false,
            paused: false,
            primitives: Vec::new(),
            early_fade: None,
            envelope: Envelope::default(),
            stopping: false,
            mix: Mix::default(),
            effect_settings: None,
            effects: Effects::default(),
            event_pitch: 1.,
            shift: None,
        });
        Some(handle)
    }

    /// Place the listener, in the same coordinates as the voices. A zero
    /// axis or a non-finite value is rejected.
    pub fn set_listener(&mut self, position: [f32; 3], right: [f32; 3], forward: [f32; 3]) -> bool {
        let unit = |axis: [f32; 3]| {
            let length = axis.iter().map(|x| x * x).sum::<f32>().sqrt();
            (length > 0. && length.is_finite()).then(|| axis.map(|x| x / length))
        };
        let (Some(right), Some(forward)) = (unit(right), unit(forward)) else {
            return false;
        };
        if !position.iter().all(|x| x.is_finite()) {
            return false;
        }
        self.listener = Some(Listener {
            position,
            right,
            forward,
        });
        true
    }

    /// Whether a new positional voice at `position` would not be created.
    /// Without a listener nothing is culled.
    pub fn culls(&self, spatial: &Spatial, position: [f32; 3]) -> bool {
        self.listener
            .is_some_and(|l| spatial.culls(l.distance(position)))
    }

    /// Start a positional resident voice on a reserved handle: an object's
    /// sound at the object's position, or a positioned script sound at its
    /// reserved point. A voice the listener is too far from completes at once.
    pub fn play_spatial(
        &mut self,
        owner: Option<u64>,
        handle: u32,
        clip: ResidentPcm,
        gain: f32,
        spatial: Spatial,
        position: Option<[f32; 3]>,
    ) -> bool {
        if !gain.is_finite() || !spatial.valid() {
            return false;
        }
        let Some(index) = self.sounds.iter().position(|s| {
            s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved)
        }) else {
            return false;
        };
        if self.disabled(index) {
            return self.submit_unavailable_for(owner, handle);
        }
        let sound = &mut self.sounds[index];
        if let Some(position) = position.filter(|p| p.iter().all(|x| x.is_finite())) {
            sound.effect_position = Some(position);
        }
        let Some(position) = sound.effect_position else {
            return false;
        };
        if self
            .listener
            .is_some_and(|l| spatial.culls(l.distance(position)))
        {
            let sound = &mut self.sounds[index];
            sound.spatial = Some(spatial);
            sound.state = State::Waiting {
                clip,
                gain,
                waited: 0,
            };
            return true;
        }
        let priority = self
            .listener
            .map_or(gain, |l| spatial.priority(gain, l.distance(position)));
        if !self.admit(index, priority, spatial.out_of_range) {
            return self.submit_unavailable_for(owner, handle);
        }
        self.sounds[index].spatial = Some(spatial);
        self.start(index, clip, gain);
        true
    }

    /// Start an admitted sound. A further instance of a virtual event joins
    /// the voice of its first sounding instance instead of sounding itself.
    fn start(&mut self, index: usize, clip: ResidentPcm, gain: f32) {
        self.starts += 1;
        let parent = self.group_voice(index);
        let sound = &mut self.sounds[index];
        sound.gain = gain;
        sound.started = self.starts;
        sound.parent = parent;
        sound.stopping = false;
        sound.state = match parent {
            Some(_) => State::Joined,
            None => {
                let mut voice = Voice::resident(clip, gain);
                if let Some(shift) = sound.shift {
                    voice.set_shift(shift);
                }
                voice.attack(sound.envelope.attack);
                State::Playing(voice)
            }
        };
    }

    /// The sounding first instance of the sound's virtual event, if any:
    /// instances are grouped by event name regardless of owner or position.
    fn group_voice(&self, index: usize) -> Option<u32> {
        let sound = &self.sounds[index];
        if !sound.polyphony.is_some_and(|p| p.virtual_voice) {
            return None;
        }
        self.sounds
            .iter()
            .enumerate()
            .find(|(other, s)| {
                *other != index
                    && matches!(s.state, State::Playing(_))
                    && s.polyphony.is_some_and(|p| p.virtual_voice)
                    && s.event.eq_ignore_ascii_case(&sound.event)
            })
            .map(|(_, s)| s.handle)
    }

    /// A voice stopped by its script hands itself to the latest instance
    /// that joined it, with the other instances, so the group keeps
    /// sounding without a break. Returns whether it was handed on.
    fn hand_on(&mut self, index: usize) -> bool {
        let handle = self.sounds[index].handle;
        let Some(heir) = self
            .sounds
            .iter()
            .enumerate()
            .filter(|(_, s)| s.parent == Some(handle) && matches!(s.state, State::Joined))
            .max_by_key(|(_, s)| s.started)
            .map(|(heir, _)| heir)
        else {
            return false;
        };
        let heir_handle = self.sounds[heir].handle;
        let state = std::mem::replace(&mut self.sounds[index].state, State::CompletionPending);
        let gains = std::mem::take(&mut self.sounds[index].gains);
        let filters = std::mem::take(&mut self.sounds[index].filters);
        let effects = std::mem::take(&mut self.sounds[index].effects);
        let new = &mut self.sounds[heir];
        new.state = state;
        new.gains = gains;
        new.filters = filters;
        new.effects = effects;
        new.parent = None;
        for sound in &mut self.sounds {
            if sound.parent == Some(handle) {
                sound.parent = (sound.handle != heir_handle).then_some(heir_handle);
            }
        }
        self.completions.push_back(handle);
        true
    }

    /// A voice that ended by itself or failed to start ends the instances
    /// that joined it.
    fn end_group(&mut self, handle: u32) {
        for sound in &mut self.sounds {
            if sound.parent == Some(handle) && matches!(sound.state, State::Joined) {
                sound.parent = None;
                sound.state = State::CompletionPending;
                self.completions.push_back(sound.handle);
            }
        }
    }

    /// Declare the voice limit of a reserved sound's event before its
    /// play is submitted.
    pub fn limit_voices(&mut self, owner: Option<u64>, handle: u32, polyphony: Polyphony) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.polyphony = Some(polyphony);
        true
    }

    /// Declare the gain primitives of a reserved sound's event before its
    /// play is submitted.
    pub fn set_primitives(
        &mut self,
        owner: Option<u64>,
        handle: u32,
        primitives: Vec<GainPrimitive>,
    ) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.primitives = primitives;
        true
    }

    /// Declare that a reserved sound's event fades out before its sample
    /// ends (see [`EarlyFade`]).
    pub fn set_early_fade(&mut self, owner: Option<u64>, handle: u32, fade: EarlyFade) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.early_fade = Some(fade);
        true
    }

    /// Declare the fade-in and fade-out of a reserved sound's event before
    /// its play is submitted.
    pub fn set_envelope(&mut self, owner: Option<u64>, handle: u32, envelope: Envelope) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.envelope = envelope;
        true
    }

    /// Start the early fades that are due. A playlist hands its ID to the
    /// next sample at once and lets the old one fade out as a tail; any
    /// other voice fades out and ends as its sample would.
    fn fade_early(&mut self) {
        for sound in &mut self.sounds {
            let Some(fade) = sound.early_fade else {
                continue;
            };
            let State::Playing(voice) = &mut sound.state else {
                continue;
            };
            if sound.paused
                || sound.stopping
                || voice.releasing()
                || voice.remaining_frames() > fade.release
            {
                continue;
            }
            if !sound.playlist {
                voice.release(fade.release);
                continue;
            }
            let State::Playing(mut voice) = std::mem::replace(&mut sound.state, State::Restarting)
            else {
                continue;
            };
            voice.release(fade.release);
            self.tails.push(Tail {
                voice,
                gains: sound.gains.current(),
                filters: sound.filters.clone(),
                effects: sound.effects.clone(),
            });
            self.restarts.push_back(sound.handle);
        }
    }

    /// Set a game input the gain primitives read, such as `zoomlevel`.
    /// Voices take it at their next gain update.
    pub fn set_input(&mut self, name: &str, value: f32) {
        self.inputs.insert(name.to_ascii_lowercase(), value);
    }

    /// Mark a reserved sound's event as a playlist: when a sample ends by
    /// itself the sound keeps its ID and asks for the next sample (see
    /// [`Self::take_restarts`]) instead of completing.
    pub fn set_playlist(&mut self, owner: Option<u64>, handle: u32) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.playlist = true;
        true
    }

    /// Playlist sounds whose sample ended, with their event names; each
    /// takes [`Self::restart`] or [`Self::end_restart`].
    pub fn take_restarts(&mut self) -> Vec<(u32, String)> {
        let mut restarts = Vec::new();
        while let Some(handle) = self.restarts.pop_front() {
            if let Some(sound) = self
                .sounds
                .iter()
                .find(|s| s.handle == handle && matches!(s.state, State::Restarting))
            {
                restarts.push((handle, sound.event.clone()));
            }
        }
        restarts
    }

    /// Continue a playlist sound with its next sample, without a completion;
    /// the instances joined to it stay with it.
    pub fn restart(&mut self, handle: u32, clip: ResidentPcm, gain: f32) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.handle == handle && matches!(s.state, State::Restarting))
        else {
            return false;
        };
        sound.gain = gain;
        sound.age = 0;
        let mut voice = Voice::resident(clip, gain);
        if let Some(shift) = sound.shift {
            voice.set_shift(shift);
        }
        voice.attack(
            sound
                .early_fade
                .map_or(sound.envelope.attack, |fade| fade.attack),
        );
        sound.state = State::Playing(voice);
        // A new voice takes its first gains at once, without the ramp.
        sound.gains = RampedGains::default();
        sound.filters = Default::default();
        true
    }

    /// Let a sounding object sound play `clip` from its beginning instead,
    /// as when a silent voice kept the place of a clip that was still being
    /// read. False when the sound was stopped meanwhile.
    pub fn replace_clip(&mut self, owner: u64, handle: u32, clip: ResidentPcm) -> bool {
        let Some(index) = self.sounds.iter().position(|s| {
            s.owner == Some(owner)
                && s.handle == handle
                && !s.stopping
                && matches!(s.state, State::Playing(_))
        }) else {
            return false;
        };
        let sound = &mut self.sounds[index];
        sound.age = 0;
        // The channels can differ, so the first gains apply without the ramp.
        sound.gains = RampedGains::default();
        sound.filters = Default::default();
        let gain = sound.gain;
        self.start(index, clip, gain);
        true
    }

    /// End a playlist sound that cannot continue, as a sample that ended.
    pub fn end_restart(&mut self, handle: u32) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.handle == handle && matches!(s.state, State::Restarting))
        else {
            return false;
        };
        sound.state = State::CompletionPending;
        self.completions.push_back(handle);
        self.end_group(handle);
        true
    }

    /// A sample that ended by itself: a playlist sound waits for its next
    /// sample and stays; any other sound is done.
    fn sample_ended(sound: &mut Sound, restarts: &mut VecDeque<u32>) -> bool {
        if sound.playlist {
            sound.state = State::Restarting;
            restarts.push_back(sound.handle);
            return true;
        }
        false
    }

    /// Start the waiting voices the listener has come within range of, and
    /// fail those that waited five seconds.
    fn start_waiting(&mut self) {
        for index in 0..self.sounds.len() {
            let sound = &mut self.sounds[index];
            let State::Waiting { waited, .. } = sound.state else {
                continue;
            };
            let in_range = match (self.listener, &sound.spatial, sound.effect_position) {
                (Some(listener), Some(spatial), Some(position)) => {
                    !spatial.culls(listener.distance(position))
                }
                _ => true,
            };
            if !in_range {
                if waited >= WAIT_FRAMES {
                    sound.state = State::CompletionPending;
                    self.completions.push_back(sound.handle);
                }
                continue;
            }
            let State::Waiting { clip, gain, .. } =
                std::mem::replace(&mut sound.state, State::Reserved)
            else {
                continue;
            };
            let (owner, handle) = (sound.owner, sound.handle);
            let (spatial, position) = (sound.spatial.clone(), sound.effect_position);
            let priority = match (self.listener, spatial.as_ref(), position) {
                (Some(listener), Some(spatial), Some(position)) => {
                    spatial.priority(gain, listener.distance(position))
                }
                _ => gain,
            };
            let out_of_range = spatial.as_ref().is_some_and(|spatial| spatial.out_of_range);
            if self.admit(index, priority, out_of_range) {
                self.start(index, clip, gain);
            } else {
                self.submit_unavailable_for(owner, handle);
            }
        }
    }

    /// Voice admission for the reserved sound at `index`. A virtual voice
    /// always starts. Otherwise two counts are taken over the sounding
    /// voices of every owner: voices of the same event, and voices of the
    /// same type. When both are below their limits the voice starts, and so
    /// does a voice allowed to start out of range. Past a limit a blocking
    /// event is refused. Any other mode stops one sounding voice whose
    /// priority does not exceed the new one and that is not virtual; when
    /// the event is full it must be of the same event, when the type is
    /// full of the same type. Walking the voices in start order, a voice at
    /// least as old as the current pick replaces it, and so does a younger
    /// one of lower priority. Without such a voice the start is refused. A
    /// stopped voice completes as a stopped play does.
    fn admit(&mut self, index: usize, priority: f32, out_of_range: bool) -> bool {
        if self.disabled(index) {
            return false;
        }
        let sound = &mut self.sounds[index];
        sound.priority = priority;
        sound.age = 0;
        let Some(polyphony) = sound.polyphony else {
            return true;
        };
        if polyphony.virtual_voice {
            return true;
        }
        let event = sound.event.clone();
        let limited = |s: &Sound| matches!(s.state, State::Playing(_)) && s.polyphony.is_some();
        let same_event = |s: &Sound| s.event.eq_ignore_ascii_case(&event);
        let same_type = |s: &Sound| {
            s.polyphony
                .is_some_and(|p| p.sound_type == polyphony.sound_type)
        };
        let event_full = self
            .sounds
            .iter()
            .filter(|s| limited(s) && same_event(s))
            .count()
            >= polyphony.limit as usize;
        let type_full = self
            .sounds
            .iter()
            .filter(|s| limited(s) && same_type(s))
            .count()
            >= polyphony.type_limit as usize;
        if !(event_full || type_full) || out_of_range {
            return true;
        }
        if !polyphony.steal {
            return false;
        }
        let mut victim = None;
        let (mut best_age, mut best_priority) = (0, priority);
        for s in self.sounds.iter().filter(|s| limited(s)) {
            if s.polyphony.is_some_and(|p| p.virtual_voice)
                || s.priority > priority
                || (event_full && !same_event(s))
                || (type_full && !same_type(s))
            {
                continue;
            }
            if s.age >= best_age || s.priority < best_priority {
                victim = Some(s.handle);
                best_age = s.age;
                best_priority = s.priority;
            }
        }
        // A stolen voice stops at once, without its fade-out.
        match victim.and_then(|handle| self.sounds.iter().position(|s| s.handle == handle)) {
            Some(index) => {
                self.stop_now(index);
                true
            }
            None => false,
        }
    }

    /// Move every positional sound of an object.
    pub fn place_owner(&mut self, owner: u64, position: [f32; 3]) {
        if !position.iter().all(|x| x.is_finite()) {
            return;
        }
        for sound in &mut self.sounds {
            if sound.owner == Some(owner) && sound.spatial.is_some() {
                sound.effect_position = Some(position);
            }
        }
    }

    /// Release a sounding effect for the authored duration, or stop immediately.
    pub fn stop_effect(&mut self, handle: u32, release_frames: u64) {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.handle == handle && s.owner.is_none())
        else {
            return;
        };
        if release_frames == 0 {
            self.stop_handle(handle);
        } else if let State::Playing(voice) = &mut sound.state {
            voice.release(release_frames);
        }
    }

    /// Move the emitter of one active effect in the native audio coordinate system.
    pub fn move_effect(&mut self, handle: u32, position: [f32; 3]) {
        if let Some(source) = self
            .sounds
            .iter_mut()
            .find(|s| s.handle == handle && matches!(s.state, State::Playing(_)))
            .and_then(|s| s.effect_position.as_mut())
        {
            *source = position;
        }
    }

    /// Current position of a visual effect's voice, available to the scene mixer.
    pub fn effect_position(&self, handle: u32) -> Option<[f32; 3]> {
        self.sounds
            .iter()
            .find(|s| s.handle == handle)?
            .effect_position
    }

    /// Events awaiting submission, in insertion order for this object.
    pub fn pending(&self, owner: u64) -> impl Iterator<Item = (u32, &str)> {
        self.sounds
            .iter()
            .filter(move |s| {
                s.owner == Some(owner) && !s.persistent && matches!(s.state, State::Reserved)
            })
            .map(|s| (s.handle, s.saved_name.as_str()))
    }

    /// Stop the ordinary events of an object that has left the active scene.
    pub fn deactivate(&mut self, owner: u64) {
        self.stop_owned(owner, |sound| !sound.persistent);
    }

    /// Queue retained events on the component's transition back to active.
    /// The caller resolves each pending event again using its original ID.
    /// An event stopped after its voice had ended has no name any more; its
    /// record is dropped and its ID returned. A loop still fading out stays
    /// silent until the object leaves and returns once more, as the original
    /// ignores a start under the ID of a sounding loop.
    pub fn reactivate(&mut self, owner: u64) {
        self.sounds.retain(|s| {
            let stopped = s.owner == Some(owner)
                && s.saved_name.is_empty()
                && matches!(s.state, State::Finished);
            if stopped {
                self.ids.put(s.handle);
            }
            !stopped
        });
        for sound in &mut self.sounds {
            if sound.owner == Some(owner)
                && sound.retain_on_finish
                && !sound.persistent
                && matches!(sound.state, State::Finished)
            {
                sound.state = State::Reserved;
            }
        }
    }

    fn submit(&mut self, owner: Option<u64>, handle: u32, state: State) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.state = state;
        true
    }

    /// Mark a reserved sound as started while the samples of its event are
    /// still being read. It counts as active, and a stop completes it.
    pub fn await_samples(&mut self, handle: u32) -> bool {
        self.change(handle, |s| matches!(s, State::Reserved), State::Reading)
    }

    /// Take a sound back from [`Self::await_samples`], so that it can be
    /// played. `false` when it was stopped meanwhile.
    pub fn end_await(&mut self, handle: u32) -> bool {
        self.change(handle, |s| matches!(s, State::Reading), State::Reserved)
    }

    fn change(&mut self, handle: u32, from: fn(&State) -> bool, to: State) -> bool {
        let mut sounds = self.sounds.iter_mut();
        let Some(sound) = sounds.find(|s| s.handle == handle && from(&s.state)) else {
            return false;
        };
        sound.state = to;
        true
    }

    /// Submit a play for an event whose resource lookup returned a deletion.
    /// Its ID remains outstanding until the completion or stop arrives.
    pub fn submit_unavailable(&mut self, owner: u64, handle: u32) -> bool {
        self.submit_unavailable_for(Some(owner), handle)
    }

    /// [`Self::submit_unavailable`] for a positioned script sound.
    pub fn submit_positioned_unavailable(&mut self, handle: u32) -> bool {
        self.submit_unavailable_for(None, handle)
    }

    fn submit_unavailable_for(&mut self, owner: Option<u64>, handle: u32) -> bool {
        if !self.submit(owner, handle, State::CompletionPending) {
            return false;
        }
        self.completions.push_back(handle);
        true
    }

    /// Start a decoded 48 kHz mono clip using its resolved repeat mode.
    pub fn play_reserved(&mut self, owner: u64, handle: u32, clip: Clip, looping: bool) -> bool {
        if let Some(index) = self
            .sounds
            .iter()
            .position(|s| s.handle == handle && s.owner == Some(owner))
        {
            if self.disabled(index) {
                return self.submit_unavailable(owner, handle);
            }
        }
        self.submit(
            Some(owner),
            handle,
            State::Playing(Voice::pcm16(clip, looping)),
        )
    }

    /// Start shared native-rate PCM on the object's existing handle.
    /// A voice past its event's voice limit completes instead.
    pub fn play_resident(&mut self, owner: u64, handle: u32, clip: ResidentPcm, gain: f32) -> bool {
        if !gain.is_finite() {
            return false;
        }
        let Some(index) = self.sounds.iter().position(|s| {
            s.owner == Some(owner) && s.handle == handle && matches!(s.state, State::Reserved)
        }) else {
            return false;
        };
        if !self.admit(index, gain, false) {
            return self.submit_unavailable(owner, handle);
        }
        self.start(index, clip, gain);
        true
    }

    /// Handle object notification 0x03A129EE. An ordinary retained event keeps its ID.
    pub fn complete(&mut self, handle: u32) -> bool {
        let Some(index) = self.sounds.iter().position(|s| s.handle == handle) else {
            return false;
        };
        self.completions.retain(|&pending| pending != handle);
        self.finished.push((handle, self.sounds[index].owner));
        if !self.sounds[index].finish() {
            self.sounds.remove(index);
            self.ids.put(handle);
        }
        true
    }

    /// Stop an active sound by its global mixer ID.
    pub fn stop_handle(&mut self, handle: u32) -> bool {
        let Some(index) = self.sounds.iter().position(|s| s.handle == handle) else {
            return false;
        };
        self.stop_index(index);
        true
    }

    /// Stop a sounding or joined sound as its script does. A started,
    /// unpaused voice whose event has a fade-out fades and completes at the
    /// end of the fade; a further stop meanwhile does nothing. Any other
    /// voice stops at once.
    fn stop_index(&mut self, index: usize) {
        if !self.fade_out(index) {
            self.stop_now(index);
        }
    }

    /// Whether the voice is fading out or starts to: a sounding, unpaused
    /// voice whose event has a fade-out releases over it.
    fn fade_out(&mut self, index: usize) -> bool {
        let sound = &mut self.sounds[index];
        if sound.stopping {
            return true;
        }
        if let (State::Playing(voice), false, Some(release)) =
            (&mut sound.state, sound.paused, sound.envelope.release)
        {
            if release > 0 {
                voice.release(release);
                sound.stopping = true;
                return true;
            }
        }
        false
    }

    /// Stop at once; a group voice passes to the latest joined instance.
    /// A script sound not started yet, a voice waiting for the listener and
    /// one waiting for its samples end too; an object's reserved event stays for its component.
    fn stop_now(&mut self, index: usize) {
        self.sounds[index].stopping = false;
        match self.sounds[index].state {
            State::Reserved if self.sounds[index].owner.is_none() => {
                self.complete_later(index);
            }
            State::Reading | State::Waiting { .. } => self.complete_later(index),
            State::Playing(_) => {
                if !self.hand_on(index) {
                    self.complete_later(index);
                }
            }
            State::Joined => {
                self.sounds[index].parent = None;
                self.complete_later(index);
            }
            _ => {}
        }
    }

    fn complete_later(&mut self, index: usize) {
        let sound = &mut self.sounds[index];
        sound.state = State::CompletionPending;
        self.completions.push_back(sound.handle);
    }

    /// Cancel an owner's reserved or playing instance.
    pub fn stop(&mut self, owner: u64, handle: u32) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.handle == handle && s.owner == Some(owner))
        else {
            return false;
        };
        sound.event.clear();
        sound.saved_name.clear();
        if matches!(sound.state, State::Reserved) {
            return self.complete(handle);
        }
        self.stop_handle(handle)
    }

    /// Stop one sound, or every sound, of an owner outside the active
    /// scene. A sound without a voice completes at once and is dropped, even
    /// when its last voice had already ended.
    pub fn stop_inactive(&mut self, owner: u64, handle: Option<u32>) {
        let handles: Vec<u32> = self
            .sounds
            .iter()
            .filter(|s| s.owner == Some(owner) && handle.map_or(true, |h| h == s.handle))
            .map(|s| s.handle)
            .collect();
        for handle in handles {
            self.stop(owner, handle);
            if self
                .sounds
                .iter()
                .any(|s| s.handle == handle && matches!(s.state, State::Finished))
            {
                self.complete(handle);
            }
        }
    }

    /// Stop an active owner's voices without clearing the saved event names.
    pub fn stop_all(&mut self, owner: u64) {
        self.stop_owned(owner, |_| true);
    }

    /// `Audio_MuteAllObjectSoundsImpl`: mute or unmute every sound of the
    /// object, fading over [`MIX_FADE`], and remember the choice for the
    /// object's later script sounds (see [`Self::start_muted`]).
    pub fn mute_owner(&mut self, owner: u64, mute: bool) {
        for sound in self.sounds.iter_mut().filter(|s| s.owner == Some(owner)) {
            sound.mix.mute.open(!mute);
        }
        if mute {
            self.muted_owners.insert(owner);
        } else {
            self.muted_owners.remove(&owner);
        }
    }

    /// Silence a reserved object sound from its start when the script has
    /// muted its owner. Answers whether it did.
    pub fn start_muted(&mut self, owner: u64, handle: u32) -> bool {
        if !self.muted_owners.contains(&owner) {
            return false;
        }
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == Some(owner) && s.handle == handle)
        else {
            return false;
        };
        sound.mix.mute.shut();
        true
    }

    /// Destroy an Audio component: each of its sounds completes once, in
    /// the order they were started, whatever its voice does, and returns
    /// its ID.
    pub fn remove_owner(&mut self, owner: u64) {
        self.muted_owners.remove(&owner);
        for index in 0..self.sounds.len() {
            if self.sounds[index].owner == Some(owner)
                && matches!(self.sounds[index].state, State::Playing(_))
                && !self.hand_on(index)
            {
                // The removed object's voices stop as its script would stop
                // them: each fades out over its own fade-out, untracked.
                let sound = &mut self.sounds[index];
                if let (State::Playing(voice), false, Some(release)) =
                    (&mut sound.state, sound.paused, sound.envelope.release)
                {
                    if release > 0 {
                        if !sound.stopping {
                            voice.release(release);
                        }
                        let State::Playing(voice) =
                            std::mem::replace(&mut sound.state, State::Finished)
                        else {
                            continue;
                        };
                        self.tails.push(Tail {
                            voice,
                            gains: sound.gains.current(),
                            filters: sound.filters.clone(),
                            effects: sound.effects.clone(),
                        });
                    }
                }
            }
        }
        self.sounds.retain(|s| {
            if s.owner != Some(owner) {
                return true;
            }
            self.finished.push((s.handle, s.owner));
            self.ids.put(s.handle);
            self.completions.retain(|&pending| pending != s.handle);
            false
        });
    }

    /// Dispatch completion after the mixer consumes a failed play or a stopped voice.
    pub fn process_completions(&mut self) {
        while let Some(handle) = self.completions.pop_front() {
            self.complete(handle);
        }
    }

    /// Declare the mix groups of a reserved sound's event.
    pub fn set_groups(&mut self, owner: Option<u64>, handle: u32, groups: Vec<u32>) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        for &group in &groups {
            self.groups.entry(group).or_default();
        }
        sound.mix.groups = groups;
        true
    }

    /// Declare the effects of a reserved sound's voice.
    pub fn set_effects(&mut self, owner: Option<u64>, handle: u32, effects: VoiceEffects) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.effect_settings = Some(effects);
        true
    }

    /// Shift a reserved sound's voice in pitch at its own length (the time
    /// stretch of the voice template), `0.5..=2`.
    pub fn set_shift(&mut self, owner: Option<u64>, handle: u32, shift: f32) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.shift = (0.5..=2.).contains(&shift).then_some(shift);
        true
    }

    /// Declare the event's pitch ratio of a reserved sound.
    pub fn set_event_pitch(&mut self, owner: Option<u64>, handle: u32, pitch: f32) -> bool {
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        else {
            return false;
        };
        sound.event_pitch = pitch;
        true
    }

    /// Mark an event as one the mixer can hold across group disabling.
    pub fn set_continuing(&mut self, owner: Option<u64>, handle: u32) {
        if let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|s| s.owner == owner && s.handle == handle && matches!(s.state, State::Reserved))
        {
            sound.mix.continuing = true;
        }
    }

    fn disabled(&self, index: usize) -> bool {
        self.sounds[index]
            .mix
            .groups
            .iter()
            .any(|key| self.groups.get(key).is_some_and(|g| g.disabled))
    }

    /// Disabling a group prevents new plays. In-flight loops and playlists
    /// pause under a separate reason, independent of script pause counts.
    pub fn enable_group(&mut self, group: u32, enable: bool) {
        self.groups.entry(group).or_default().disabled = !enable;
    }

    /// Create a mix group (the mixer's system groups) with unit factors.
    pub fn add_group(&mut self, group: u32) {
        self.groups.entry(group).or_default();
    }

    /// Set a script property (`Audio_SetSoundPropertyImpl`) on the voice
    /// with the ID, or else on the mix group with the hash. A voice keeps
    /// one script value per factor, which multiplies with its event's and
    /// its groups'; a group's value replaces the group's factor, and a
    /// group forwards `muted` to its voices. Unknown targets and keys
    /// change nothing.
    pub fn set_property(&mut self, target: u32, key: u32, value: f32) {
        if let Some(sound) = self.sounds.iter_mut().find(|s| s.handle == target) {
            match key {
                property::GAIN if value.is_finite() => sound.mix.gain = Some(value),
                property::PITCH if value.is_finite() => sound.mix.pitch = Some(value),
                property::MUTED => sound.mix.mute.open(value != 1.),
                property::PAUSE => {
                    sound.mix.pauses = if value != 0. {
                        sound.mix.pauses.saturating_add(1)
                    } else {
                        sound.mix.pauses.saturating_sub(1)
                    }
                }
                _ => {}
            }
            return;
        }
        if !self.groups.contains_key(&target) {
            return;
        }
        match key {
            property::GAIN | property::PITCH if !value.is_finite() => {}
            property::GAIN => self.groups.get_mut(&target).unwrap().gain = value,
            property::PITCH => self.groups.get_mut(&target).unwrap().pitch = value,
            property::PAUSE => self.pause_group(target, value != 0.),
            property::MUTED => {
                for sound in &mut self.sounds {
                    if sound.mix.groups.contains(&target) {
                        sound.mix.mute.open(value != 1.);
                    }
                }
            }
            _ => {}
        }
    }

    /// `Audio_PauseGroupImpl`: add or take away one pause of the group.
    /// Its voices fade out over [`MIX_FADE`] and hold while any pause of
    /// theirs remains; new voices in the group start held.
    pub fn pause_group(&mut self, group: u32, pause: bool) {
        let Some(group) = self.groups.get_mut(&group) else {
            return;
        };
        group.pauses = if pause {
            group.pauses.saturating_add(1)
        } else {
            group.pauses.saturating_sub(1)
        };
    }

    /// `Audio_StopGroupImpl`: stop every voice of the group that is not
    /// stopping yet, at once when `hard` and otherwise as a script stop
    /// (with the event's fade-out). Each completes as usual.
    pub fn stop_group(&mut self, group: u32, hard: bool) {
        let handles: Vec<u32> = self
            .sounds
            .iter()
            .filter(|s| s.mix.groups.contains(&group) && !s.stopping)
            .filter(|s| matches!(s.state, State::Reading | State::Playing(_) | State::Joined))
            .map(|s| s.handle)
            .collect();
        for handle in handles {
            let Some(index) = self.sounds.iter().position(|s| s.handle == handle) else {
                continue;
            };
            if hard {
                self.stop_now(index);
            } else {
                self.stop_index(index);
            }
        }
    }

    /// The product of the script's and the groups' gain factors of a voice,
    /// and whether a pause of its own or of a group holds it.
    fn mix_factors(groups: &HashMap<u32, Group>, mix: &Mix) -> (f32, bool) {
        let mut gain = mix.gain.unwrap_or(1.);
        let mut paused = mix.pauses > 0;
        for group in mix.groups.iter().filter_map(|id| groups.get(id)) {
            gain *= group.gain;
            paused |= group.pauses > 0 || (group.disabled && mix.continuing);
        }
        (gain, paused)
    }

    /// The playback pitch of a voice: its event's, the script's and every
    /// group's ratio multiplied.
    fn mix_pitch(groups: &HashMap<u32, Group>, mix: &Mix, event: f32) -> f32 {
        mix.groups
            .iter()
            .filter_map(|id| groups.get(id))
            .fold(event * mix.pitch.unwrap_or(1.), |pitch, group| {
                pitch * group.pitch
            })
    }

    /// The sounds that completed since the last call, with their owners,
    /// in the order they completed. A playlist moving to its next sample
    /// does not complete.
    pub fn take_finished(&mut self) -> Vec<(u32, Option<u64>)> {
        std::mem::take(&mut self.finished)
    }

    /// The completions [`Self::take_finished`] would return.
    pub fn finished(&self) -> &[(u32, Option<u64>)] {
        &self.finished
    }

    /// Take only the earliest completion.
    pub fn take_first_finished(&mut self) -> Option<(u32, Option<u64>)> {
        (!self.finished.is_empty()).then(|| self.finished.remove(0))
    }

    /// [`Self::take_finished`] for the sounds of these owners only.
    pub fn take_finished_of(&mut self, owners: &[u64]) -> Vec<(u32, Option<u64>)> {
        let (taken, kept) = std::mem::take(&mut self.finished)
            .into_iter()
            .partition(|(_, owner)| owner.is_some_and(|owner| owners.contains(&owner)));
        self.finished = kept;
        taken
    }

    /// Advance the same 48 kHz clock as render without opening an audio device.
    pub fn advance_frames(&mut self, frames: u64) {
        self.process_completions();
        self.fade_early();
        self.tails
            .retain_mut(|tail| tail.voice.advance(frames).is_none());
        let mut complete = Vec::new();
        for sound in &mut self.sounds {
            match &mut sound.state {
                State::Playing(_) if sound.paused || sound.mix.held() => {}
                State::Playing(voice) => {
                    sound.mix.advance(frames);
                    sound.age = sound.age.saturating_add(frames);
                    if let Some(offset) = voice.advance(frames) {
                        complete.push((offset, sound.handle));
                    }
                }
                State::Waiting { waited, .. } => *waited = waited.saturating_add(frames),
                _ => {}
            }
        }
        complete.sort_by_key(|&(offset, _)| offset);
        for (_, handle) in complete {
            if let Some(index) = self.sounds.iter().position(|s| s.handle == handle) {
                if self.sounds[index].stopping {
                    self.finish_stop(index);
                    continue;
                }
            }
            if let Some(sound) = self.sounds.iter_mut().find(|s| s.handle == handle) {
                if Self::sample_ended(sound, &mut self.restarts) {
                    continue;
                }
            }
            self.end_group(handle);
            self.complete(handle);
        }
        self.start_waiting();
    }

    /// Select the mixer layout (`Config.AudioOutputMode`). Voices keep
    /// their state; their gains move to the new layout on the next mix.
    pub fn set_output_mode(&mut self, mode: OutputMode) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        self.panners = panners(mode);
        self.frame = vec![0.; mode.channels()];
        for sound in &mut self.sounds {
            sound.gains = RampedGains::default();
        }
    }

    /// The mixer layout.
    pub fn output_mode(&self) -> OutputMode {
        self.mode
    }

    /// Mute all commands, including music and existing tails, without changing
    /// group gains, per-object mute state or playback positions.
    pub fn set_output_muted(&mut self, muted: bool) {
        self.output_muted = muted;
    }

    /// Mix into a 48 kHz stereo buffer. In a multichannel layout the mix is
    /// folded down as the PC output stage does (see [`fold_to_stereo`]).
    pub fn render(&mut self, output: &mut [[f32; 2]]) {
        let mode = self.mode;
        let mut frame = std::mem::take(&mut self.frame);
        self.update_gains();
        for out in output {
            frame.fill(0.);
            self.mix_frame(&mut frame);
            if self.output_muted {
                continue;
            }
            let [l, r] = fold_to_stereo(mode, &frame);
            out[0] += l;
            out[1] += r;
        }
        self.frame = frame;
    }

    /// Mix into an interleaved 48 kHz buffer in the layout's channel order
    /// ([`OutputMode::labels`]). A trailing partial frame is left untouched.
    pub fn render_interleaved(&mut self, output: &mut [f32]) {
        let channels = self.mode.channels();
        self.update_gains();
        if self.output_muted {
            let mut discard = std::mem::take(&mut self.frame);
            for _ in output.chunks_exact(channels) {
                discard.fill(0.);
                self.mix_frame(&mut discard);
            }
            self.frame = discard;
            return;
        }
        for frame in output.chunks_exact_mut(channels) {
            self.mix_frame(frame);
        }
    }

    /// Positional voices take their level, pan and filters from the
    /// listener once per call; a changed gain ramps over 64 frames. The
    /// others are converted to the layout as the send does. Each source
    /// channel is an input of the panner (or of the conversion).
    fn update_gains(&mut self) {
        self.process_completions();
        self.fade_early();
        self.start_waiting();
        let groups = self.group_sources();
        let mut cut = Vec::new();
        let listener = self.listener;
        let (mode, panners, inputs_of) = (self.mode, &self.panners, &self.inputs);
        let mix_groups = &self.groups;
        let outputs = mode.channels();
        for sound in &mut self.sounds {
            let (factor, paused) = Self::mix_factors(mix_groups, &sound.mix);
            if let State::Playing(voice) = &mut sound.state {
                voice.set_pitch(Self::mix_pitch(mix_groups, &sound.mix, sound.event_pitch));
            }
            sound.mix.pause.open(!paused);
            // A voice that starts in a paused group starts held.
            if paused && sound.age == 0 {
                sound.mix.pause.shut();
            }
            // Every instance of a group runs the same primitives on the same
            // inputs, so the group's weighted gain scales by the same factor.
            let shaped: f32 = sound
                .primitives
                .iter()
                .map(|primitive| primitive.value(inputs_of))
                .product();
            let inputs = match &sound.state {
                State::Playing(voice) => voice.channels(),
                _ => 1,
            };
            let positional = match (listener, &sound.spatial, sound.effect_position) {
                (Some(listener), Some(spatial), Some(source)) => Some((listener, spatial, source)),
                _ => None,
            };
            // A group voice sounds from the weighted centre of its instances.
            let group = positional.and_then(|(listener, spatial, source)| {
                let joined = groups.get(&sound.handle)?;
                Some(group_mix(listener, spatial, (source, sound.gain), joined))
            });
            let target = match (positional, &panners[inputs]) {
                (Some((listener, spatial, source)), Some(panner)) => {
                    let (source, level) = match group {
                        Some(Some((centre, volume))) => {
                            let level = if sound.gain > 0. {
                                volume / sound.gain
                            } else {
                                0.
                            };
                            (centre, Some(level))
                        }
                        Some(None) => (source, Some(0.)),
                        None => (source, None),
                    };
                    let distance = listener.distance(source);
                    for filters in &mut sound.filters[..inputs] {
                        filters.update(spatial, distance);
                    }
                    let level = level.unwrap_or_else(|| spatial.attenuation(distance)) * shaped;
                    // An inaudible voice is held when it may sound out of
                    // range (looped or playlist events) and cut otherwise.
                    let audible = level * sound.gain >= INAUDIBLE;
                    let was_paused = sound.paused;
                    sound.paused = !audible && spatial.out_of_range;
                    // A held voice that sounds again wakes with its new
                    // gains at once, as on its first block.
                    if was_paused && !sound.paused {
                        sound.gains = RampedGains::default();
                    }
                    if !audible && !spatial.out_of_range && matches!(sound.state, State::Playing(_))
                    {
                        cut.push(sound.handle);
                    }
                    let gains = panner.gains(&listener.pan(spatial, source, inputs));
                    gains.map(|row| row.map(|g| g * level * factor))
                }
                // A voice without the panner reaches the mixer through the
                // channel conversion of its send.
                _ => rechannel(inputs, mode).map(|row| row.map(|g| g * shaped * factor)),
            };
            debug_assert!(target
                .iter()
                .all(|row| row[outputs..].iter().all(|g| *g == 0.)));
            sound.gains.set(target);
        }
        for handle in cut {
            if let Some(index) = self.sounds.iter().position(|s| s.handle == handle) {
                self.cut_index(index);
            }
        }
    }

    /// Stop a voice that fell silent and may not sound out of range. A
    /// sounding voice whose event has a fade-out fades unheard and completes
    /// at the end of the fade; any other completes at once, ending its
    /// group. The rest of the sample is not waited for.
    fn cut_index(&mut self, index: usize) {
        if self.fade_out(index) {
            return;
        }
        let sound = &mut self.sounds[index];
        let handle = sound.handle;
        if matches!(sound.state, State::Playing(_)) {
            sound.state = State::CompletionPending;
            self.completions.push_back(handle);
        }
        self.end_group(handle);
    }

    /// Positions and gains of the instances joined to each group voice.
    fn group_sources(&self) -> std::collections::HashMap<u32, Vec<([f32; 3], f32)>> {
        let mut groups: std::collections::HashMap<u32, Vec<_>> = Default::default();
        for sound in &self.sounds {
            if let (Some(parent), State::Joined, Some(position)) =
                (sound.parent, &sound.state, sound.effect_position)
            {
                groups
                    .entry(parent)
                    .or_default()
                    .push((position, sound.gain));
            }
        }
        groups
    }

    fn mix_frame(&mut self, frame: &mut [f32]) {
        let mut stopped = Vec::new();
        self.tails.retain_mut(|tail| {
            let send = tail.effects.send_level();
            for (channel, row) in tail.gains.iter().enumerate().take(tail.voice.channels()) {
                let sample = tail.filters[channel].process(tail.voice.current(channel));
                let sample = tail.effects.process(channel, sample) * send;
                for (out, gain) in frame.iter_mut().zip(row) {
                    *out += sample * gain;
                }
            }
            tail.effects.advance();
            tail.voice.advance(1).is_none()
        });
        let mut ended = Vec::new();
        let restarts = &mut self.restarts;
        let finished = &mut self.finished;
        self.sounds.retain_mut(|s| {
            if let State::Waiting { waited, .. } = &mut s.state {
                *waited += 1;
            }
            if s.paused || s.mix.held() {
                return true;
            }
            let State::Playing(voice) = &mut s.state else {
                return true;
            };
            if let Some(settings) = s.effect_settings.take() {
                s.effects = Effects::new(settings, voice.channels());
                if let Some(cutoff) = settings.lowpass.filter(|hz| hz.is_finite()) {
                    for filters in &mut s.filters {
                        filters.set_base_lowpass(cutoff);
                    }
                }
            }
            let gains = s.gains.current();
            let level = s.mix.level() * s.effects.send_level();
            s.mix.advance(1);
            for (channel, row) in gains.iter().enumerate().take(voice.channels()) {
                let sample = s.filters[channel].process(voice.current(channel));
                let sample = s.effects.process(channel, sample) * level;
                for (out, gain) in frame.iter_mut().zip(row) {
                    *out += sample * gain;
                }
            }
            s.effects.advance();
            s.gains.advance();
            s.age += 1;
            if voice.advance(1).is_none() {
                return true;
            }
            if s.stopping {
                stopped.push(s.handle);
                return true;
            }
            if Self::sample_ended(s, restarts) {
                return true;
            }
            ended.push(s.handle);
            finished.push((s.handle, s.owner));
            if s.finish() {
                return true;
            }
            self.ids.put(s.handle);
            false
        });
        for handle in ended {
            self.end_group(handle);
        }
        for handle in stopped {
            if let Some(index) = self.sounds.iter().position(|s| s.handle == handle) {
                self.finish_stop(index);
            }
        }
    }

    /// The fade-out of a script stop ended (or the sample did meanwhile):
    /// the sound completes, or a group voice passes on at full level.
    fn finish_stop(&mut self, index: usize) {
        if let State::Playing(voice) = &mut self.sounds[index].state {
            voice.clear_ramp();
        }
        self.stop_now(index);
    }
}

/// Where a group voice sounds and how loud: each instance within the
/// voice's range weighs `1 / ((d / a)² + 1e-12)`, with `d` its distance to
/// the listener and `a` its attenuation at that distance times its gain.
/// The voice sits at the weighted centre, at the weighted gain times the
/// attenuation of the nearest instance. `None` when no instance is in range.
fn group_mix(
    listener: Listener,
    spatial: &Spatial,
    own: ([f32; 3], f32),
    joined: &[([f32; 3], f32)],
) -> Option<([f32; 3], f32)> {
    let mut weights = 0.;
    let mut centre = [0.; 3];
    let mut gain = 0.;
    let mut nearest: Option<f32> = None;
    for &(position, instance_gain) in std::iter::once(&own).chain(joined) {
        let distance = listener.distance(position);
        if distance > spatial.max_distance {
            continue;
        }
        let reach = spatial.attenuation(distance) * instance_gain;
        let ratio = if reach > 0. {
            distance / reach
        } else {
            f32::INFINITY
        };
        let weight = 1. / (ratio * ratio + 1e-12);
        weights += weight;
        for axis in 0..3 {
            centre[axis] += weight * position[axis];
        }
        gain += weight * instance_gain;
        nearest = Some(nearest.map_or(distance, |nearest: f32| nearest.min(distance)));
    }
    let nearest = nearest?;
    if weights <= 0. || !weights.is_finite() {
        return Some((own.0, 0.));
    }
    Some((
        centre.map(|value| value / weights),
        gain / weights * spatial.attenuation(nearest),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener() -> Listener {
        Listener {
            position: [0.; 3],
            right: [1., 0., 0.],
            forward: [0., 0., 1.],
        }
    }

    #[test]
    fn a_replaced_clip_keeps_what_was_set_for_its_sound() {
        let clip = |level, looping: Option<usize>| {
            ResidentPcm::new(vec![level; 100].into(), 48_000, looping).unwrap()
        };
        let heard = |s: &mut ObjectSounds| {
            let mut out = [[0f32; 2]; 60];
            s.render(&mut out);
            out.iter().any(|frame| frame[0] != 0.)
        };
        let mut s = ObjectSounds::default();
        let id = s.reserve_event(7, "video", true);
        assert!(s.play_resident(7, id, clip(0., Some(0)), 1.));
        assert!(!heard(&mut s));
        s.set_property(id, property::PAUSE, 1.);
        // A pause fades before it holds the voice.
        heard(&mut s);
        s.advance_frames(MIX_FADE);
        assert!(s.replace_clip(7, id, clip(0.5, None)));
        s.advance_frames(1_000);
        assert!(!heard(&mut s) && s.is_active(id));
        s.set_property(id, property::PAUSE, 0.);
        assert!(heard(&mut s));
        // It played from its beginning, which only now comes to its end.
        assert!(s.is_active(id));
        assert!(!heard(&mut s) || !s.is_active(id));

        assert!(!s.replace_clip(8, id, clip(0.5, None)));
        let stopped = s.reserve_event(7, "video", true);
        assert!(s.play_resident(7, stopped, clip(0., Some(0)), 1.));
        s.stop(7, stopped);
        assert!(!s.replace_clip(7, stopped, clip(0.5, None)));
    }

    #[test]
    fn disabled_groups_refuse_new_plays_and_hold_only_continuing_events() {
        let mut s = ObjectSounds::default();
        let clip = ResidentPcm::new(vec![0.2; 400].into(), 48000, None).unwrap();
        for i in 0..2 {
            let h = s.reserve_event(7, if i == 0 { "a" } else { "b" }, false);
            assert!(s.set_groups(Some(7), h, vec![77]));
            if i == 0 {
                s.set_continuing(Some(7), h);
            }
            assert!(s.play_resident(7, h, clip.clone(), 1.));
        }
        s.enable_group(77, false);
        assert!(ObjectSounds::mix_factors(&s.groups, &s.sounds[0].mix).1);
        assert!(!ObjectSounds::mix_factors(&s.groups, &s.sounds[1].mix).1);
        let h = s.reserve_event(8, "c", false);
        s.set_groups(Some(8), h, vec![77]);
        assert!(s.play_resident(8, h, clip, 1.));
        assert!(!s.is_active(h));
        s.pause_group(77, true);
        s.enable_group(77, true);
        assert!(ObjectSounds::mix_factors(&s.groups, &s.sounds[0].mix).1);
        s.pause_group(77, false);
        assert!(!ObjectSounds::mix_factors(&s.groups, &s.sounds[0].mix).1);
    }

    #[test]
    fn a_group_voice_sits_between_its_instances_and_follows_the_nearest() {
        let spatial = Spatial::new(1., 40., 1., false);
        // Two equal instances at the same distance meet in the middle.
        let (centre, volume) = group_mix(
            listener(),
            &spatial,
            ([4., 0., 0.], 1.),
            &[([-4., 0., 0.], 1.)],
        )
        .unwrap();
        assert!(centre.iter().all(|value| value.abs() < 1e-4), "{centre:?}");
        assert!((volume - spatial.attenuation(4.)).abs() < 1e-6);
        // A nearer instance pulls the centre and sets the level.
        let (centre, volume) = group_mix(
            listener(),
            &spatial,
            ([10., 0., 0.], 1.),
            &[([2., 0., 0.], 1.)],
        )
        .unwrap();
        assert!(centre[0] > 2. && centre[0] < 6., "{centre:?}");
        assert!((volume - spatial.attenuation(2.)).abs() < 1e-3);
        // Instances beyond the range do not count; with none in range the
        // voice is silent.
        let (centre, _) = group_mix(
            listener(),
            &spatial,
            ([2., 0., 0.], 1.),
            &[([90., 0., 0.], 1.)],
        )
        .unwrap();
        assert!((centre[0] - 2.).abs() < 1e-6);
        assert!(group_mix(listener(), &spatial, ([50., 0., 0.], 1.), &[]).is_none());
    }
}
