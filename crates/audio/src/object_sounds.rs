use std::collections::VecDeque;

use crate::{resident::Voice, Clip, ResidentMono};

const MIXER_HANDLES: u32 = 1000;
const OWNER_LIMIT: usize = 8;

/// Distance response of a positional voice, from its resolved audio tuning.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spatial {
    /// Distance up to which the voice keeps its full level.
    pub min_distance: f32,
    /// Distance beyond which a new voice is not started.
    pub max_distance: f32,
    /// Strength of the inverse-distance response; zero keeps the level constant.
    pub rolloff: f32,
    /// Starts the voice even when the listener is beyond `max_distance`.
    pub out_of_range: bool,
}

impl Spatial {
    /// TS3W 0x869A10: full level inside the near limit, then
    /// `1 / (rolloff * (distance / min - 1) + 1)` with no far clamp.
    pub fn attenuation(self, distance: f32) -> f32 {
        if self.min_distance > distance || self.rolloff == 0. {
            return 1.;
        }
        1. / (self.rolloff * (distance / self.min_distance - 1.) + 1.)
    }

    /// TS3W 0x8B7C7C: voice creation fails past the far limit.
    pub fn culls(self, distance: f32) -> bool {
        !self.out_of_range && distance > self.max_distance
    }

    fn valid(self) -> bool {
        self.min_distance.is_finite() && self.max_distance.is_finite() && self.rolloff.is_finite()
    }
}

/// Listener position and unit right direction, in the voices' coordinate system.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Listener {
    position: [f32; 3],
    right: [f32; 3],
}

impl Listener {
    fn distance(&self, source: [f32; 3]) -> f32 {
        let d: [f32; 3] = std::array::from_fn(|i| source[i] - self.position[i]);
        d.iter().map(|x| x * x).sum::<f32>().sqrt()
    }

    /// Stereo levels: the distance response and an equal-power pan by the
    /// source direction's component along the listener's right axis.
    fn channels(&self, spatial: Spatial, source: [f32; 3]) -> [f32; 2] {
        let d: [f32; 3] = std::array::from_fn(|i| source[i] - self.position[i]);
        let distance = self.distance(source);
        let pan = if distance > 0. {
            (d.iter().zip(self.right).map(|(a, b)| a * b).sum::<f32>() / distance).clamp(-1., 1.)
        } else {
            0.
        };
        let level = spatial.attenuation(distance);
        [
            level * ((1. - pan) * 0.5).sqrt(),
            level * ((1. + pan) * 0.5).sqrt(),
        ]
    }
}

struct Sound {
    owner: Option<u64>,
    effect_position: Option<[f32; 3]>,
    spatial: Option<Spatial>,
    channels: [f32; 2],
    handle: u32,
    event: String,
    retain_on_finish: bool,
    state: State,
}

enum State {
    Reserved,
    CompletionPending,
    Finished,
    Playing(Voice),
}

impl Sound {
    /// Object sounds and positioned script sounds take their IDs from the
    /// global pool; Swarm effects number their own voices above it.
    fn pooled(&self) -> bool {
        self.owner.is_some() || self.handle <= MIXER_HANDLES
    }

    fn finish(&mut self) -> bool {
        self.state = State::Finished;
        self.retain_on_finish && !self.event.is_empty()
    }
}

/// Session-wide object sound IDs and the owner records that refer to them.
pub struct ObjectSounds {
    free: VecDeque<u32>,
    next_effect: u32,
    completions: VecDeque<u32>,
    sounds: Vec<Sound>,
    listener: Option<Listener>,
}

impl Default for ObjectSounds {
    fn default() -> Self {
        Self {
            free: (1..=MIXER_HANDLES).collect(),
            next_effect: MIXER_HANDLES + 1,
            completions: VecDeque::new(),
            sounds: Vec::new(),
            listener: None,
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
        let Some(handle) = self.free.pop_front() else {
            return 0;
        };
        self.sounds.push(Sound {
            owner: Some(owner),
            effect_position: None,
            spatial: None,
            channels: [1.; 2],
            handle,
            event: name.into(),
            retain_on_finish,
            state: State::Reserved,
        });
        handle
    }

    /// Reserve a global ID for a script sound placed at a point
    /// (`Audio_StartSoundAtPositionImpl`), outside any object's limit.
    pub fn reserve_positioned(&mut self, name: &str, position: [f32; 3]) -> u32 {
        if !position.iter().all(|x| x.is_finite()) {
            return 0;
        }
        let Some(handle) = self.free.pop_front() else {
            return 0;
        };
        self.sounds.push(Sound {
            owner: None,
            effect_position: Some(position),
            spatial: None,
            channels: [1.; 2],
            handle,
            event: name.into(),
            retain_on_finish: false,
            state: State::Reserved,
        });
        handle
    }

    /// A visual effect owns its voice directly, outside object audio component limits.
    pub fn play_effect(
        &mut self,
        clip: ResidentMono,
        gain: f32,
        attack_frames: u64,
        position: [f32; 3],
        spatial: Option<Spatial>,
    ) -> Option<u32> {
        if !gain.is_finite()
            || !position.iter().all(|x| x.is_finite())
            || spatial.is_some_and(|s| !s.valid())
        {
            return None;
        }
        // Swarm sends its component identity directly (TS3W 0x912414).
        // Its instances do not reserve IDs from the object component pool.
        let handle = self.next_effect;
        self.next_effect = handle.checked_add(1)?;
        let mut voice = Voice::resident(clip, gain);
        voice.attack(attack_frames);
        self.sounds.push(Sound {
            owner: None,
            effect_position: Some(position),
            spatial,
            channels: [1.; 2],
            handle,
            event: String::new(),
            retain_on_finish: false,
            state: State::Playing(voice),
        });
        Some(handle)
    }

    /// Place the listener, in the same coordinates as the voices. A zero
    /// right direction or a non-finite value is rejected.
    pub fn set_listener(&mut self, position: [f32; 3], right: [f32; 3]) -> bool {
        let length = right.iter().map(|x| x * x).sum::<f32>().sqrt();
        if length == 0. || !position.iter().chain(&right).all(|x| x.is_finite()) {
            return false;
        }
        self.listener = Some(Listener {
            position,
            right: right.map(|x| x / length),
        });
        true
    }

    /// Whether a new positional voice at `position` would not be created.
    /// Without a listener nothing is culled.
    pub fn culls(&self, spatial: Spatial, position: [f32; 3]) -> bool {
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
        clip: ResidentMono,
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
            return self.submit_unavailable_for(owner, handle);
        }
        let sound = &mut self.sounds[index];
        sound.spatial = Some(spatial);
        sound.state = State::Playing(Voice::resident(clip, gain));
        true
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
            .filter(move |s| s.owner == Some(owner) && matches!(s.state, State::Reserved))
            .map(|s| (s.handle, s.event.as_str()))
    }

