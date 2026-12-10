use std::collections::VecDeque;

use crate::{resident::Voice, Clip, ResidentMono};

const MIXER_HANDLES: u32 = 1000;
const OWNER_LIMIT: usize = 8;

struct Sound {
    owner: Option<u64>,
    effect_position: Option<[f32; 3]>,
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
}

impl Default for ObjectSounds {
    fn default() -> Self {
        Self {
            free: (1..=MIXER_HANDLES).collect(),
            next_effect: MIXER_HANDLES + 1,
            completions: VecDeque::new(),
            sounds: Vec::new(),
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
            handle,
            event: name.into(),
            retain_on_finish,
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
    ) -> Option<u32> {
        if !gain.is_finite() || !position.iter().all(|x| x.is_finite()) {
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
            handle,
            event: String::new(),
            retain_on_finish: false,
            state: State::Playing(voice),
        });
        Some(handle)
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

    fn submit(&mut self, owner: u64, handle: u32, state: State) -> bool {
        let Some(sound) = self.sounds.iter_mut().find(|s| {
            s.owner == Some(owner) && s.handle == handle && matches!(s.state, State::Reserved)
        }) else {
            return false;
        };
        sound.state = state;
        true
    }

    /// Submit a play for an event whose resource lookup returned a deletion.
    /// Its ID remains outstanding until the completion or stop arrives.
    pub fn submit_unavailable(&mut self, owner: u64, handle: u32) -> bool {
        if !self.submit(owner, handle, State::CompletionPending) {
            return false;
        }
        self.completions.push_back(handle);
        true
    }

    /// Start a decoded 48 kHz mono clip using its resolved repeat mode.
    pub fn play_reserved(&mut self, owner: u64, handle: u32, clip: Clip, looping: bool) -> bool {
        self.submit(owner, handle, State::Playing(Voice::pcm16(clip, looping)))
    }

    /// Start shared native-rate PCM on the object's existing handle.
    pub fn play_resident(
        &mut self,
        owner: u64,
        handle: u32,
        clip: ResidentMono,
        gain: f32,
    ) -> bool {
        gain.is_finite() && self.submit(owner, handle, State::Playing(Voice::resident(clip, gain)))
    }

    /// Handle object notification 0x03A129EE. An ordinary retained event keeps its ID.
    pub fn complete(&mut self, handle: u32) -> bool {
        let Some(index) = self.sounds.iter().position(|s| s.handle == handle) else {
            return false;
        };
        self.completions.retain(|&pending| pending != handle);
        if !self.sounds[index].finish() {
            if self.sounds.remove(index).owner.is_some() {
                self.free.push_back(handle);
            }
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

    /// Mix equal-channel dry output into a 48 kHz stereo buffer.
    pub fn render(&mut self, output: &mut [[f32; 2]]) {
        self.process_completions();
        for frame in output {
            self.sounds.retain_mut(|s| {
                let State::Playing(voice) = &mut s.state else {
                    return true;
                };
                let sample = voice.current();
                frame[0] += sample;
                frame[1] += sample;
                if voice.advance(1).is_none() {
                    return true;
                }
                if s.finish() {
                    return true;
                }
                if s.owner.is_some() {
                    self.free.push_back(s.handle);
                }
                false
            });
        }
    }
}
