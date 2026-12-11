use std::collections::VecDeque;

use crate::{
    pan::{fold_to_stereo, rechannel, RampedGains},
    resident::Voice,
    spatial::{DistanceFilters, Listener},
    Clip, OutputMode, Pan2D1, ResidentPcm, Spatial,
};

const MIXER_HANDLES: u32 = 1000;
const OWNER_LIMIT: usize = 8;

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
    owner: Option<u64>,
    effect_position: Option<[f32; 3]>,
    spatial: Option<Spatial>,
    gains: RampedGains,
    /// One stage per source channel, ahead of the panner.
    filters: [DistanceFilters; 6],
    handle: u32,
    event: String,
    retain_on_finish: bool,
    state: State,
    /// `None` leaves the voice outside the per-event voice limit.
    polyphony: Option<Polyphony>,
    /// Weight at the start, compared when a voice is replaced.
    priority: f32,
    /// Output frames played, compared when a voice is replaced.
    age: u64,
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
    mode: OutputMode,
    /// Panners by source channel count; three channels have none.
    panners: [Option<Pan2D1>; 7],
    frame: Vec<f32>,
}

fn panners(mode: OutputMode) -> [Option<Pan2D1>; 7] {
    std::array::from_fn(|inputs| Pan2D1::new(inputs, mode))
}

impl Default for ObjectSounds {
    fn default() -> Self {
        Self {
            free: (1..=MIXER_HANDLES).collect(),
            next_effect: MIXER_HANDLES + 1,
            completions: VecDeque::new(),
            sounds: Vec::new(),
            listener: None,
            mode: OutputMode::Stereo,
            panners: panners(OutputMode::Stereo),
            frame: vec![0.; OutputMode::Stereo.channels()],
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
            gains: RampedGains::default(),
            filters: Default::default(),
            handle,
            event: name.into(),
            retain_on_finish,
            state: State::Reserved,
            polyphony: None,
            priority: 0.,
            age: 0,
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
            gains: RampedGains::default(),
            filters: Default::default(),
            handle,
            event: name.into(),
            retain_on_finish: false,
            state: State::Reserved,
            polyphony: None,
            priority: 0.,
            age: 0,
        });
        handle
    }

    /// Reserve a global ID for a sound without owner or position, such as a
    /// world ambient layer's voice.
    pub fn reserve_global(&mut self, name: &str) -> u32 {
        let Some(handle) = self.free.pop_front() else {
            return 0;
        };
        self.sounds.push(Sound {
            owner: None,
            effect_position: None,
            spatial: None,
            gains: RampedGains::default(),
            filters: Default::default(),
            handle,
            event: name.into(),
            retain_on_finish: false,
            state: State::Reserved,
            polyphony: None,
            priority: 0.,
            age: 0,
        });
        handle
    }

    /// Start a resident voice without position on a handle from
    /// [`Self::reserve_global`]. A voice past its limits completes instead.
    pub fn play_global(&mut self, handle: u32, clip: ResidentPcm, gain: f32) -> bool {
        if !gain.is_finite() {
            return false;
        }
        let Some(index) = self.sounds.iter().position(|s| {
            s.owner.is_none()
                && s.effect_position.is_none()
                && s.handle == handle
                && matches!(s.state, State::Reserved)
        }) else {
            return false;
        };
        if !self.admit(index, gain, false) {
            return self.submit_unavailable_for(None, handle);
        }
        self.sounds[index].state = State::Playing(Voice::resident(clip, gain));
        true
    }

    /// Whether a handle still names a reserved or playing sound.
    pub fn is_active(&self, handle: u32) -> bool {
        self.sounds
            .iter()
            .any(|s| s.handle == handle && matches!(s.state, State::Reserved | State::Playing(_)))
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
            gains: RampedGains::default(),
            filters: Default::default(),
            handle,
            event: String::new(),
            retain_on_finish: false,
            state: State::Playing(voice),
            polyphony: None,
            priority: 0.,
            age: 0,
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
        let priority = self
            .listener
            .map_or(gain, |l| spatial.priority(gain, l.distance(position)));
        if !self.admit(index, priority, spatial.out_of_range) {
            return self.submit_unavailable_for(owner, handle);
        }
        let sound = &mut self.sounds[index];
        sound.spatial = Some(spatial);
        sound.state = State::Playing(Voice::resident(clip, gain));
        true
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
        match victim {
            Some(handle) => self.stop_handle(handle),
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
        self.sounds[index].state = State::Playing(Voice::resident(clip, gain));
        true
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
                sound.age = sound.age.saturating_add(frames);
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

    /// Mix into a 48 kHz stereo buffer. In a multichannel layout the mix is
    /// folded down as the PC output stage does (see [`fold_to_stereo`]).
    pub fn render(&mut self, output: &mut [[f32; 2]]) {
        let mode = self.mode;
        let mut frame = std::mem::take(&mut self.frame);
        self.update_gains();
        for out in output {
            frame.fill(0.);
            self.mix_frame(&mut frame);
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
        let listener = self.listener;
        let (mode, panners) = (self.mode, &self.panners);
        let outputs = mode.channels();
        for sound in &mut self.sounds {
            let inputs = match &sound.state {
                State::Playing(voice) => voice.channels(),
                _ => 1,
            };
            let positional = match (listener, &sound.spatial, sound.effect_position) {
                (Some(listener), Some(spatial), Some(source)) => Some((listener, spatial, source)),
                _ => None,
            };
            let target = match (positional, &panners[inputs]) {
                (Some((listener, spatial, source)), Some(panner)) => {
                    let distance = listener.distance(source);
                    for filters in &mut sound.filters[..inputs] {
                        filters.update(spatial, distance);
                    }
                    let level = spatial.attenuation(distance);
                    let gains = panner.gains(&listener.pan(spatial, source, inputs));
                    gains.map(|row| row.map(|g| g * level))
                }
                // A voice without the panner reaches the mixer through the
                // channel conversion of its send.
                _ => rechannel(inputs, mode),
            };
            debug_assert!(target
                .iter()
                .all(|row| row[outputs..].iter().all(|g| *g == 0.)));
            sound.gains.set(target);
        }
    }

    fn mix_frame(&mut self, frame: &mut [f32]) {
        self.sounds.retain_mut(|s| {
            let State::Playing(voice) = &mut s.state else {
                return true;
            };
            let gains = s.gains.current();
            for (channel, row) in gains.iter().enumerate().take(voice.channels()) {
                let sample = s.filters[channel].process(voice.current(channel));
                for (out, gain) in frame.iter_mut().zip(row) {
                    *out += sample * gain;
                }
            }
            s.gains.advance();
            s.age += 1;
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