    /// Stop the ordinary events of an object that has left the active scene.
    pub fn deactivate(&mut self, owner: u64) {
        self.stop_all(owner);
    }

    /// Queue retained events on the component's transition back to active.
    /// The caller resolves each pending event again using its original ID.
    pub fn reactivate(&mut self, owner: u64) {
        for sound in &mut self.sounds {
            if sound.owner == Some(owner)
                && sound.retain_on_finish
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
        self.submit(
            Some(owner),
            handle,
            State::Playing(Voice::pcm16(clip, looping)),
        )
    }

    /// Start shared native-rate PCM on the object's existing handle.
    pub fn play_resident(
        &mut self,
        owner: u64,
        handle: u32,
        clip: ResidentMono,
        gain: f32,
    ) -> bool {
        gain.is_finite()
            && self.submit(
                Some(owner),
                handle,
                State::Playing(Voice::resident(clip, gain)),
            )
    }

    /// Handle object notification 0x03A129EE. An ordinary retained event keeps its ID.
    pub fn complete(&mut self, handle: u32) -> bool {
        let Some(index) = self.sounds.iter().position(|s| s.handle == handle) else {
            return false;
        };
        self.completions.retain(|&pending| pending != handle);
        if !self.sounds[index].finish() && self.sounds.remove(index).pooled() {
            self.free.push_back(handle);
        }
        true
    }

    /// Stop an active sound by its global mixer ID.
    pub fn stop_handle(&mut self, handle: u32) -> bool {
        let Some(sound) = self.sounds.iter_mut().find(|s| s.handle == handle) else {
            return false;
        };
        if matches!(sound.state, State::Playing(_)) {
            sound.state = State::CompletionPending;
            self.completions.push_back(handle);
        }
        true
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
        if matches!(sound.state, State::Reserved) {
            return self.complete(handle);
        }
        self.stop_handle(handle)
    }

    /// Stop an active owner's voices without clearing the saved event names.
    pub fn stop_all(&mut self, owner: u64) {
        for sound in &mut self.sounds {
            if sound.owner == Some(owner) && matches!(sound.state, State::Playing(_)) {
                sound.state = State::CompletionPending;
                self.completions.push_back(sound.handle);
            }
        }
    }

    /// Destroy an Audio component and return every ID still owned by it.
    pub fn remove_owner(&mut self, owner: u64) {
        self.sounds.retain(|s| {
            if s.owner != Some(owner) {
                return true;
            }
            self.free.push_back(s.handle);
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

    /// Advance the same 48 kHz clock as render without opening an audio device.
    pub fn advance_frames(&mut self, frames: u64) {
        self.process_completions();
        let mut complete = Vec::new();
        for sound in &mut self.sounds {
            if let State::Playing(voice) = &mut sound.state {
                if let Some(offset) = voice.advance(frames) {
                    complete.push((offset, sound.handle));
                }
            }
        }
        complete.sort_by_key(|&(offset, _)| offset);
        for (_, handle) in complete {
            self.complete(handle);
        }
    }

    /// Mix into a 48 kHz stereo buffer. Positional voices take their level
    /// and pan from the listener once per call; the others mix dry.
    pub fn render(&mut self, output: &mut [[f32; 2]]) {
        self.process_completions();
        let listener = self.listener;
        for sound in &mut self.sounds {
            sound.channels = match (listener, sound.spatial, sound.effect_position) {
                (Some(listener), Some(spatial), Some(source)) => listener.channels(spatial, source),
                _ => [1.; 2],
            };
        }
        for frame in output {
            self.sounds.retain_mut(|s| {
                let State::Playing(voice) = &mut s.state else {
                    return true;
                };
                let sample = voice.current();
                frame[0] += sample * s.channels[0];
                frame[1] += sample * s.channels[1];
                if voice.advance(1).is_none() {
                    return true;
                }
                if s.finish() {
                    return true;
                }
                if s.pooled() {
                    self.free.push_back(s.handle);
                }
                false
            });
        }
    }
}
