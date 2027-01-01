//! Resolution of object sounds in the player's mounted packages.
use anyhow::{Context, Result};
use oh_audio::ResidentPcm;
use oh_dbpf::{DbpfError, Tgi};
use oh_formats::{
    audio_snr, audio_tuning,
    types::{AUDIO_SNR, AUDIO_SNS},
};
use oh_vfs::{ResourceRef, StoredResource, Vfs};
use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc, Mutex, OnceLock},
    thread,
};

const PROPERTY_SET: u32 = 0x02B9_F662;

pub(super) enum EventStream {
    Deleted,
    /// No package has a record of this name.
    Unknown,
    Present(ResourceRef),
    /// Names the check that has no established answer.
    Unsupported(&'static str),
}

#[derive(Clone)]
pub(super) enum Source {
    Deleted,
    QualityRejected,
    /// The play fails before a voice exists: the event name is unknown, or
    /// a positional event lacks a distance limit. The sound keeps its ID
    /// and completes at once.
    Unplayable,
    Resident(Resident),
    /// Names the check that has no established answer.
    Unsupported(&'static str),
}

/// A playable event: its decoded samples, level and distance response.
/// Clones share one sample deck, as the event's voices do in TS3W.
#[derive(Clone)]
pub(crate) struct Resident {
    samples: Arc<Samples>,
    pub(crate) gain: f32,
    /// `None` for a voice that is not placed in the world.
    pub(crate) spatial: Option<oh_audio::Spatial>,
    /// The event's voice limit, applied when a voice starts.
    pub(crate) polyphony: oh_audio::Polyphony,
    /// Chance that a play produces a voice.
    pub(crate) probability: f32,
    /// Range of the random gain factor rolled per play, when it spans one.
    pub(crate) random_gain: Option<[f32; 2]>,
    /// The event plays its samples one after another until stopped.
    pub(crate) playlist: bool,
    /// Curves of game inputs that scale the voice gain while it plays.
    pub(crate) primitives: Vec<oh_audio::GainPrimitive>,
    /// Fade out before the sample ends, crossfading a playlist.
    pub(crate) early_fade: Option<oh_audio::EarlyFade>,
    /// Fade-in of every voice and fade-out of a script stop.
    pub(crate) envelope: oh_audio::Envelope,
}

struct Samples {
    looped: bool,
    clips: Clips,
    deck: Mutex<Deck>,
    /// Mix groups whose gain, pause and stop reach the event's voices.
    groups: Vec<u32>,
    /// The event's playback rate ratio.
    pitch: f32,
    /// Low-pass cutoff of a mummy's voice.
    mummy_lowpass: Option<f32>,
    /// The event is a `vox` voice, whose template has the ring modulator
    /// and the delay.
    vox: bool,
    /// Pitch shift by the sim's voice pitch plus the age correction
    /// (`401B5E99`), and the age correction by age (`C238095F`).
    shift_curve: Option<oh_audio::ResponseCurve>,
    age_curve: Option<oh_audio::ResponseCurve>,
}

/// The samples of an event; empty while another thread reads them.
type Clips = Arc<OnceLock<Result<Vec<Clip>>>>;

fn read_already(clips: Vec<Clip>) -> Clips {
    Arc::new(OnceLock::from(Ok(clips)))
}

#[derive(Clone)]
enum Clip {
    /// No package supplies the sample.
    Absent,
    Stored(Arc<Sample>),
    /// The user's own music.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    Decoded(ResidentPcm),
}

/// A sample where its package has it. Its header is all a voice needs to
/// run and to end; the mixer opens the audio when it first hears the voice.
struct Sample {
    key: Tgi,
    header: audio_snr::Header,
    snr: StoredResource,
    sns: Option<StoredResource>,
}

impl Sample {
    /// `None` when no package supplies the sample.
    fn find(vfs: &Vfs, key: Tgi) -> Result<Option<Self>> {
        let snr = match vfs.get(&key).map(|resource| vfs.stored(&resource)) {
            Some(Ok(snr)) => snr,
            Some(Err(error)) if !suppressed(&error) => return Err(error),
            // Removed by a suppression marker, or in no package.
            Some(Err(_)) | None => return Ok(None),
        };
        let header = audio_snr::Header::read(&snr.read()?)?;
        let sns = if header.streamed {
            // The external sample keeps the header's group and instance.
            let key = Tgi {
                type_id: AUDIO_SNS,
                ..key
            };
            let stream = vfs.get(&key).context("missing object sound stream")?;
            Some(vfs.stored(&stream)?)
        } else {
            None
        };
        let sample = Self {
            key,
            header,
            snr,
            sns,
        };
        Ok(Some(sample))
    }

    fn open(&self) -> Result<audio_snr::Stream> {
        let sns = self.sns.as_ref().map(StoredResource::read).transpose()?;
        Ok(audio_snr::Stream::open(&self.snr.read()?, sns.as_deref())?)
    }

    /// The sample for one voice, which holds its audio while it is heard.
    /// `clip` is the clip that started the voice, if one did.
    fn voice(self: &Arc<Self>, clip: Option<Tgi>) -> Option<ResidentPcm> {
        let audio = Arc::new(Audio {
            sample: Arc::clone(self),
            clip,
            stream: OnceLock::new(),
        });
        let audio_snr::Header {
            sample_rate,
            channels,
            frames,
            loop_start,
            ..
        } = self.header;
        ResidentPcm::stream(audio, frames, channels, sample_rate, loop_start)
    }
}

/// The opened audio of one voice, `None` when its layout is not readable.
struct Audio {
    sample: Arc<Sample>,
    clip: Option<Tgi>,
    stream: OnceLock<Option<audio_snr::Stream>>,
}

impl oh_audio::PcmStream for Audio {
    fn read(&self, first: usize, out: &mut [f32]) {
        let fail = |error| sample_failed(self.sample.key.to_string(), self.clip, &error);
        let open = || self.sample.open().map_err(fail).ok();
        if let Some(stream) = self.stream.get_or_init(open) {
            if let Err(error) = stream.read(first, out) {
                fail(error.into());
                out.fill(0.);
            }
        }
    }
}

/// The errors of samples the mixer could not decode, by the sample's key and
/// the clip that sounded it. A sample without a clip comes before its clips.
type FailedSamples = BTreeMap<(String, Option<Tgi>), String>;

/// The mixer runs inside the reader's lock, so the reader collects them
/// after it.
static FAILED_SAMPLES: Mutex<FailedSamples> = Mutex::new(BTreeMap::new());

pub(crate) fn sample_failed(key: String, clip: Option<Tgi>, error: &anyhow::Error) {
    if let Ok(mut failed) = FAILED_SAMPLES.lock() {
        failed.insert((key, clip), crate::saved_native_reader::error_detail(error));
    }
}

#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn take_failed_samples() -> FailedSamples {
    FAILED_SAMPLES.lock().map_or_else(
        |_| BTreeMap::new(),
        |mut failed| std::mem::take(&mut failed),
    )
}

/// Curve keys of the sim voice shift.
const SHIFT_CURVE: u32 = 0x401B_5E99;
const AGE_CURVE: u32 = 0xC238_095F;

/// The sim voice's pitch shift: the shift curve at the voice pitch plus
/// the age correction, clamped to `0..=1`. `None` without a shift curve.
pub(crate) fn sim_shift(
    shift_curve: Option<&oh_audio::ResponseCurve>,
    age_curve: Option<&oh_audio::ResponseCurve>,
    voice_pitch: f32,
    age: f32,
) -> Option<f32> {
    let correction = age_curve.map_or(0., |curve| curve.evaluate(age));
    let x = (voice_pitch + correction).clamp(0., 1.);
    shift_curve.map(|curve| curve.evaluate(x))
}

/// Each voice draws the next sample from a shuffled order. With more than
/// one sample, the first draw after a shuffle avoids the last sample played.
struct Deck {
    order: Vec<usize>,
    cursor: usize,
    remaining: usize,
    last: Option<usize>,
    random: u32,
}

impl Deck {
    fn new(count: usize, seed: u64) -> Self {
        Self {
            order: (0..count).collect(),
            cursor: 0,
            remaining: 0,
            last: None,
            random: (seed as u32 ^ (seed >> 32) as u32) | 1,
        }
    }

    /// The mixer's own generator: a 32-bit LCG whose bits 16..48 of the
    /// 64-bit product scale the bound.
    fn below(&mut self, bound: usize) -> usize {
        let product = u64::from(self.random) * 0x41C6_4E6D + 0x3039;
        self.random = product as u32;
        let high = (product >> 16) as u32;
        ((u64::from(high) * bound as u64) >> 32) as usize
    }

    fn draw(&mut self) -> usize {
        let count = self.order.len();
        if self.remaining == 0 {
            for i in 1..count {
                let j = self.below(i + 1);
                self.order.swap(i, j);
            }
            self.cursor = 0;
            self.remaining = if count == 1 { usize::MAX } else { count - 1 };
            if count > 1 && self.last == Some(self.order[0]) {
                self.cursor = 1;
            }
        } else {
            self.remaining -= 1;
            self.cursor = (self.cursor + 1) % count;
        }
        let index = self.order[self.cursor];
        self.last = Some(index);
        index
    }
}

/// The C runtime generator the voice rolls `probability` and `randomgain`
/// with, as a value in 0..=1.
fn runtime_random() -> f32 {
    static STATE: Mutex<u32> = Mutex::new(1);
    let Ok(mut state) = STATE.lock() else {
        return 0.;
    };
    *state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
    ((*state >> 16) & 0x7FFF) as f32 * (1. / 32767.)
}

impl Resident {
    /// Declare the event's voice limit, playlist flag and gain primitives
    /// on a reserved sound before its play is submitted.
    pub(crate) fn declare(
        &self,
        sounds: &mut oh_audio::ObjectSounds,
        owner: Option<u64>,
        handle: u32,
    ) {
        sounds.limit_voices(owner, handle, self.polyphony);
        if self.playlist || self.samples.looped {
            sounds.set_continuing(owner, handle);
        }
        if self.playlist {
            sounds.set_playlist(owner, handle);
        }
        if !self.primitives.is_empty() {
            sounds.set_primitives(owner, handle, self.primitives.clone());
        }
        if let Some(fade) = self.early_fade {
            sounds.set_early_fade(owner, handle, fade);
        }
        sounds.set_envelope(owner, handle, self.envelope);
        if !self.samples.groups.is_empty() {
            sounds.set_groups(owner, handle, self.samples.groups.clone());
        }
        if self.samples.pitch != 1. {
            sounds.set_event_pitch(owner, handle, self.samples.pitch);
        }
    }

    /// Give an object sound what the sim modifier reported: the effects of
    /// the sim's creature flags and, from mixer quality 2, the pitch shift
    /// of the sim's voice pitch and age.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn declare_sim(
        &self,
        sounds: &mut oh_audio::ObjectSounds,
        owner: u64,
        handle: u32,
        sim: crate::sound_modifiers::SimVoice,
    ) {
        if sim.flags != 0 {
            let effects = crate::sound_modifiers::creature_effects(
                sim.flags,
                self.samples.vox,
                self.samples.mummy_lowpass,
            );
            sounds.set_effects(Some(owner), handle, effects);
        }
        if mixer_quality().map_or(true, |quality| quality >= 2) {
            if let Some(shift) = sim_shift(
                self.samples.shift_curve.as_ref(),
                self.samples.age_curve.as_ref(),
                sim.pitch,
                sim.age,
            ) {
                sounds.set_shift(Some(owner), handle, shift);
            }
        }
    }

    /// Whether the samples are still being read, so that no voice can start.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn is_reading(&self) -> bool {
        self.samples.clips.get().is_none()
    }

    /// Why the samples could not be read.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn unreadable(&self) -> Option<&anyhow::Error> {
        self.samples.clips.get()?.as_ref().err()
    }

    /// Rolls a play of the event: `None` when its probability refuses the
    /// voice, otherwise the gain of the voice with the random gain factor.
    fn roll(&self) -> Option<f32> {
        roll(
            self.probability,
            self.random_gain,
            self.gain,
            runtime_random,
        )
    }

    /// The sample and gain of a new voice; `None` for a play that completes
    /// without one: its probability refuses it, or the drawn sample is absent.
    pub(crate) fn next_voice(&self) -> Option<(ResidentPcm, f32)> {
        self.next_voice_for(None)
    }

    /// The next voice for an event of an animation clip, or for no clip.
    pub(crate) fn next_voice_for(&self, animation: Option<Tgi>) -> Option<(ResidentPcm, f32)> {
        let clip = self.next_clip(animation);
        let gain = self.roll()?;
        Some((clip?, gain))
    }

    /// The sample for a new voice of this event, `None` when it is absent.
    /// The draw counts either way: TS3W ends that play without a voice and
    /// does not try another sample or audio group.
    fn next_clip(&self, animation: Option<Tgi>) -> Option<ResidentPcm> {
        let index = self.samples.deck.lock().map_or(0, |mut deck| deck.draw());
        match self.samples.clips.get()?.as_ref().ok()?.get(index)? {
            Clip::Absent => None,
            Clip::Stored(sample) => sample.voice(animation),
            Clip::Decoded(clip) => Some(clip.clone()),
        }
    }
}

#[cfg(all(test, native_stubs))]
impl Resident {
    /// A one-sample silent event, positional when `spatial` is given.
    pub(crate) fn silent(spatial: Option<oh_audio::Spatial>) -> Self {
        let clip = ResidentPcm::new(vec![0.; 16].into(), oh_audio::SAMPLE_RATE, None)
            .expect("valid silent PCM");
        Self {
            samples: Arc::new(Samples {
                looped: false,
                deck: Mutex::new(Deck::new(1, 1)),
                clips: read_already(vec![Clip::Decoded(clip)]),
                groups: Vec::new(),
                pitch: 1.,
                mummy_lowpass: None,
                vox: false,
                shift_curve: None,
                age_curve: None,
            }),
            gain: 1.,
            spatial,
            polyphony: oh_audio::Polyphony::default(),
            probability: 1.,
            random_gain: None,
            playlist: false,
            primitives: Vec::new(),
            early_fade: None,
            envelope: oh_audio::Envelope::default(),
        }
    }

    /// An event whose only sample no package supplies.
    pub(crate) fn absent() -> Self {
        let mut resident = Self::silent(None);
        let samples = Arc::get_mut(&mut resident.samples).expect("a new event is not shared");
        samples.clips = read_already(vec![Clip::Absent]);
        resident
    }

    /// `count` samples of a second of silence.
    pub(crate) fn seconds(count: usize) -> Self {
        let mut resident = Self::silent(None);
        let samples = Arc::get_mut(&mut resident.samples).expect("a new event is not shared");
        let clip = ResidentPcm::new(vec![0.; 1].into(), 1, None).expect("valid silent PCM");
        samples.clips = read_already(vec![Clip::Decoded(clip); count]);
        samples.deck = Mutex::new(Deck::new(count, 1));
        resident
    }

    /// A silent loop that fades out over `release` frames when stopped.
    pub(crate) fn silent_loop(release: u64) -> Self {
        let mut resident = Self::silent(None);
        let samples = Arc::get_mut(&mut resident.samples).expect("a new event is not shared");
        samples.clips = read_already(vec![Clip::Decoded(
            ResidentPcm::new(vec![0.; 16].into(), oh_audio::SAMPLE_RATE, Some(0))
                .expect("valid silent PCM"),
        )]);
        resident.envelope.release = Some(release);
        resident.polyphony.limit = 8;
        resident
    }
}

/// A play sounds when the roll is at most the probability; the gain then
/// takes `min + r * (max - min)` of a random gain range.
fn roll(
    probability: f32,
    random_gain: Option<[f32; 2]>,
    gain: f32,
    mut random: impl FnMut() -> f32,
) -> Option<f32> {
    if random() > probability {
        return None;
    }
    Some(match random_gain {
        Some([min, max]) => gain * (min + random() * (max - min)),
        None => gain,
    })
}

fn suppressed(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<DbpfError>(),
        Some(DbpfError::NoResourceStream(_))
    )
}

pub(super) fn event_stream(vfs: &Vfs, name: &str) -> Result<EventStream> {
    let event = audio_tuning::event_key(name);
    // A separately supplied property set replaces the event. Name
    // modifiers have already rewritten an object sound's name.
    if !vfs
        .instance_matches(PROPERTY_SET, event.instance)
        .is_empty()
    {
        return Ok(EventStream::Unsupported("property_set"));
    }
    Ok(match catalog_record(vfs, event)? {
        CatalogRecord::Present(resource, _) => EventStream::Present(resource),
        CatalogRecord::Deleted => EventStream::Deleted,
        CatalogRecord::Missing => EventStream::Unknown,
        CatalogRecord::Unreadable => EventStream::Unsupported("unreadable_event"),
    })
}

/// The audio `modifiers` table, found like an event record; `None` when no
/// copy loads.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn modifiers_table(vfs: &Vfs) -> Result<Option<audio_tuning::Modifiers>> {
    Ok(
        match catalog_search(vfs, audio_tuning::event_key("modifiers"), |bytes| {
            audio_tuning::Modifiers::parse(bytes).ok()
        })? {
            CatalogRecord::Present(_, table) => Some(table),
            CatalogRecord::Deleted | CatalogRecord::Missing | CatalogRecord::Unreadable => None,
        },
    )
}

/// An audio record found by the catalog search.
pub(super) enum CatalogRecord<T = audio_tuning::Tuning> {
    Present(ResourceRef, T),
    /// Every copy of the record was removed by a suppression marker.
    Deleted,
    /// No package has a record with this instance.
    Missing,
    /// A copy exists that `load` rejects, and none loads.
    Unreadable,
}

/// The tuning record of an event or parent; see [`catalog_search`].
pub(super) fn catalog_record(vfs: &Vfs, key: Tgi) -> Result<CatalogRecord> {
    catalog_search(vfs, key, |bytes| audio_tuning::parse(bytes).ok())
}

/// The audio catalog finds a record by type and instance in any group, so
/// an expansion's copy (the audio group with the pack's own high byte) is
/// found as well as the base one. Packages are searched from the highest
/// priority down and the first record that loads wins; a removed copy or
/// one that `load` rejects hands the search to the next package.
fn catalog_search<T>(
    vfs: &Vfs,
    key: Tgi,
    load: impl Fn(&[u8]) -> Option<T>,
) -> Result<CatalogRecord<T>> {
    let (mut deleted, mut unreadable) = (false, false);
    for resource in vfs.instance_matches(key.type_id, key.instance) {
        match vfs.read(&resource) {
            Ok(bytes) => match load(&bytes) {
                Some(record) => return Ok(CatalogRecord::Present(resource, record)),
                None => unreadable = true,
            },
            Err(error) if suppressed(&error) => deleted = true,
            Err(error) => return Err(error),
        }
    }
    // A record that no copy could load is not modelled as a silent event.
    Ok(if unreadable {
        CatalogRecord::Unreadable
    } else if deleted {
        CatalogRecord::Deleted
    } else {
        CatalogRecord::Missing
    })
}

/// Listener curves from the mixer's `listener` record; curves it lacks, or
/// a record no package supplies, rise from (0, 0) to (1, 1).
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn listener_curves(vfs: &Vfs) -> Result<crate::ambient_probes::ListenerCurves> {
    use oh_formats::audio_layers::{
        float_arrays, LISTENER_FOCUS_SHIFT, LISTENER_FORWARD, LISTENER_HEIGHT,
    };
    let found = catalog_search(vfs, audio_tuning::event_key("listener"), |bytes| {
        float_arrays(bytes).ok()
    })?;
    let arrays = match found {
        CatalogRecord::Present(_, arrays) => arrays,
        _ => Default::default(),
    };
    let curve = |key| {
        arrays
            .get(&key)
            .and_then(|values| oh_audio::ResponseCurve::new(values))
            .unwrap_or_else(crate::ambient_probes::unit_curve)
    };
    Ok(crate::ambient_probes::ListenerCurves {
        forward: curve(LISTENER_FORWARD),
        height: curve(LISTENER_HEIGHT),
        focus_shift: curve(LISTENER_FOCUS_SHIFT),
    })
}

/// The mixer's area probe record of this name (`water` or `pond`), its
/// missing settings taken from `installed`; `None` where no package
/// supplies a readable record.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn area_probe(
    vfs: &Vfs,
    name: &str,
    installed: crate::ambient_probes::Area,
) -> Option<crate::ambient_probes::Area> {
    let found = catalog_search(vfs, audio_tuning::event_key(name), |bytes| {
        oh_formats::audio_layers::parse_area_probe(bytes).ok()
    })
    .ok()?;
    match found {
        CatalogRecord::Present(_, record) => {
            Some(crate::ambient_probes::Area::from_record(record, installed))
        }
        _ => None,
    }
}

/// The original profile option is the numeric GraphicsRules setting (1-3).
/// Absent or ambiguous input needs the hardware-based graphics rules selection.
pub(super) fn mixer_quality() -> Option<i32> {
    player_quality(b"audioquality")
}

pub(crate) fn player_quality(name: &[u8]) -> Option<i32> {
    profile_option(name, 1..=3)
}

/// The mixer layout from the profile's `AudioOutputMode`, read with default
/// 1; 0..=3 select mono, stereo, quad and 5.1 and anything else stereo. A missing or ambiguous entry keeps
/// the default.
pub(crate) fn output_mode() -> oh_audio::OutputMode {
    profile_option(b"audiooutputmode", i32::MIN..=i32::MAX).map_or(
        oh_audio::OutputMode::Stereo,
        oh_audio::OutputMode::from_option,
    )
}

/// Mix groups the mixer creates at start, by name hash: `sfx`, `vox`,
/// `music`, `ambience`, `gamepause` and two unnamed ones.
pub(crate) const SYSTEM_GROUPS: [u32; 7] = [
    0x1770_5D3E,
    0x2068_1CD4,
    0xEDF0_36D6,
    0x0517_4939,
    0x280A_A52F,
    0x57A4_661E,
    0x5C77_0DB7,
];

/// The volume sliders of the options screen and the groups each one sets.
const SLIDERS: [(&[u8], &[u8], &[u32]); 4] = [
    (b"voicelevel", b"voicemute", &[0x2068_1CD4]),
    (b"soundfxlevel", b"soundfxmute", &[0x1770_5D3E, 0x57A4_661E]),
    (b"musiclevel", b"musicmute", &[0xEDF0_36D6]),
    (b"ambientlevel", b"ambientmute", &[0x0517_4939]),
];

/// Create the system groups and give each slider group its gain from the
/// profile: zero when muted, otherwise the level clamped to 0..=255 over
/// 255. A missing level leaves the group at full gain.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn apply_volume_options(sounds: &mut oh_audio::ObjectSounds) {
    for group in SYSTEM_GROUPS {
        sounds.add_group(group);
    }
    for (level, mute, groups) in SLIDERS {
        let gain = slider_gain(
            profile_option(level, i32::MIN..=i32::MAX),
            profile_option(mute, i32::MIN..=i32::MAX),
        );
        for &group in groups {
            sounds.set_property(group, oh_audio::property::GAIN, gain);
        }
    }
}

fn slider_gain(level: Option<i32>, mute: Option<i32>) -> f32 {
    if mute.is_some_and(|m| m != 0) {
        return 0.;
    }
    level.map_or(1., |level| level.clamp(0, 255) as f32 / 255.)
}

/// A unique integer entry of the `[Options]` section of `Options.ini`
/// within `valid`.
fn profile_option(name: &[u8], valid: std::ops::RangeInclusive<i32>) -> Option<i32> {
    #[cfg(native_stubs)]
    let applied = crate::device_config::read_profile()?;
    #[cfg(native_stubs)]
    let data = applied.as_bytes();
    #[cfg(not(native_stubs))]
    let profile = std::env::var_os("OPENHOOD_USER_DIR")?;
    #[cfg(not(native_stubs))]
    let bytes = std::fs::read(std::path::Path::new(&profile).join("Options.ini")).ok()?;
    #[cfg(not(native_stubs))]
    let data = bytes.as_slice();
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut in_options = false;
    let mut quality = None;
    for line in data.split(|b| *b == b'\n') {
        let line = line.trim_ascii();
        if line.starts_with(b"[") {
            in_options = line.eq_ignore_ascii_case(b"[options]");
            continue;
        }
        let Some(split) = line.iter().position(|b| *b == b'=') else {
            continue;
        };
        if !in_options || !line[..split].trim_ascii().eq_ignore_ascii_case(name) {
            continue;
        }
        let value = std::str::from_utf8(line[split + 1..].trim_ascii())
            .ok()?
            .parse()
            .ok()?;
        if !valid.contains(&value) || quality.replace(value).is_some() {
            return None;
        }
    }
    quality
}

pub(super) fn resolve(vfs: &Vfs, name: &str, quality: Option<i32>) -> Result<Source> {
    resolve_with(vfs, name, quality, |descriptor, tuning, outline| {
        read_samples(vfs, descriptor, tuning, outline)
    })
}

/// [`resolve`] that leaves the samples to the reader thread: the first touch
/// of a package waits for the disk. Everything else is known at once.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(super) fn resolve_later(vfs: &'static Vfs, name: &str, quality: Option<i32>) -> Result<Source> {
    resolve_with(vfs, name, quality, |descriptor, tuning, outline| {
        let clips = Clips::default();
        let source = event_voice(vfs, descriptor, tuning, Arc::clone(&clips), &outline)?;
        let promise = ClipsPromise(clips);
        read_later(Box::new(move || {
            let _ = promise.0.set(read_clips(vfs, &outline.samples));
        }));
        Ok(source)
    })
}

fn resolve_with(
    vfs: &Vfs,
    name: &str,
    quality: Option<i32>,
    voice: impl FnOnce(Tgi, &audio_tuning::Tuning, Outline) -> Result<Source>,
) -> Result<Source> {
    let descriptor = match event_stream(vfs, name)? {
        EventStream::Deleted => return Ok(Source::Deleted),
        EventStream::Unknown => return Ok(Source::Unplayable),
        EventStream::Unsupported(check) => return Ok(Source::Unsupported(check)),
        EventStream::Present(resource) => resource,
    };
    resolve_descriptor(vfs, descriptor.tgi(), quality, voice)
}

/// An event named only by its catalog instance, as an ambient layer names
/// the event it starts; there is no name for the modifier table to match.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn resolve_instance(vfs: &Vfs, instance: u64, quality: Option<i32>) -> Result<Source> {
    if !vfs.instance_matches(PROPERTY_SET, instance).is_empty() {
        return Ok(Source::Unsupported("property_set"));
    }
    let key = Tgi {
        instance,
        ..audio_tuning::event_key("")
    };
    match catalog_record(vfs, key)? {
        CatalogRecord::Present(resource, _) => resolve_descriptor(
            vfs,
            resource.tgi(),
            quality,
            |descriptor, tuning, outline| read_samples(vfs, descriptor, tuning, outline),
        ),
        CatalogRecord::Deleted => Ok(Source::Deleted),
        CatalogRecord::Missing => Ok(Source::Unplayable),
        CatalogRecord::Unreadable => Ok(Source::Unsupported("unreadable_event")),
    }
}

fn resolve_descriptor(
    vfs: &Vfs,
    descriptor: Tgi,
    quality: Option<i32>,
    voice: impl FnOnce(Tgi, &audio_tuning::Tuning, Outline) -> Result<Source>,
) -> Result<Source> {
    let tuning = match inherited(vfs, descriptor)? {
        Ok(tuning) => tuning,
        Err(check) => return Ok(Source::Unsupported(check)),
    };
    if let Some(required) = tuning.minimum_quality {
        let Some(current) = quality else {
            return Ok(Source::Unsupported("unknown_quality"));
        };
        if current < required {
            return Ok(Source::QualityRejected);
        }
    }
    match outline(vfs, descriptor, &tuning) {
        Ok(outline) => voice(descriptor, &tuning, outline),
        Err(source) => Ok(*source),
    }
}

/// Name of the record every event falls back to: a property that neither
/// the event nor its parents define is read from this record's chain.
const DEFAULT_EVENT: &str = "sound";

/// The event's properties as its voice reads them: its own, then those of
/// successive parent records, then those of the [`DEFAULT_EVENT`] record.
/// The inner error names the check that refuses the chain: a parent that
/// is a separately supplied property set, or a parent or default record
/// that exists but is not read.
pub(super) fn inherited(vfs: &Vfs, key: Tgi) -> Result<Chain> {
    let mut tuning = match parent_chain(vfs, key)? {
        Ok(tuning) => tuning,
        Err(check) => return Ok(Err(check)),
    };
    let default = Tgi {
        type_id: key.type_id,
        ..audio_tuning::event_key(DEFAULT_EVENT)
    };
    if default.instance == key.instance {
        return Ok(Ok(tuning));
    }
    match catalog_record(vfs, default)? {
        CatalogRecord::Present(..) => {
            let fallback = match parent_chain(vfs, default)? {
                Ok(fallback) => fallback,
                Err(check) => return Ok(Err(check)),
            };
            let parent = tuning.parent;
            tuning.inherit(fallback);
            tuning.parent = parent;
        }
        CatalogRecord::Deleted | CatalogRecord::Missing => {}
        CatalogRecord::Unreadable => return Ok(Err("unreadable_default_event")),
    }
    Ok(Ok(tuning))
}

/// Inherited properties, or the name of the check that refuses them.
pub(super) type Chain = std::result::Result<audio_tuning::Tuning, &'static str>;

/// Inherits missing event properties from successive parent records.
fn parent_chain(vfs: &Vfs, key: Tgi) -> Result<Chain> {
    let CatalogRecord::Present(_, mut tuning) = catalog_record(vfs, key)? else {
        anyhow::bail!("missing audio tuning");
    };
    let mut visited = std::collections::HashSet::from([key.instance]);
    while let Some(next) = tuning.parent {
        // In the audio catalog the default parent key refers to another AUDT,
        // found by instance like the event itself.
        if next.type_id != PROPERTY_SET
            || !vfs.instance_matches(PROPERTY_SET, next.instance).is_empty()
        {
            return Ok(Err("parent_property_set"));
        }
        anyhow::ensure!(visited.insert(next.instance), "cyclic audio tuning");
        let parent = Tgi {
            type_id: key.type_id,
            ..next
        };
        // A parent record that is absent leaves the event without a
        // parent: properties it lacks then come from the default record.
        match catalog_record(vfs, parent)? {
            CatalogRecord::Present(_, parent) => tuning.inherit(parent),
            CatalogRecord::Deleted | CatalogRecord::Missing => tuning.parent = None,
            CatalogRecord::Unreadable => return Ok(Err("unreadable_parent")),
        }
    }
    Ok(Ok(tuning))
}

/// Positional voices require both distance limits and get `None` without
/// them. Distance filters apply at mixer quality 2 and above. A missing or invalid response curve leaves
/// the corresponding filter disabled.
fn spatial(
    tuning: &audio_tuning::Tuning,
    quality: Option<i32>,
) -> Option<Option<oh_audio::Spatial>> {
    if !tuning.positional.unwrap_or(false) {
        return Some(None);
    }
    let (min_distance, max_distance) = tuning.min_distance.zip(tuning.max_distance)?;
    let curve =
        |values: &Option<Vec<f32>>| values.as_deref().and_then(oh_audio::ResponseCurve::new);
    let filtered = quality.is_some_and(|q| q >= 2);
    let filter = |values| if filtered { curve(values) } else { None };
    Some(Some(oh_audio::Spatial {
        lowpass: filter(&tuning.lowpass_curve),
        highpass: filter(&tuning.highpass_curve),
        priority: curve(&tuning.priority_curve),
        ..oh_audio::Spatial::new(
            min_distance,
            max_distance,
            tuning.rolloff.unwrap_or(1.),
            tuning.out_of_range.unwrap_or(false) || tuning.out_of_range_fallback.unwrap_or(false),
        )
    }))
}

/// The event primitives that act on a voice: those with target `gain`.
/// The other targets events carry change nothing audible: `isenabled` is
/// read by ambient layers only, and the `atmospherichipass` value goes to a
/// voice parameter no filter reads (the distance high-pass is its own
/// curve). A primitive whose curve is not a valid curve is dropped.
fn gain_primitives(tuning: &audio_tuning::Tuning) -> Vec<oh_audio::GainPrimitive> {
    let gain = oh_formats::audio_layers::name_hash("gain");
    tuning
        .resolved_primitives()
        .into_iter()
        .filter(|primitive| primitive.target == gain)
        .filter_map(|primitive| {
            let curve = match primitive.curve {
                Some(points) => Some(oh_audio::ResponseCurve::new(&points)?),
                None => None,
            };
            Some(oh_audio::GainPrimitive {
                input: primitive.input,
                curve,
            })
        })
        .collect()
}

/// Combines the expansion bits of the sample group with audio group
/// `0x1407EC`. An EP6 sample in group `0x58000000` resolves in `0x581407EC`.
fn sample_group(group: u32) -> u32 {
    (group & 0xF814_07EC) | 0x0014_07EC
}

/// What an event's tuning and the package indexes tell of its voice.
struct Outline {
    gain: f32,
    spatial: Option<oh_audio::Spatial>,
    samples: Vec<Tgi>,
}

/// Checks everything about an event but its samples, none of which is read.
/// The error is the source of an event that cannot sound.
fn outline(
    vfs: &Vfs,
    descriptor: Tgi,
    tuning: &audio_tuning::Tuning,
) -> std::result::Result<Outline, Box<Source>> {
    if tuning.player.is_some_and(|player| player != AUDIO_SNR) {
        return Err(Box::new(Source::Unsupported("sample_player")));
    }
    // Without a list the voice asks for the sample of the event's own
    // instance in the base audio group. Songs are stored so.
    let own = [Tgi {
        type_id: u32::MAX,
        group: 0,
        instance: descriptor.instance,
    }];
    let samples = match tuning.samples.as_deref() {
        Some(samples) if !samples.is_empty() => samples,
        _ => &own,
    };
    let Some(gain) = tuning.gain.filter(|n| *n >= 0.) else {
        return Err(Box::new(Source::Unsupported("gain")));
    };
    // A positional event without both limits fails to play.
    let Some(spatial) = spatial(tuning, mixer_quality()) else {
        return Err(Box::new(Source::Unplayable));
    };
    let mut keys = Vec::with_capacity(samples.len());
    for sample in samples {
        if sample.instance == 0 || sample.type_id != u32::MAX {
            return Err(Box::new(Source::Unsupported("sample_key")));
        }
        // Check the auxiliary audio resource before loading the resident SNR.
        let key = Tgi {
            type_id: AUDIO_SNR,
            group: sample_group(sample.group),
            instance: sample.instance,
        };
        if vfs
            .get(&Tgi {
                type_id: 0x0305_5F61,
                ..key
            })
            .is_some()
        {
            return Err(Box::new(Source::Unsupported("auxiliary_resource")));
        }
        keys.push(key);
    }
    Ok(Outline {
        gain,
        spatial,
        samples: keys,
    })
}

fn read_samples(
    vfs: &Vfs,
    descriptor: Tgi,
    tuning: &audio_tuning::Tuning,
    outline: Outline,
) -> Result<Source> {
    let clips = read_already(read_clips(vfs, &outline.samples)?);
    event_voice(vfs, descriptor, tuning, clips, &outline)
}

/// Reads the header of each sample. The first touch of a package that is not
/// in memory yet waits for the disk.
fn read_clips(vfs: &Vfs, samples: &[Tgi]) -> Result<Vec<Clip>> {
    let mut clips = Vec::with_capacity(samples.len());
    for &key in samples {
        // The sample's own loop flag decides between a loop and a one-shot
        // voice; a one-shot completes the event when its last frame plays.
        let sample = Sample::find(vfs, key)?.map(Arc::new);
        clips.push(match sample {
            Some(sample) => {
                sample.voice(None).context("invalid sample header")?;
                Clip::Stored(sample)
            }
            None => Clip::Absent,
        });
    }
    Ok(clips)
}

#[cfg(native_stubs)]
pub(super) fn music(vfs: &Vfs, clip: ResidentPcm) -> Result<Resident> {
    let EventStream::Present(resource) = event_stream(vfs, "base_mp3")? else {
        anyhow::bail!("missing music event");
    };
    let descriptor = resource.tgi();
    let tuning = inherited(vfs, descriptor)?
        .map_err(|check| anyhow::anyhow!("invalid music event: {check}"))?;
    if let Some(required) = tuning.minimum_quality {
        anyhow::ensure!(
            mixer_quality().is_some_and(|current| current >= required),
            "music event rejected"
        );
    }
    let gain = tuning.gain.unwrap_or(1.);
    anyhow::ensure!(gain >= 0. && gain.is_finite(), "invalid music gain");
    let clips = read_already(vec![Clip::Decoded(clip)]);
    let outline = Outline {
        gain,
        spatial: None,
        samples: vec![descriptor],
    };
    match event_voice(vfs, descriptor, &tuning, clips, &outline)? {
        Source::Resident(voice) => Ok(voice),
        _ => anyhow::bail!("invalid music voice"),
    }
}

fn event_voice(
    vfs: &Vfs,
    descriptor: Tgi,
    tuning: &audio_tuning::Tuning,
    clips: Clips,
    outline: &Outline,
) -> Result<Source> {
    Ok(Source::Resident(Resident {
        samples: Arc::new(Samples {
            looped: tuning.out_of_range.unwrap_or(false),
            deck: Mutex::new(Deck::new(outline.samples.len(), descriptor.instance)),
            clips,
            groups: tuning.groups.clone().unwrap_or_default(),
            pitch: tuning.pitch.unwrap_or(1.),
            mummy_lowpass: tuning.mummy_lowpass,
            vox: tuning.sound_type == Some(audio_tuning::SOUND_TYPES[6]),
            shift_curve: tuning
                .curves
                .get(&SHIFT_CURVE)
                .and_then(|values| oh_audio::ResponseCurve::new(values)),
            age_curve: tuning
                .curves
                .get(&AGE_CURVE)
                .and_then(|values| oh_audio::ResponseCurve::new(values)),
        }),
        gain: outline.gain,
        spatial: outline.spatial.clone(),
        polyphony: polyphony(tuning, type_limit(vfs, tuning, mixer_quality())?),
        probability: tuning.probability.unwrap_or(1.),
        random_gain: match tuning.random_gain.as_deref() {
            Some(&[min, max, ..]) if max > min => Some([min, max]),
            _ => None,
        },
        playlist: tuning.out_of_range_fallback.unwrap_or(false),
        primitives: gain_primitives(tuning),
        envelope: oh_audio::Envelope {
            attack: fade_frames(tuning.attack.unwrap_or(0.)),
            release: tuning.release.map(fade_frames),
        },
        early_fade: match tuning.early_fade {
            Some(true) => Some(oh_audio::EarlyFade {
                attack: envelope_frames(tuning.attack)?,
                release: envelope_frames(tuning.release)?,
            }),
            _ => None,
        },
    }))
}

/// The mixer's limit for the event's voice type, read from the `polyphony`
/// record in the column of the mixer quality. Without a known quality or
/// a loaded entry the type is not limited.
fn type_limit(vfs: &Vfs, tuning: &audio_tuning::Tuning, quality: Option<i32>) -> Result<u32> {
    let Some(column) = quality.and_then(|q| usize::try_from(q - 1).ok()) else {
        return Ok(u32::MAX);
    };
    let table = catalog_search(vfs, audio_tuning::event_key("polyphony"), |bytes| {
        audio_tuning::sound_type_limits(bytes).ok()
    })?;
    let CatalogRecord::Present(_, limits) = table else {
        return Ok(u32::MAX);
    };
    Ok(limits[audio_tuning::sound_type_index(tuning.sound_type)]
        .and_then(|row| row.get(column).copied())
        .unwrap_or(u32::MAX))
}

/// The voice limit as the voice reads it: two voices and blocking unless
/// the tuning says otherwise; every mode other than blocking steals.
fn polyphony(tuning: &audio_tuning::Tuning, type_limit: u32) -> oh_audio::Polyphony {
    let defaults = oh_audio::Polyphony::default();
    oh_audio::Polyphony {
        sound_type: audio_tuning::sound_type_index(tuning.sound_type),
        type_limit,
        limit: tuning.polyphony.unwrap_or(defaults.limit),
        steal: tuning
            .polyphony_mode
            .is_some_and(|mode| mode != audio_tuning::POLYPHONY_BLOCK),
        virtual_voice: tuning.is_virtual.unwrap_or(defaults.virtual_voice),
    }
}

/// The ambient layers of a world, from the `ambiencemanager` record's list
/// for the world (see `layer_world_name`) and the installed `suffixes`, such
/// as `_pets` and `_seasons`. Names whose record is missing, deleted or not
/// a layer are skipped, as the mixer creates no layer for them.
pub(crate) fn ambient_layers(
    vfs: &Vfs,
    world: Option<&str>,
    suffixes: &[&str],
) -> Result<Vec<oh_audio::ambience::Layer>> {
    use oh_audio::ambience::{Layer, Placement, Switch, Target};
    use oh_formats::audio_layers;
    let names = audio_layers::layer_list_names(world, suffixes);
    let manager = catalog_search(vfs, audio_tuning::event_key("ambiencemanager"), |bytes| {
        audio_layers::layer_list(bytes, &names).ok()
    })?;
    let CatalogRecord::Present(_, Some(list)) = manager else {
        return Ok(Vec::new());
    };
    let mut layers = Vec::new();
    for name in list {
        let key = audio_tuning::event_key(&name);
        let found = catalog_search(vfs, key, |bytes| audio_layers::parse_layer(bytes).ok())?;
        let CatalogRecord::Present(_, Some(layer)) = found else {
            continue;
        };
        let switches = layer
            .primitives
            .iter()
            .filter_map(|primitive| {
                let target = match primitive.target {
                    audio_layers::IS_ENABLED => Target::Enabled,
                    audio_layers::POLYPHONY_TARGET => Target::Polyphony,
                    _ => return None,
                };
                let curve = match &primitive.curve {
                    Some(values) => Some(oh_audio::ResponseCurve::new(values)?),
                    None => None,
                };
                Some(Switch {
                    target,
                    input: primitive.input.clone(),
                    curve,
                })
            })
            .collect();
        layers.push(Layer {
            placement: match layer.kind {
                audio_layers::LayerKind::Global => Placement::Global,
                audio_layers::LayerKind::Distributed { emitter, radius } => {
                    Placement::Distributed { emitter, radius }
                }
            },
            event: layer.sound,
            delay: layer.delay,
            polyphony: layer.polyphony,
            stop_when_disabled: layer.stop_when_disabled,
            switches,
        });
    }
    Ok(layers)
}

type Job = Box<dyn FnOnce() + Send>;

/// Runs `job` on the thread that reads the samples of sounds.
fn on_reader_thread(job: Job) {
    static READER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
    let reader = READER.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("effect-sounds".into())
            .spawn(move || {
                for job in jobs {
                    // The job reports a panic by what it leaves unread.
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            })
            .ok()?;
        Some(sender)
    });
    match reader {
        Some(reader) => {
            if let Err(mpsc::SendError(job)) = reader.send(job) {
                job();
            }
        }
        None => job(),
    }
}

#[cfg(not(test))]
use on_reader_thread as read_later;

/// Tests read at once, unless [`tests::HELD`] keeps the jobs back.
#[cfg(test)]
fn read_later(job: Job) {
    let now = tests::HELD.with(|held| match &mut *held.borrow_mut() {
        Some(jobs) => {
            jobs.push(job);
            None
        }
        None => Some(job),
    });
    if let Some(job) = now {
        job();
    }
}

/// A voice whose samples another thread reads; `None` inside when it cannot.
type Reading = Arc<OnceLock<Option<Resident>>>;

/// The reader's end of a [`Reading`]. An effect may wait for the end of its
/// sound, so a lost job counts as an unreadable one.
struct Promise(Reading);

impl Drop for Promise {
    fn drop(&mut self) {
        let _ = self.0.set(None);
    }
}

/// The reader's end of [`Clips`]. The sounds that wait for them end with the
/// refusal of unreadable samples when the job is lost.
struct ClipsPromise(Clips);

impl Drop for ClipsPromise {
    fn drop(&mut self) {
        let _ = self
            .0
            .set(Err(anyhow::anyhow!("the samples were not read")));
    }
}

/// Names a sound that turned out unreadable after its effect had started,
/// once, as a part that was left out of the effect at its start.
fn report_unread(part: &str, error: &anyhow::Error) {
    static REPORTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let line = format!("SWARM_INCOMPLETE {part}: {error:#}");
    if REPORTED
        .lock()
        .map_or(true, |mut reported| reported.insert(line.clone()))
    {
        eprintln!("{line}");
    }
}

/// Payload of a Swarm sound component. Instances share PCM, never a cursor.
#[derive(Clone)]
pub(crate) struct PreparedSwarmSound {
    /// `None` when the mixer quality closes the event.
    voice: Option<Reading>,
    ends: bool,
    interval: f32,
    attack_frames: u64,
    release_frames: u64,
}

impl PreparedSwarmSound {
    /// Whether the voice falls silent without a stop.
    pub(crate) fn ends(&self) -> bool {
        self.ends
    }

    /// The voice, `None` for an event without one, or the reading to wait for.
    fn voice(&self) -> std::result::Result<Option<&Resident>, &Reading> {
        match &self.voice {
            Some(reading) => reading.get().map(Option::as_ref).ok_or(reading),
            None => Ok(None),
        }
    }
}

impl std::fmt::Debug for PreparedSwarmSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let voice = self.voice().ok().flatten();
        f.debug_struct("PreparedSwarmSound")
            .field("gain", &voice.map(|v| v.gain))
            .finish()
    }
}

impl PreparedSwarmSound {
    /// Starts an occurrence. While the samples are still being read it counts
    /// as active, and its voice starts with the first update after that.
    pub(crate) fn start(
        &self,
        mixer: &mut oh_audio::ObjectSounds,
        position: [f32; 3],
    ) -> Option<SwarmSoundInstance> {
        if !position.iter().all(|x| x.is_finite()) {
            return None;
        }
        let mut instance = SwarmSoundInstance {
            handle: None,
            waiting: None,
            interval: self.interval,
            release_frames: self.release_frames,
            elapsed: 0.,
            next_update: 0.,
            position,
        };
        match self.voice() {
            Ok(Some(voice)) => {
                instance.handle = self.play(voice, mixer, position)?;
            }
            Ok(None) => {}
            Err(_) => instance.waiting = Some(Box::new(self.clone())),
        }
        Some(instance)
    }

    /// The voice's handle, `None` inside for one that is not to be heard.
    /// `None` when the mixer refuses it.
    fn play(
        &self,
        voice: &Resident,
        mixer: &mut oh_audio::ObjectSounds,
        position: [f32; 3],
    ) -> Option<Option<u32>> {
        let source = audio_position(position);
        if voice
            .spatial
            .as_ref()
            .is_some_and(|spatial| mixer.culls(spatial, source))
        {
            return Some(None);
        }
        let Some(clip) = voice.next_clip(None) else {
            return Some(None);
        };
        let spatial = voice.spatial.clone();
        mixer
            .play_effect(clip, voice.gain, self.attack_frames, source, spatial)
            .map(Some)
    }
}

/// World space (Y up) to the native audio coordinate system.
pub(crate) fn audio_position([x, y, z]: [f32; 3]) -> [f32; 3] {
    [-x, z, y]
}

/// One occurrence of a sound component in an effect graph.
#[derive(Debug)]
pub(crate) struct SwarmSoundInstance {
    handle: Option<u32>,
    /// What to play once its samples are read.
    waiting: Option<Box<PreparedSwarmSound>>,
    release_frames: u64,
    interval: f32,
    elapsed: f32,
    next_update: f32,
    position: [f32; 3],
}

impl SwarmSoundInstance {
    pub(crate) fn is_active(&self, mixer: &oh_audio::ObjectSounds) -> bool {
        self.waiting.is_some() || self.handle.is_some_and(|handle| mixer.is_active(handle))
    }

    pub(crate) fn update(
        &mut self,
        mixer: &mut oh_audio::ObjectSounds,
        dt: f32,
        position: [f32; 3],
    ) {
        if let Some(sound) = &self.waiting {
            // A sound that does not follow its effect stays where it started.
            if self.interval > 0. {
                self.position = position;
            }
            let Ok(voice) = sound.voice() else {
                return;
            };
            self.handle = voice.and_then(|v| sound.play(v, mixer, self.position).flatten());
            self.waiting = None;
            return;
        }
        self.elapsed += dt;
        if self.interval <= 0. || self.elapsed <= self.next_update {
            return;
        }
        self.next_update = self.elapsed + self.interval;
        // Move the voice when any coordinate changes by more than 2^-16.
        if position
            .into_iter()
            .zip(self.position)
            .any(|(new, old)| (new - old).abs() > 1. / 65536.)
        {
            if let Some(handle) = self.handle {
                mixer.move_effect(handle, audio_position(position));
            }
            self.position = position;
        }
    }

    pub(crate) fn stop(self, mixer: &mut oh_audio::ObjectSounds, hard: bool) {
        if let Some(handle) = self.handle {
            mixer.stop_effect(handle, if hard { 0 } else { self.release_frames });
        }
    }
}

/// Converts an object voice's fade duration to output frames.
/// Negative and nonfinite durations give no fade.
fn fade_frames(seconds: f32) -> u64 {
    if seconds > 0. && seconds.is_finite() {
        (f64::from(seconds) * f64::from(oh_audio::SAMPLE_RATE)).round() as u64
    } else {
        0
    }
}

/// A missing Swarm attack starts at length 0. A missing release stops
/// the voice immediately.
fn envelope_frames(seconds: Option<f32>) -> Result<u64> {
    let seconds = seconds.unwrap_or(0.);
    anyhow::ensure!(seconds >= 0., "unsupported Swarm sound envelope");
    Ok((f64::from(seconds) * f64::from(oh_audio::SAMPLE_RATE)).round() as u64)
}

/// Swarm sound flags leave the voice unchanged. In Steam 1.67.2 the play
/// message considers only bits 0 and 1. Bit 0 is discarded and bit 1 maps
/// to property `0x0347538C`, which neither TS3W.exe nor TSLHost.dll reads.
/// The source position is always sent. The samples are read on another
/// thread; `part` names the sound in the report of unreadable ones.
pub(crate) fn prepare_swarm_sound(
    vfs: &'static Vfs,
    event: u64,
    location_update_delta: f32,
    part: String,
) -> Result<PreparedSwarmSound> {
    anyhow::ensure!(
        location_update_delta.is_finite(),
        "invalid Swarm location update interval"
    );
    let key = Tgi {
        instance: event,
        ..audio_tuning::event_key("")
    };
    let tuning = inherited(vfs, key)?
        .map_err(|check| anyhow::anyhow!("unsupported Swarm sound event: {check}"))?;
    let required = tuning.minimum_quality;
    // Check mixer quality only when the event supplies a minimum.
    if let Some(required) = required {
        if mixer_quality().context("unknown profile audio quality")? < required {
            return Ok(PreparedSwarmSound {
                voice: None,
                ends: true,
                interval: location_update_delta,
                attack_frames: 0,
                release_frames: 0,
            });
        }
    }
    let unsupported = || anyhow::anyhow!("unsupported Swarm resident sound {event:016X}");
    let outline = outline(vfs, key, &tuning).map_err(|_| unsupported())?;
    let voice = Reading::default();
    let prepared = PreparedSwarmSound {
        voice: Some(Arc::clone(&voice)),
        ends: !(tuning.out_of_range_fallback.unwrap_or(false)
            || tuning.out_of_range.unwrap_or(false)),
        interval: location_update_delta,
        attack_frames: envelope_frames(tuning.attack)?,
        release_frames: envelope_frames(tuning.release)?,
    };
    let promise = Promise(voice);
    read_later(Box::new(move || {
        // Nobody waits for a visual that was only checked or is gone.
        if Arc::strong_count(&promise.0) == 1 {
            return;
        }
        match read_samples(vfs, key, &tuning, outline) {
            Ok(Source::Resident(voice)) => {
                let _ = promise.0.set(Some(voice));
            }
            Ok(_) => report_unread(&part, &anyhow::anyhow!("no voice")),
            Err(error) => report_unread(&part, &error),
        }
    }));
    Ok(prepared)
}

#[cfg(test)]
impl Resident {
    fn clips(&self) -> &[Clip] {
        self.samples.clips.get().unwrap().as_ref().unwrap()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// Jobs of the reader thread that a test runs when it likes.
        pub(super) static HELD: RefCell<Option<Vec<Job>>> = const { RefCell::new(None) };
    }

    /// Event 1 has one short sample; the sample header of event 3 is cut.
    fn effect_sounds() -> Result<&'static Vfs> {
        let scratch = tempfile::tempdir()?;
        let mut package = PackageWriter::new();
        for (instance, snr) in [(1, short_snr()), (3, vec![4, 0, 0])] {
            let event = Tgi {
                instance,
                ..audio_tuning::event_key("")
            };
            let gain = 1f32.to_be_bytes();
            let record = tuning_record(&[(0x25DF_0108, 0x0D, 0, &gain)]);
            package.add(event, &record, false)?;
            let key = Tgi {
                type_id: AUDIO_SNR,
                ..event
            };
            package.add(key, &snr, false)?;
        }
        let file = scratch.path().join("effects.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Box::leak(Box::new(Vfs::new(vec![PackageSource::new(file, 0)])?));
        // The package stays open once it was read.
        let event = audio_tuning::event_key("");
        let resource = vfs.get(&Tgi {
            instance: 1,
            ..event
        });
        vfs.read(&resource.context("no event")?)?;
        Ok(vfs)
    }

    /// Keeps the readings of this thread back until [`held_reads`] hands them
    /// out, in the order they were asked for.
    pub(crate) fn hold_reads() {
        HELD.with(|held| *held.borrow_mut() = Some(Vec::new()));
    }

    pub(crate) fn held_reads() -> Vec<Box<dyn FnOnce() + Send>> {
        HELD.with(|held| held.borrow_mut().take().unwrap_or_default())
    }

    /// The short events `plain` and `placed`, of which only the second has a
    /// place in the world, and `cut`, whose sample header is cut.
    pub(crate) fn script_sounds() -> Result<&'static Vfs> {
        let scratch = tempfile::tempdir()?;
        let mut package = PackageWriter::new();
        let (gain, near, far) = (1f32.to_be_bytes(), 2f32.to_be_bytes(), 40f32.to_be_bytes());
        for (name, snr) in [
            ("plain", short_snr()),
            ("placed", short_snr()),
            ("cut", vec![4, 0, 0]),
        ] {
            let event = audio_tuning::event_key(name);
            let mut tuning: Vec<(u32, u16, u16, &[u8])> = vec![(0x25DF_0108, 0x0D, 0, &gain)];
            if name == "placed" {
                tuning.push((0x12D2_A4D4, 1, 0, &[1]));
                tuning.push((0x0F61_6B72, 0x0D, 0, &near));
                tuning.push((0x0359_3710, 0x0D, 0, &far));
            }
            package.add(event, &tuning_record(&tuning), false)?;
            let sample = Tgi {
                type_id: AUDIO_SNR,
                ..event
            };
            package.add(sample, &snr, false)?;
        }
        let file = scratch.path().join("sounds.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Box::leak(Box::new(Vfs::new(vec![PackageSource::new(file, 0)])?));
        // The package stays open once it was read.
        let event = vfs.get(&audio_tuning::event_key("plain"));
        vfs.read(&event.context("no event")?)?;
        Ok(vfs)
    }

    /// Prepares a sound whose samples stay unread until the job runs.
    fn held(vfs: &'static Vfs, event: u64, interval: f32) -> Result<(PreparedSwarmSound, Job)> {
        HELD.with(|held| *held.borrow_mut() = Some(Vec::new()));
        let sound = prepare_swarm_sound(vfs, event, interval, format!("event={event}"));
        let mut jobs = HELD.with(|held| held.borrow_mut().take().unwrap());
        Ok((sound?, jobs.pop().context("no reading was queued")?))
    }

    #[test]
    fn an_effect_sound_waits_for_its_samples_and_starts_where_the_effect_is() -> Result<()> {
        let vfs = effect_sounds()?;
        for (interval, place) in [(0.25, [-4., 6., 5.]), (0., [-1., 3., 2.])] {
            let (sound, read) = held(vfs, 1, interval)?;
            assert!(sound.ends());
            let mut mixer = oh_audio::ObjectSounds::default();
            let mut voice = sound.start(&mut mixer, [1., 2., 3.]).unwrap();
            voice.update(&mut mixer, 1., [4., 5., 6.]);
            // An effect that a script waits for goes on until its sound ends.
            assert!(voice.is_active(&mixer) && voice.handle.is_none());
            read();
            voice.update(&mut mixer, 0., [4., 5., 6.]);
            let handle = voice.handle.context("the voice did not start")?;
            assert_eq!(mixer.effect_position(handle), Some(place));
            assert!(voice.is_active(&mixer));
            mixer.advance_frames(48_000);
            mixer.process_completions();
            assert!(!voice.is_active(&mixer));
        }
        Ok(())
    }

    #[test]
    fn an_effect_sound_stopped_before_it_is_read_stays_silent() -> Result<()> {
        let (sound, read) = held(effect_sounds()?, 1, 0.)?;
        let mut mixer = oh_audio::ObjectSounds::default();
        for hard in [false, true] {
            let voice = sound.start(&mut mixer, [0.; 3]).unwrap();
            voice.stop(&mut mixer, hard);
        }
        let mut again = sound.start(&mut mixer, [0.; 3]).unwrap();
        read();
        again.update(&mut mixer, 0., [0.; 3]);
        let first = oh_audio::ObjectSounds::default().play_effect(
            ResidentPcm::new(vec![0.; 16].into(), 48_000, None).unwrap(),
            1.,
            0,
            [0.; 3],
            None,
        );
        // Only the last start took a voice.
        assert_eq!(again.handle, first);
        Ok(())
    }

    #[test]
    fn an_effect_sound_that_cannot_be_read_ends() -> Result<()> {
        let vfs = effect_sounds()?;
        let mut mixer = oh_audio::ObjectSounds::default();
        for (event, lost) in [(3, false), (1, true)] {
            let (sound, read) = held(vfs, event, 0.)?;
            let mut voice = sound.start(&mut mixer, [0.; 3]).unwrap();
            assert!(voice.is_active(&mixer));
            if lost {
                drop(read);
            } else {
                read();
            }
            voice.update(&mut mixer, 0., [0.; 3]);
            assert!(!voice.is_active(&mixer));
            // A later start of the effect does not fail either.
            let again = sound.start(&mut mixer, [0.; 3]).unwrap();
            assert!(!again.is_active(&mixer));
        }
        Ok(())
    }

    /// Splits what every start of an effect took for its sound into the part
    /// that stays in the call and the samples, which are read later.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "reads the installed audio events"]
    fn installed_effect_sounds_leave_their_samples_to_the_reader() -> Result<()> {
        let vfs = crate::resources::player_vfs()?;
        let kind = audio_tuning::event_key("");
        let (mut events, mut call, mut later) = (0, Vec::new(), Vec::new());
        for resource in vfs.iter_type(kind.type_id) {
            let key = resource.tgi();
            if key.group != kind.group {
                continue;
            }
            HELD.with(|held| *held.borrow_mut() = Some(Vec::new()));
            let since = std::time::Instant::now();
            let sound = prepare_swarm_sound(vfs, key.instance, 0.25, String::new());
            let took = since.elapsed().as_secs_f64() * 1e3;
            let jobs = HELD.with(|held| held.borrow_mut().take().unwrap());
            let Ok(sound) = sound else { continue };
            call.push((took, key.instance));
            let since = std::time::Instant::now();
            jobs.into_iter().for_each(|job| job());
            later.push((since.elapsed().as_secs_f64() * 1e3, key.instance));
            events += 1;
            drop(sound);
        }
        for (name, times) in [("call", &mut call), ("samples", &mut later)] {
            times.sort_by(|a, b| b.0.total_cmp(&a.0));
            let sum: f64 = times.iter().map(|t| t.0).sum();
            let top: Vec<_> = times
                .iter()
                .take(5)
                .map(|(ms, event)| format!("{ms:.1} ({event:016X})"))
                .collect();
            eprintln!(
                "{events} events, {name}: {sum:.0} ms, longest {}",
                top.join(", ")
            );
        }
        Ok(())
    }

    #[test]
    fn the_reader_thread_outlives_a_panic() {
        let (sender, results) = mpsc::channel();
        on_reader_thread(Box::new(|| std::panic::resume_unwind(Box::new(()))));
        on_reader_thread(Box::new(move || {
            sender
                .send(thread::current().name() == Some("effect-sounds"))
                .unwrap();
        }));
        let wait = std::time::Duration::from_secs(30);
        assert_eq!(results.recv_timeout(wait), Ok(true));
    }

    #[test]
    fn the_sim_shift_follows_voice_pitch_and_age() {
        let shift = oh_audio::ResponseCurve::new(&[0., 0.8, 1., 1.2]).unwrap();
        let age = oh_audio::ResponseCurve::new(&[4., 0., 5., -0.1, 6., -0.2]).unwrap();
        let at = |pitch, years| sim_shift(Some(&shift), Some(&age), pitch, years).unwrap();
        assert!((at(0.5, 2.) - 1.0).abs() < 1e-6);
        assert!((at(0.5, 6.) - 0.92).abs() < 1e-6);
        assert!((at(0.1, 6.) - 0.8).abs() < 1e-6);
        assert!((at(2., 0.) - 1.2).abs() < 1e-6);
        assert_eq!(sim_shift(None, Some(&age), 0.5, 2.), None);
        assert!((sim_shift(Some(&shift), None, 0.25, 6.).unwrap() - 0.9).abs() < 1e-6);
    }

    #[test]
    fn volume_sliders_scale_their_groups() {
        let name = |text: &str| {
            text.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
                hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
            })
        };
        for (index, group) in ["sfx", "vox", "music", "ambience", "gamepause"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(SYSTEM_GROUPS[index], name(group));
        }
        assert_eq!(slider_gain(None, None), 1.);
        assert_eq!(slider_gain(Some(51), None), 0.2);
        assert_eq!(slider_gain(Some(400), Some(0)), 1.);
        assert_eq!(slider_gain(Some(-3), None), 0.);
        assert_eq!(slider_gain(Some(255), Some(1)), 0.);
    }
    use oh_audio::ObjectSounds;
    use oh_dbpf::PackageWriter;
    use oh_vfs::{GameInstall, Source as PackageSource};

    #[test]
    fn undecodable_samples_never_start_a_voice() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("motor_test_lp");
        let sample = Tgi {
            type_id: AUDIO_SNR,
            group: event.group,
            instance: 99,
        };
        for count in [1u32, 2] {
            let mut bytes = 3u32.to_be_bytes().to_vec();
            bytes.extend([0xB2, 0x55, 0x09, 0x53, 0, 9, 0, 0, 0, 0, 0, 3]);
            bytes.extend([0x25, 0xDF, 1, 8, 0, 0x0D, 0, 0]);
            bytes.extend(1f32.to_be_bytes());
            bytes.extend([0x70, 0x1E, 0xD9, 0x1E, 3, 0xE8, 0, 0x9C]);
            bytes.extend(count.to_be_bytes());
            bytes.extend(16u32.to_be_bytes());
            for _ in 0..count {
                bytes.extend(sample.instance.to_le_bytes());
                bytes.extend(u32::MAX.to_le_bytes());
                bytes.extend(0u32.to_le_bytes());
            }
            let mut package = PackageWriter::new();
            package.add(event, &bytes, false)?;
            package.add(sample, b"unsupported audio container", false)?;
            let file = scratch.path().join(format!("{count}.package"));
            std::fs::write(&file, package.finish()?)?;
            let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
            assert!(matches!(
                resolve(&vfs, "motor_test_lp", Some(1))?,
                Source::QualityRejected
            ));
            assert!(resolve(&vfs, "motor_test_lp", Some(3)).is_err());
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed EP10 waterfall audio"]
    fn installed_swarm_sound_instances_mix_and_stop_independently() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let game = GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = Box::leak(Box::new(Vfs::new(game.sources().to_vec())?));
        let sound = prepare_swarm_sound(vfs, 0x7C97_319A_25C3_9CDA, 0.25, String::new())?;
        assert_eq!(sound.voice().ok().flatten().unwrap().gain, 0.3);
        let mut mixer = ObjectSounds::default();
        let mut reference = ObjectSounds::default();
        let mut first = sound.start(&mut mixer, [0.; 3]).unwrap();
        let second = sound.start(&mut mixer, [0.; 3]).unwrap();
        assert_ne!(first.handle, second.handle);
        assert_eq!(mixer.reserve(99, "ordinary"), 1);
        first.update(&mut mixer, 0.125, [1., 2., 3.]);
        assert_eq!(
            mixer.effect_position(first.handle.unwrap()),
            Some([-1., 3., 2.])
        );
        first.update(&mut mixer, 0.25, [4., 5., 6.]);
        assert_eq!(
            mixer.effect_position(first.handle.unwrap()),
            Some([-1., 3., 2.])
        );
        first.update(&mut mixer, 0.125, [4., 5., 6.]);
        assert_eq!(
            mixer.effect_position(first.handle.unwrap()),
            Some([-4., 6., 5.])
        );
        sound.start(&mut reference, [0.; 3]).unwrap();
        let mut both = [[0.; 2]; 128];
        let mut one = [[0.; 2]; 128];
        mixer.render(&mut both);
        reference.render(&mut one);
        assert!(one.iter().any(|frame| frame[0] != 0.));
        assert!(both
            .iter()
            .zip(one)
            .all(|(two, single)| two[0] == single[0] * 2.));
        assert_eq!(
            (sound.attack_frames, sound.release_frames),
            (28_800, 36_000)
        );
        // Let both resident voices finish their linear attack before checking the tail.
        mixer.advance_frames(sound.attack_frames);
        reference.advance_frames(sound.attack_frames);
        first.stop(&mut mixer, false);
        let mut early = [[0.; 2]; 64];
        let mut solo = [[0.; 2]; 64];
        mixer.render(&mut early);
        reference.render(&mut solo);
        for (n, (actual, base)) in early.iter().zip(solo).enumerate() {
            let expected = base[0] * (2. - n as f32 / sound.release_frames as f32);
            assert!((actual[0] - expected).abs() < 0.000001);
        }
        mixer.advance_frames(sound.release_frames - 64);
        reference.advance_frames(sound.release_frames - 64);
        let mut remaining = [[0.; 2]; 128];
        let mut expected = [[0.; 2]; 128];
        mixer.render(&mut remaining);
        reference.render(&mut expected);
        assert_eq!(remaining, expected);
        second.stop(&mut mixer, true);
        let mut stopped = [[0.; 2]; 128];
        mixer.render(&mut stopped);
        assert_eq!(stopped, [[0.; 2]; 128]);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed Steam audio packages and the P01 profile"]
    fn installed_fridge_obeys_quality_and_plays_the_resident_loop() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let game = GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = Vfs::new(game.sources().to_vec())?;
        let name = "fridge_running_norm_lp";
        // The profile's own setting only has to be a valid level; both
        // sides of the event's threshold are checked explicitly.
        assert!(mixer_quality().is_some_and(|q| (1..=3).contains(&q)));
        assert!(matches!(
            resolve(&vfs, name, Some(1))?,
            Source::QualityRejected
        ));
        let Source::Resident(voice) = resolve(&vfs, name, Some(3))? else {
            anyhow::bail!("expected the installed resident voice at high quality")
        };
        assert_eq!(voice.gain, 0.15);
        let mut mixer = ObjectSounds::default();
        let handle = mixer.reserve_event(7, name, true);
        assert!(mixer.play_resident(7, handle, voice.next_clip(None).unwrap(), voice.gain));
        let mut start = [[0.; 2]; 1024];
        mixer.render(&mut start);
        assert!(start.iter().any(|frame| frame[0] != 0.));
        // Two complete 57,567-frame loops are exactly 172,701 mixer frames.
        mixer.advance_frames(172_701 - start.len() as u64);
        let mut repeated = [[0.; 2]; 1024];
        mixer.render(&mut repeated);
        assert_eq!(repeated, start);
        Ok(())
    }

    fn tuning_record(properties: &[(u32, u16, u16, &[u8])]) -> Vec<u8> {
        let mut bytes = (properties.len() as u32).to_be_bytes().to_vec();
        for (key, kind, flags, value) in properties {
            bytes.extend(key.to_be_bytes());
            bytes.extend(kind.to_be_bytes());
            bytes.extend(flags.to_be_bytes());
            bytes.extend(*value);
        }
        bytes
    }

    fn parent_value(instance: u64) -> Vec<u8> {
        let mut value = instance.to_le_bytes().to_vec();
        value.extend(u32::MAX.to_le_bytes());
        value.extend(0u32.to_le_bytes());
        value
    }

    /// A package whose only record is a suppression marker.
    pub(crate) fn marker_package(key: Tgi) -> Result<Vec<u8>> {
        let mut package = PackageWriter::new();
        package.add(key, &[0], false)?;
        let mut bytes = package.finish()?;
        // A stored size of one with this expanded size marks a removed copy.
        let size = bytes.len() - 8;
        bytes[size..size + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        Ok(bytes)
    }

    fn sample_list(instances: &[u64], group: u32) -> Vec<u8> {
        let mut value = (instances.len() as u32).to_be_bytes().to_vec();
        value.extend(16u32.to_be_bytes());
        for instance in instances {
            value.extend(instance.to_le_bytes());
            value.extend(u32::MAX.to_le_bytes());
            value.extend(group.to_le_bytes());
        }
        value
    }

    /// Mono XAS at 48 kHz without the loop flag: 100 frames, one packet.
    fn short_snr() -> Vec<u8> {
        let mut snr = Vec::new();
        for word in [0x0400_bb80u32, 100, 84, 100] {
            snr.extend(word.to_be_bytes());
        }
        snr.resize(92, 0);
        snr[17] = 0x40;
        snr
    }

    #[test]
    fn a_play_that_draws_an_absent_sample_has_no_voice() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let sample = |instance, group| Tgi {
            type_id: AUDIO_SNR,
            group,
            instance,
        };
        let gain = 0.5f32.to_be_bytes();
        let events: [(&str, &[u64]); 3] = [
            ("removed_test", &[1]),
            ("missing_test", &[3]),
            ("mixed_test", &[1, 2]),
        ];
        let mut base = PackageWriter::new();
        for (name, samples) in events {
            let record = tuning_record(&[
                (0x25DF_0108, 0x0D, 0, &gain),
                (
                    0x701E_D91E,
                    0x03E8,
                    0x009C,
                    &sample_list(samples, 0x1000_0000),
                ),
            ]);
            base.add(audio_tuning::event_key(name), &record, false)?;
        }
        // Sample 1 is removed from its expansion group by the package above;
        // neither the older copy nor the one in the base group replaces it.
        base.add(sample(1, 0x1014_07EC), &short_snr(), false)?;
        base.add(sample(1, 0x0014_07EC), &short_snr(), false)?;
        base.add(sample(2, 0x1014_07EC), &short_snr(), false)?;
        let files = [
            ("base.package", base.finish()?),
            ("delta.package", marker_package(sample(1, 0x1014_07EC))?),
        ];
        let mut sources = Vec::new();
        for (priority, (name, bytes)) in files.into_iter().enumerate() {
            let file = scratch.path().join(name);
            std::fs::write(&file, bytes)?;
            sources.push(PackageSource::new(file, priority as i32));
        }
        let vfs = Vfs::new(sources)?;
        let marker = vfs.get(&sample(1, 0x1014_07EC)).context("no marker")?;
        assert!(suppressed(&vfs.read(&marker).unwrap_err()));

        for name in ["removed_test", "missing_test"] {
            let Source::Resident(voice) = resolve(&vfs, name, Some(3))? else {
                panic!("{name} resolves although its sample is absent");
            };
            assert!(voice.next_voice().is_none());
        }
        // The other sample still plays: each play draws for itself.
        let Source::Resident(voice) = resolve(&vfs, "mixed_test", Some(3))? else {
            panic!("an event with one absent sample resolves");
        };
        let mut sounding = 0;
        for _ in 0..20 {
            sounding += i32::from(voice.next_voice().is_some());
        }
        assert_eq!(sounding, 10);
        Ok(())
    }

    #[test]
    fn an_event_without_a_sample_list_plays_the_sample_of_its_own_instance() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let gain = 0.5f32.to_be_bytes();
        let song = audio_tuning::event_key("song_test");
        let mut package = PackageWriter::new();
        let record = tuning_record(&[(0x25DF_0108, 0x0D, 0, &gain)]);
        for name in ["song_test", "other_test"] {
            package.add(audio_tuning::event_key(name), &record, false)?;
        }
        let snr = Tgi {
            type_id: AUDIO_SNR,
            ..song
        };
        package.add(snr, &short_snr(), false)?;
        // Another player than the SNR one is not modelled.
        for (name, player) in [("resident_test", AUDIO_SNR), ("custom_test", 0xB695_ED7A)] {
            let record = tuning_record(&[
                (0x25DF_0108, 0x0D, 0, &gain),
                (0x6610_C2BD, 0x0A, 0, &player.to_be_bytes()),
            ]);
            package.add(audio_tuning::event_key(name), &record, false)?;
        }
        let file = scratch.path().join("songs.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        for (name, sounds) in [
            ("song_test", true),
            ("other_test", false),
            ("resident_test", false),
        ] {
            let Source::Resident(voice) = resolve(&vfs, name, Some(3))? else {
                panic!("{name} resolves");
            };
            assert_eq!(voice.next_voice().is_some(), sounds);
        }
        assert!(matches!(
            resolve(&vfs, "custom_test", Some(3))?,
            Source::Unsupported("sample_player")
        ));
        Ok(())
    }

    /// An event whose sample is sound and one whose sample is corrupt.
    pub(crate) fn sound_and_corrupt() -> Result<[Source; 2]> {
        let scratch = tempfile::tempdir()?;
        let mut package = PackageWriter::new();
        let mut corrupt = short_snr();
        corrupt[16] |= 15;
        for (name, snr) in [("song_test", short_snr()), ("corrupt_test", corrupt)] {
            let event = audio_tuning::event_key(name);
            let gain = 1f32.to_be_bytes();
            package.add(
                event,
                &tuning_record(&[(0x25DF_0108, 0x0D, 0, &gain)]),
                false,
            )?;
            let key = Tgi {
                type_id: AUDIO_SNR,
                ..event
            };
            package.add(key, &snr, false)?;
        }
        let file = scratch.path().join("songs.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        // The voices need nothing of the VFS any more.
        Ok([
            resolve(&vfs, "song_test", Some(3))?,
            resolve(&vfs, "corrupt_test", Some(3))?,
        ])
    }

    #[test]
    fn a_sound_plays_from_its_package_and_a_corrupt_one_is_reported() -> Result<()> {
        // Readers of other tests would collect the report.
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        take_failed_samples();
        for (voice, heard) in sound_and_corrupt()?.into_iter().zip([true, false]) {
            let Source::Resident(voice) = voice else {
                panic!("a sound with a valid header resolves");
            };
            let (clip, gain) = voice.next_voice().context("no voice")?;
            let mut sounds = oh_audio::ObjectSounds::default();
            let handle = sounds.reserve(7, "song_test");
            assert!(sounds.play_resident(7, handle, clip, gain));
            let mut out = [[0f32; 2]; 99];
            sounds.render(&mut out);
            assert_eq!(out.iter().any(|frame| frame[0] != 0.), heard);
            assert_eq!(take_failed_samples().is_empty(), heard);
            assert!(sounds.take_finished().is_empty());
            sounds.render(&mut out[..1]);
            assert_eq!(sounds.take_finished(), [(handle, Some(7))]);
        }
        Ok(())
    }

    /// Names in the XML data of a mount that name an audio event, with the
    /// variants scripts derive from compositions, songs and ringtones.
    fn data_sound_names(vfs: &Vfs) -> std::collections::BTreeSet<String> {
        const XML: u32 = 0x0333_406C;
        let mut names = std::collections::BTreeSet::new();
        for resource in vfs.iter_type(XML) {
            let Ok(bytes) = vfs.read(&resource) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let values = text.split(['"', '<', '>', ',']).map(str::trim);
            let words = text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            names.extend(
                values
                    .chain(words)
                    .filter(|name| (3..=64).contains(&name.len()) && name.is_ascii())
                    .map(str::to_ascii_lowercase),
            );
        }
        let mut derived = Vec::new();
        for name in &names {
            derived.extend(["_mp3player", "_ui"].map(|end| format!("{name}{end}")));
            for part in ["_hi", "_med", "_lo"] {
                let variant = name.replace("_hi", part);
                if let Some(rest) = variant.strip_prefix("guitar_") {
                    derived.push(format!("guitar_e_{rest}"));
                }
                derived.push(variant);
            }
        }
        names.extend(derived);
        names.retain(|name| {
            let key = audio_tuning::event_key(name);
            !vfs.instance_matches(key.type_id, key.instance).is_empty()
        });
        names
    }

    /// Resolves and decodes every sound name in the installed game data.
    /// Prints counts, sizes and event names only.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR; decodes all named audio"]
    fn installed_sound_names_from_game_data_resolve() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let install = GameInstall::discover_with_user_content(&game, None)?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        // The travel music of one pack, which scripts name, is the only
        // resident loop with an introduction.
        let named = std::iter::once("sims3_ep9_load_loop".to_owned());
        let names: Vec<_> = named.chain(data_sound_names(&vfs)).collect();
        let (next, results) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
        // Whether the sample is there; an error when it does not decode.
        let decode = |clip: &Clip| {
            let Clip::Stored(sample) = clip else {
                return Ok(false);
            };
            let (stream, header) = (sample.open()?, sample.header);
            let mut block = vec![0.; 48_000 * header.channels];
            for first in (0..header.frames).step_by(48_000) {
                let count = (header.frames - first).min(48_000);
                stream.read(first, &mut block[..count * header.channels])?;
            }
            Ok(true)
        };
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let outcome = match resolve(&vfs, name, Some(3)) {
                            Ok(Source::Resident(voice)) => {
                                voice.clips().iter().map(decode).collect()
                            }
                            Ok(Source::Unsupported(check)) => Err(anyhow::anyhow!(check)),
                            Ok(_) => Ok(vec![false]),
                            Err(error) => Err(error),
                        };
                        results.lock().unwrap().push((outcome, name.as_str()));
                    }
                });
            }
        });
        let mut results = results.into_inner().unwrap();
        results.sort_unstable_by_key(|(_, name)| *name);
        let (mut absent, mut refused) = (Vec::new(), Vec::new());
        for (outcome, name) in results {
            match outcome {
                Ok(samples) => {
                    let missing = samples.iter().filter(|present| !**present).count();
                    if missing > 0 {
                        absent.push(format!("{name} {missing}/{}", samples.len()));
                    }
                }
                Err(check) => refused.push(format!("{name}: {check:#}")),
            }
        }
        println!("playable: {} names", names.len());
        println!("playable absent samples: {absent:?}");
        println!("playable refused: {refused:?}");
        // The user's own music has another player, chosen by the player.
        assert_eq!(
            refused,
            [
                "base_custom: sample_player",
                "base_custom_wired: sample_player"
            ]
        );
        // A patch removed its only sample; see the test below.
        assert!(absent.iter().any(|name| name == "guitar_e_playia 1/1"));
        Ok(())
    }

    #[test]
    fn external_object_audio_uses_the_snr_group_and_instance() -> Result<()> {
        let sample = Tgi {
            type_id: u32::MAX,
            group: 0x5800_0000,
            instance: 7,
        };
        let tuning = audio_tuning::Tuning {
            samples: Some(vec![sample]),
            gain: Some(1.),
            ..Default::default()
        };
        let key = Tgi {
            type_id: AUDIO_SNR,
            group: sample_group(sample.group),
            ..sample
        };
        let sns = Tgi {
            type_id: AUDIO_SNS,
            ..key
        };
        let mut package = PackageWriter::new();
        // One mono MPEG-1 stream with four silent granules in a final block.
        let words = |a: u32, b: u32| [a.to_be_bytes(), b.to_be_bytes()].concat();
        package.add(key, &words(0x0500_0000 | 44_100, 0x4000_0000 | 100), false)?;
        let mut payload = words(0x8000_0000 | 64, 100);
        for second in [false, true, false, true] {
            payload.extend([0, 0xcc, u8::from(second) << 7]);
            payload.extend([0; 7]);
        }
        payload.resize(64, 0);
        package.add(sns, &payload, false)?;
        package.add(
            Tgi {
                group: sample_group(0),
                ..sns
            },
            &[0; 8],
            false,
        )?;
        let scratch = tempfile::tempdir()?;
        let file = scratch.path().join("stream.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        let descriptor = audio_tuning::event_key("test_stream");
        let Ok(outline) = outline(&vfs, descriptor, &tuning) else {
            panic!("the event must be playable");
        };
        let Source::Resident(voice) = read_samples(&vfs, descriptor, &tuning, outline)? else {
            panic!("streamed sample must be available to the mixer");
        };
        assert_eq!(voice.next_clip(None).unwrap().channels(), 1);
        Ok(())
    }

    #[test]
    fn one_shot_samples_play_once_and_complete_the_event() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("door_test_close");
        let sample = Tgi {
            type_id: AUDIO_SNR,
            group: event.group,
            instance: 0x77,
        };
        let mut samples = 1u32.to_be_bytes().to_vec();
        samples.extend(16u32.to_be_bytes());
        samples.extend(sample.instance.to_le_bytes());
        samples.extend(u32::MAX.to_le_bytes());
        samples.extend(0u32.to_le_bytes());
        let record = tuning_record(&[
            (0x25DF_0108, 0x0D, 0, &0.5f32.to_be_bytes()),
            (0x701E_D91E, 0x03E8, 0x009C, &samples),
        ]);
        // Mono XAS at 48 kHz without the loop flag: 100 frames, one packet.
        let mut snr = Vec::new();
        for word in [0x0400_bb80u32, 100, 84, 100] {
            snr.extend(word.to_be_bytes());
        }
        snr.resize(92, 0);
        snr[17] = 0x40;
        let mut package = PackageWriter::new();
        package.add(event, &record, false)?;
        package.add(sample, &snr, false)?;
        let file = scratch.path().join("one_shot.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        let Source::Resident(voice) = resolve(&vfs, "door_test_close", Some(1))? else {
            panic!("a one-shot sample resolves to a resident voice");
        };
        assert_eq!(voice.gain, 0.5);
        // Without voice-limit properties the event keeps the defaults.
        assert_eq!(voice.polyphony, oh_audio::Polyphony::default());
        let mut sounds = ObjectSounds::default();
        let handle = sounds.reserve_event(7, "door_test_close", false);
        assert!(sounds.play_resident(7, handle, voice.next_clip(None).unwrap(), voice.gain));
        let mut frames = vec![[0f32; 2]; 120];
        sounds.render(&mut frames);
        // The first frame carries the sample; after 100 frames the voice is
        // gone and its handle is free again.
        assert!(frames[0][0] != 0.);
        assert!(frames[100..].iter().all(|f| *f == [0., 0.]));
        assert_eq!(sounds.reserve(8, "next"), handle + 1);
        sounds.advance_frames(1);
        assert!(!sounds.stop_handle(handle));
        Ok(())
    }

    fn strings(texts: &[&str]) -> Vec<u8> {
        let mut value = (texts.len() as u32).to_be_bytes().to_vec();
        value.extend(16u32.to_be_bytes());
        for text in texts {
            value.extend((text.len() as u32).to_be_bytes());
            value.extend(text.as_bytes());
        }
        value
    }

    #[test]
    fn ambient_layers_follow_the_world_list() -> Result<()> {
        use oh_audio::ambience::{Placement, Target};
        use oh_formats::audio_layers::name_hash;
        let scratch = tempfile::tempdir()?;
        let manager = tuning_record(&[
            (
                name_hash("layers"),
                0x12,
                0x009C,
                &strings(&["layer_plain"]),
            ),
            (
                name_hash("layers_IslaParadiso_seasons"),
                0x12,
                0x009C,
                &strings(&["layer_rain", "layer_missing", "layer_plain"]),
            ),
        ]);
        let mut sound = 1u32.to_be_bytes().to_vec();
        sound.extend(16u32.to_be_bytes());
        sound.extend(parent_value(0xC0FFEE));
        let curve = {
            let mut v = 4u32.to_be_bytes().to_vec();
            v.extend(4u32.to_be_bytes());
            for x in [0f32, 1., 1., 0.] {
                v.extend(x.to_be_bytes());
            }
            v
        };
        let rain = tuning_record(&[
            (
                name_hash("type"),
                0x0A,
                0,
                &name_hash("global").to_be_bytes(),
            ),
            (name_hash("sound"), 0x03E8, 0x001C, &sound),
            (name_hash("delay"), 0x0D, 0, &1f32.to_be_bytes()),
            (name_hash("polyphony"), 0x0D, 0, &1f32.to_be_bytes()),
            (
                name_hash("primitives"),
                0x12,
                0x009C,
                &strings(&["isenabled:israin", "isenabled:undersea:underseacurve"]),
            ),
            (name_hash("underseacurve"), 0x0D, 0x009C, &curve),
        ]);
        let plain = tuning_record(&[(name_hash("gain"), 0x0D, 0, &1f32.to_be_bytes())]);
        let mut package = PackageWriter::new();
        package.add(audio_tuning::event_key("ambiencemanager"), &manager, false)?;
        package.add(audio_tuning::event_key("layer_rain"), &rain, false)?;
        package.add(audio_tuning::event_key("layer_plain"), &plain, false)?;
        let file = scratch.path().join("ambience.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        let layers = ambient_layers(&vfs, Some("IslaParadiso"), &["_seasons"])?;
        // The missing name and the record that is not a layer are skipped.
        assert_eq!(layers.len(), 1);
        let layer = &layers[0];
        assert_eq!(layer.placement, Placement::Global);
        assert_eq!(
            (layer.event, layer.delay, layer.polyphony),
            (0xC0FFEE, 1., 1)
        );
        assert_eq!(layer.switches.len(), 2);
        assert!(layer.switches.iter().all(|s| s.target == Target::Enabled));
        assert!(layer.switches[0].curve.is_none());
        assert_eq!(
            layer.switches[1].curve.as_ref().map(|c| c.evaluate(1.)),
            Some(0.)
        );
        // Another world falls back to the plain list.
        assert!(ambient_layers(&vfs, Some("Riverview"), &[])?.is_empty());
        Ok(())
    }

    #[test]
    fn expansion_copies_are_found_by_instance_in_package_priority() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("stove_test");
        let pack = Tgi {
            group: 0x7800_0000 | event.group,
            ..event
        };
        let parent = Tgi {
            instance: 0x91,
            ..pack
        };
        let gain = |value: f32| (0x25DF_0108u32, 0x0Du16, 0u16, value.to_be_bytes().to_vec());
        let encode = |r: &[(u32, u16, u16, Vec<u8>)]| {
            tuning_record(
                &r.iter()
                    .map(|(k, t, f, v)| (*k, *t, *f, v.as_slice()))
                    .collect::<Vec<_>>(),
            )
        };
        let parent_ref = (0x5F63_17D5u32, 0x03E8u16, 0x001Cu16, {
            let mut v = 1u32.to_be_bytes().to_vec();
            v.extend(16u32.to_be_bytes());
            v.extend(parent_value(parent.instance));
            v
        });
        let write = |name: &str, entries: &[(Tgi, Vec<u8>)]| -> Result<std::path::PathBuf> {
            let mut package = PackageWriter::new();
            for (key, bytes) in entries {
                package.add(*key, bytes, false)?;
            }
            let file = scratch.path().join(name);
            std::fs::write(&file, package.finish()?)?;
            Ok(file)
        };
        let base = write("base.package", &[(event, encode(&[gain(0.5)]))])?;
        // The pack's copy lives in its own group and inherits its gain from
        // a parent that only the pack carries; an unreadable copy in an
        // even higher package is passed over.
        let addon = write(
            "addon.package",
            &[
                (pack, encode(std::slice::from_ref(&parent_ref))),
                (parent, encode(&[gain(0.25)])),
            ],
        )?;
        let broken = write(
            "broken.package",
            &[(
                Tgi {
                    group: 0x0800_0000 | event.group,
                    ..event
                },
                vec![0, 0, 0, 9],
            )],
        )?;
        let vfs = Vfs::new(vec![
            PackageSource::new(&base, 0),
            PackageSource::new(&addon, 10),
            PackageSource::new(&broken, 20),
        ])?;
        let EventStream::Present(found) = event_stream(&vfs, "stove_test")? else {
            panic!("the pack's copy is found");
        };
        assert_eq!(found.tgi(), pack);
        let tuning = inherited(&vfs, event)?.map_err(anyhow::Error::msg)?;
        assert_eq!(tuning.gain, Some(0.25));
        // Without the pack the base copy is the event again.
        let vfs = Vfs::new(vec![PackageSource::new(&base, 0)])?;
        let tuning = inherited(&vfs, pack)?.map_err(anyhow::Error::msg)?;
        assert_eq!(tuning.gain, Some(0.5));
        Ok(())
    }

    #[test]
    fn a_parent_that_no_package_supplies_ends_the_chain() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("orphan_test");
        let mut parent = 1u32.to_be_bytes().to_vec();
        parent.extend(16u32.to_be_bytes());
        parent.extend(parent_value(0x5150));
        let record = tuning_record(&[
            (0x25DF_0108, 0x0D, 0, &0.75f32.to_be_bytes()),
            (0x5F63_17D5, 0x03E8, 0x001C, &parent),
        ]);
        let mut package = PackageWriter::new();
        package.add(event, &record, false)?;
        let file = scratch.path().join("orphan.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        let tuning = inherited(&vfs, event)?.map_err(anyhow::Error::msg)?;
        assert_eq!(tuning.gain, Some(0.75));
        assert_eq!(tuning.parent, None);
        assert_eq!(tuning.max_distance, None);
        Ok(())
    }

    /// Every installed audio record in the audio group of any pack is
    /// looked up by instance; prints only counts.
    #[test]
    #[ignore = "requires local Steam 1.67.2 game content"]
    fn installed_events_resolve_across_expansion_groups() -> Result<()> {
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let install = oh_vfs::GameInstall::discover_with_user_content(&game, None)?;
        let scratch = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
        let base = audio_tuning::event_key("");
        let instances: std::collections::BTreeSet<u64> = vfs
            .iter_type(base.type_id)
            .filter(|r| r.tgi().group & 0x00FF_FFFF == base.group)
            .map(|r| r.tgi().instance)
            .collect();
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        let mut broken = std::collections::BTreeMap::<String, (usize, u64)>::new();
        for &instance in &instances {
            let key = Tgi { instance, ..base };
            let exact_only = vfs.instance_matches(base.type_id, instance).len() == 1
                && vfs.get(&key).is_some_and(|r| vfs.read(&r).is_ok());
            *counts.entry("exact key only").or_default() += usize::from(exact_only);
            let found = match catalog_record(&vfs, key)? {
                CatalogRecord::Deleted => "deleted",
                CatalogRecord::Missing => "missing",
                CatalogRecord::Unreadable => "unreadable",
                CatalogRecord::Present(resource, _) => {
                    if resource.tgi().group != base.group {
                        *counts.entry("pack copy wins").or_default() += 1;
                    }
                    match inherited(&vfs, resource.tgi()) {
                        Ok(Ok(tuning)) => match tuning.samples.as_deref() {
                            Some(samples) if !samples.is_empty() => {
                                let at = |group| {
                                    samples.iter().all(|sample| {
                                        vfs.get(&Tgi {
                                            type_id: AUDIO_SNR,
                                            group,
                                            instance: sample.instance,
                                        })
                                        .is_some()
                                    })
                                };
                                let elsewhere = || {
                                    samples.iter().all(|sample| {
                                        !vfs.instance_matches(AUDIO_SNR, sample.instance).is_empty()
                                    })
                                };
                                if at(resource.tgi().group) {
                                    "samples in record group"
                                } else if at(base.group) {
                                    "samples only in base group"
                                } else if elsewhere() {
                                    "samples in another group"
                                } else {
                                    "samples missing"
                                }
                            }
                            _ => "no samples",
                        },
                        Ok(Err(check)) => check,
                        Err(error) => {
                            let reason = format!("{error:#}");
                            let seen = broken.entry(reason).or_insert((0, instance));
                            seen.0 += 1;
                            "broken parent chain"
                        }
                    }
                }
            };
            *counts.entry(found).or_default() += 1;
        }
        println!("{} instances: {counts:?}", instances.len());
        for (reason, (count, first)) in &broken {
            println!("broken chain: {count} x {reason} (first {first:016X})");
        }
        assert!(broken.is_empty());
        Ok(())
    }

    /// The patches of the packs move sounds to the groups of the packs and
    /// remove the old copies. Every event has to stay, with all the samples
    /// it had, except five: their records name a sample by the removed key,
    /// and the sample manager looks up no other. Scripts reach the guitar
    /// ones through the compositions of the electric guitar.
    /// Prints only counts and instances.
    #[test]
    #[ignore = "requires local Steam 1.67.2 game content"]
    fn installed_patches_leave_no_event_without_its_samples() -> Result<()> {
        type Event = (&'static str, Vec<(Tgi, bool)>);
        fn event(vfs: &Vfs, instance: u64) -> Result<Event> {
            let key = Tgi {
                instance,
                ..audio_tuning::event_key("")
            };
            let resource = match catalog_record(vfs, key)? {
                CatalogRecord::Present(resource, _) => resource,
                CatalogRecord::Deleted => return Ok(("deleted", Vec::new())),
                CatalogRecord::Missing => return Ok(("missing", Vec::new())),
                CatalogRecord::Unreadable => return Ok(("unreadable", Vec::new())),
            };
            let tuning = match inherited(vfs, resource.tgi())? {
                Ok(tuning) => tuning,
                Err(check) => return Ok((check, Vec::new())),
            };
            let samples = tuning.samples.unwrap_or_default();
            let found = samples.iter().map(|sample| {
                let key = Tgi {
                    type_id: AUDIO_SNR,
                    group: sample_group(sample.group),
                    instance: sample.instance,
                };
                let read = vfs.get(&key).is_some_and(|row| vfs.read(&row).is_ok());
                (key, read)
            });
            Ok(("present", found.collect()))
        }

        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let install = oh_vfs::GameInstall::discover_with_user_content(&game, None)?;
        let patched = install.sources().to_vec();
        let mut plain = patched.clone();
        plain.retain(|source| {
            let mut parts = source.path().components();
            !parts.any(|part| part.as_os_str() == "DeltaPackages")
        });
        anyhow::ensure!(plain.len() < patched.len(), "no patch is mounted");
        let scratch = tempfile::tempdir()?;
        let new = Vfs::with_cache(patched, &scratch.path().join("new"))?;
        let old = Vfs::with_cache(plain, &scratch.path().join("old"))?;

        let base = audio_tuning::event_key("");
        let instances: std::collections::BTreeSet<u64> = old
            .iter_type(base.type_id)
            .map(|row| row.tgi().instance)
            .collect();
        // `guitar_e_playia` to `guitar_e_playid`, `vo_meteor_cringe_lpba_mc`.
        let silenced = [
            0x7421_64D2_9D75_2D3F,
            0xE02F_73A7_B0A1_CDC8,
            0xE02F_73A7_B0A1_CDC9,
            0xE02F_73A7_B0A1_CDCA,
            0xE02F_73A7_B0A1_CDCF,
        ];
        let mut states = std::collections::BTreeMap::new();
        let mut asked = std::collections::BTreeSet::new();
        let (mut whole, mut moved, mut lost) = (0, 0, Vec::new());
        for &instance in &instances {
            let (before, had) = event(&old, instance)?;
            let (after, has) = event(&new, instance)?;
            *states.entry((before, after)).or_insert(0) += 1;
            asked.extend(has.iter().map(|(key, _)| *key));
            let silent = |samples: &[(Tgi, bool)]| samples.iter().filter(|s| !s.1).count();
            let shrunk = has.len() < had.len() || silent(&has) > silent(&had);
            if (before == "present" && after != "present") || shrunk {
                let (all, now) = (had.len(), has.len());
                let (mute, muted) = (silent(&had), silent(&has));
                println!("LOST {instance:016X} {before} {all}/{mute} -> {after} {now}/{muted}");
                lost.push(instance);
            } else if !has.is_empty() {
                whole += 1;
                moved += usize::from(has != had);
            }
        }
        let mut removed = std::collections::BTreeMap::new();
        for row in new
            .iter_type(AUDIO_SNR)
            .filter(|row| new.read(row).is_err())
        {
            let key = row.tgi();
            if !old.get(&key).is_some_and(|row| old.read(&row).is_ok()) {
                continue;
            }
            let copies = new.instance_matches(AUDIO_SNR, key.instance);
            let copies: Vec<_> = copies.iter().filter(|row| new.read(row).is_ok()).collect();
            let used = copies.iter().any(|row| asked.contains(&row.tgi()));
            let state = match (asked.contains(&key), used, copies.is_empty()) {
                (true, ..) => "an event still names the removed key",
                (_, true, _) => "an event names the copy in another group",
                (_, _, false) => "a copy exists that no event names",
                _ => "no copy",
            };
            *removed.entry(state).or_insert(0) += 1;
        }
        println!(
            "{} events by state before and after: {states:?}",
            instances.len()
        );
        println!("events with all their samples: {whole}, of them with other keys: {moved}");
        println!("removed samples: {removed:?}");
        assert_eq!(lost, silenced);
        Ok(())
    }

    /// The events the scout-g session refused: two fire loops whose sample
    /// is written as a single key, and a sting that takes its distance
    /// limits from the default record. Prints only counts.
    #[test]
    #[ignore = "requires local Steam 1.67.2 game content"]
    fn installed_fire_loops_and_motive_sting_resolve() -> Result<()> {
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let install = oh_vfs::GameInstall::discover_with_user_content(&game, None)?;
        let scratch = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
        let default =
            inherited(&vfs, audio_tuning::event_key(DEFAULT_EVENT))?.map_err(anyhow::Error::msg)?;
        assert_eq!(
            (default.min_distance, default.max_distance),
            (Some(1.), Some(100.))
        );
        // Every event without its own values gets these.
        assert_eq!(
            polyphony(&default, u32::MAX),
            oh_audio::Polyphony {
                limit: 20,
                steal: true,
                ..Default::default()
            }
        );
        assert_eq!(
            default.lowpass_curve.as_deref(),
            Some(&[0., 23000., 100., 13000., 800., 1500., 1500., 1000.][..])
        );
        assert_eq!(
            default.priority_curve.as_deref(),
            Some(&[0., 1., 1., 0.][..])
        );
        for name in ["fire_burn_small_lp", "fire_burn_medium_lp"] {
            let Source::Resident(voice) = resolve(&vfs, name, Some(3))? else {
                anyhow::bail!("{name} does not resolve to a voice");
            };
            println!("{name}: {} samples", voice.clips().len());
        }
        let Source::Resident(sting) = resolve(&vfs, "sting_motive_failure", Some(3))? else {
            anyhow::bail!("the sting does not resolve to a voice");
        };
        let spatial = sting.spatial.context("the sting is positional")?;
        assert_eq!(
            spatial,
            oh_audio::Spatial {
                lowpass: spatial.lowpass.clone(),
                highpass: spatial.highpass.clone(),
                priority: spatial.priority.clone(),
                ..oh_audio::Spatial::new(1., 100., 1., false)
            }
        );
        assert!(matches!(
            resolve(&vfs, "r40_no_such_event", Some(3))?,
            Source::Unplayable
        ));
        Ok(())
    }

    /// Every installed world list resolves; prints only counts.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn installed_listener_curves_load() -> Result<()> {
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let install = oh_vfs::GameInstall::discover_with_user_content(&game, None)?;
        let scratch = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
        let curves = listener_curves(&vfs)?;
        let unit = crate::ambient_probes::unit_curve();
        let authored = [&curves.forward, &curves.height, &curves.focus_shift]
            .into_iter()
            .filter(|curve| (curve.evaluate(3.) - unit.evaluate(3.)).abs() > 1e-6)
            .count();
        println!("{authored} of 3 listener curves authored");
        assert_eq!(authored, 3);
        Ok(())
    }

    #[test]
    #[ignore = "requires local Steam 1.67.2 game content"]
    fn installed_ambient_layers_parse() -> Result<()> {
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let install = oh_vfs::GameInstall::discover_with_user_content(&game, None)?;
        let scratch = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
        for world in [
            None,
            Some("Bridgeport"),
            Some("France"),
            Some("China"),
            Some("Egypt"),
            Some("IslaParadiso"),
            Some("OasisLanding"),
        ] {
            let layers = ambient_layers(&vfs, world, &["_pets", "_seasons"])?;
            let distributed = layers
                .iter()
                .filter(|l| {
                    matches!(
                        l.placement,
                        oh_audio::ambience::Placement::Distributed { .. }
                    )
                })
                .count();
            let switches: usize = layers.iter().map(|l| l.switches.len()).sum();
            println!(
                "{world:?}: {} layers, {distributed} distributed, {switches} switches",
                layers.len()
            );
            assert!(!layers.is_empty());
        }
        Ok(())
    }

    #[test]
    fn properties_absent_from_the_chain_come_from_the_default_record() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("sting_test");
        let parent = Tgi {
            instance: 0x5D81,
            ..event
        };
        let mut samples = 1u32.to_be_bytes().to_vec();
        samples.extend(16u32.to_be_bytes());
        samples.extend(0x77u64.to_le_bytes());
        samples.extend(u32::MAX.to_le_bytes());
        samples.extend(0u32.to_le_bytes());
        let mut parent_ref = 1u32.to_be_bytes().to_vec();
        parent_ref.extend(16u32.to_be_bytes());
        parent_ref.extend(parent_value(parent.instance));
        let child = tuning_record(&[
            (0x25DF_0108, 0x0D, 0, &0.685f32.to_be_bytes()),
            (0x701E_D91E, 0x03E8, 0x001C, &samples),
            (0x5F63_17D5, 0x03E8, 0x001C, &parent_ref),
        ]);
        let positional = tuning_record(&[(0x12D2_A4D4, 1, 0, &[1])]);
        let default = tuning_record(&[
            (0x25DF_0108, 0x0D, 0, &1f32.to_be_bytes()),
            (0x0F61_6B72, 0x0D, 0, &1f32.to_be_bytes()),
            (0x0359_3710, 0x0D, 0, &100f32.to_be_bytes()),
            (0xBAF7_F4F9, 0x0A, 0, &20u32.to_be_bytes()),
            (
                0x07F2_8ACC,
                0x0A,
                0,
                &audio_tuning::POLYPHONY_STEAL.to_be_bytes(),
            ),
        ]);
        let write = |name: &str, entries: &[(Tgi, &[u8])]| -> Result<PackageSource> {
            let mut package = PackageWriter::new();
            for (key, bytes) in entries {
                package.add(*key, bytes, false)?;
            }
            let file = scratch.path().join(name);
            std::fs::write(&file, package.finish()?)?;
            Ok(PackageSource::new(file, 0))
        };
        let events = write("events.package", &[(event, &child), (parent, &positional)])?;
        let default_key = audio_tuning::event_key("sound");
        let defaults = write("defaults.package", &[(default_key, &default)])?;

        // Without the default record a positional event has no limits, and
        // its play fails before any sample is looked up.
        let alone = Vfs::new(vec![events.clone()])?;
        let tuning = inherited(&alone, event)?.map_err(anyhow::Error::msg)?;
        assert_eq!((tuning.min_distance, tuning.max_distance), (None, None));
        assert!(matches!(
            resolve(&alone, "sting_test", Some(3))?,
            Source::Unplayable
        ));

        let vfs = Vfs::new(vec![events, defaults])?;
        let tuning = inherited(&vfs, event)?.map_err(anyhow::Error::msg)?;
        assert_eq!(tuning.gain, Some(0.685));
        assert_eq!(tuning.positional, Some(true));
        assert_eq!(
            (tuning.min_distance, tuning.max_distance),
            (Some(1.), Some(100.))
        );
        assert_eq!(
            polyphony(&tuning, u32::MAX),
            oh_audio::Polyphony {
                limit: 20,
                steal: true,
                ..Default::default()
            }
        );
        assert_eq!(
            spatial(&tuning, Some(1)),
            Some(Some(oh_audio::Spatial::new(1., 100., 1., false)))
        );
        // The default record is its own last resort.
        let own = inherited(&vfs, default_key)?.map_err(anyhow::Error::msg)?;
        assert_eq!(own.positional, None);
        assert_eq!(own.max_distance, Some(100.));
        Ok(())
    }

    #[test]
    fn an_unknown_event_fails_to_play_and_an_unreadable_one_stays_unsupported() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let broken = audio_tuning::event_key("broken_test");
        let mut package = PackageWriter::new();
        package.add(broken, &[0, 0, 0, 9], false)?;
        let file = scratch.path().join("broken.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        assert!(matches!(
            resolve(&vfs, "no_such_event", Some(3))?,
            Source::Unplayable
        ));
        assert!(matches!(
            resolve_instance(&vfs, 0x1234, Some(3))?,
            Source::Unplayable
        ));
        assert!(matches!(
            resolve(&vfs, "broken_test", Some(3))?,
            Source::Unsupported("unreadable_event")
        ));
        assert!(matches!(
            resolve_instance(&vfs, broken.instance, Some(3))?,
            Source::Unsupported("unreadable_event")
        ));
        Ok(())
    }

    #[test]
    fn an_unreadable_parent_or_default_record_is_a_named_refusal() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("child_test");
        let parent = Tgi {
            instance: 0x5D82,
            ..event
        };
        let mut parent_ref = 1u32.to_be_bytes().to_vec();
        parent_ref.extend(16u32.to_be_bytes());
        parent_ref.extend(parent_value(parent.instance));
        let child = tuning_record(&[(0x5F63_17D5, 0x03E8, 0x001C, &parent_ref)]);
        let plain = tuning_record(&[(0x25DF_0108, 0x0D, 0, &1f32.to_be_bytes())]);
        let broken: &[u8] = &[0, 0, 0, 9];
        let default_key = audio_tuning::event_key("sound");
        let write = |name: &str, entries: &[(Tgi, &[u8])]| -> Result<PackageSource> {
            let mut package = PackageWriter::new();
            for (key, bytes) in entries {
                package.add(*key, bytes, false)?;
            }
            let file = scratch.path().join(name);
            std::fs::write(&file, package.finish()?)?;
            Ok(PackageSource::new(file, 0))
        };

        // The parent exists but does not parse: the original reads it, so
        // its properties are not known to be absent.
        let vfs = Vfs::new(vec![write(
            "parent.package",
            &[(event, &child), (parent, broken), (default_key, &plain)],
        )?])?;
        assert!(matches!(
            resolve(&vfs, "child_test", Some(3))?,
            Source::Unsupported("unreadable_parent")
        ));

        // The same for the default record, for an event with no parent.
        let lone = audio_tuning::event_key("lone_test");
        let vfs = Vfs::new(vec![write(
            "default.package",
            &[(lone, &plain), (default_key, broken)],
        )?])?;
        assert!(matches!(
            resolve(&vfs, "lone_test", Some(3))?,
            Source::Unsupported("unreadable_default_event")
        ));
        assert!(matches!(
            resolve_instance(&vfs, lone.instance, Some(3))?,
            Source::Unsupported("unreadable_default_event")
        ));
        Ok(())
    }

    #[test]
    fn voice_limits_follow_the_tuning() {
        let tuning = |polyphony, mode, is_virtual| audio_tuning::Tuning {
            polyphony,
            polyphony_mode: mode,
            is_virtual,
            ..Default::default()
        };
        let limit = |limit, steal, virtual_voice| oh_audio::Polyphony {
            limit,
            steal,
            virtual_voice,
            ..Default::default()
        };
        let polyphony = |tuning: &audio_tuning::Tuning| polyphony(tuning, u32::MAX);
        assert_eq!(polyphony(&tuning(None, None, None)), limit(2, false, false));
        assert_eq!(
            polyphony(&tuning(Some(4), Some(audio_tuning::POLYPHONY_STEAL), None)),
            limit(4, true, false)
        );
        assert_eq!(
            polyphony(&tuning(
                Some(1),
                Some(audio_tuning::POLYPHONY_BLOCK),
                Some(true)
            )),
            limit(1, false, true)
        );
        // Any mode other than blocking steals.
        assert!(polyphony(&tuning(None, Some(0x1234), Some(false))).steal);
    }

    #[test]
    fn the_type_limit_comes_from_the_polyphony_record_by_quality() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let footstep = audio_tuning::SOUND_TYPES[2];
        let mut row = 3u32.to_be_bytes().to_vec();
        row.extend(4u32.to_be_bytes());
        for value in [2u32, 4, 10] {
            row.extend(value.to_be_bytes());
        }
        let table = tuning_record(&[(footstep, 0x000A, 0x009C, &row)]);
        let mut package = PackageWriter::new();
        package.add(audio_tuning::event_key("polyphony"), &table, false)?;
        let file = scratch.path().join("polyphony.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        let steps = audio_tuning::Tuning {
            sound_type: Some(footstep),
            ..Default::default()
        };
        assert_eq!(type_limit(&vfs, &steps, Some(1))?, 2);
        assert_eq!(type_limit(&vfs, &steps, Some(3))?, 10);
        assert_eq!(type_limit(&vfs, &steps, None)?, u32::MAX);
        // The default type has no entry in this table.
        let plain = audio_tuning::Tuning::default();
        assert_eq!(type_limit(&vfs, &plain, Some(2))?, u32::MAX);
        let limits = polyphony(&steps, 4);
        assert_eq!((limits.sound_type, limits.type_limit), (2, 4));
        Ok(())
    }

    #[test]
    fn child_properties_override_inherited_ones_through_the_parent_chain() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("fountain_test");
        let middle = Tgi {
            instance: 0x35,
            ..event
        };
        let root = Tgi {
            instance: 0x83,
            ..event
        };
        let float = |key: u32, value: f32| (key, 0x0D, 0, value.to_be_bytes().to_vec());
        let child = [
            float(0x0359_3710, 40.),
            (0x5F63_17D5, 0x03E8, 0x001C, {
                let mut v = 1u32.to_be_bytes().to_vec();
                v.extend(16u32.to_be_bytes());
                v.extend(parent_value(middle.instance));
                v
            }),
            (0x6DD0_8218, 1, 0, vec![1]),
        ];
        let middle_record = [
            float(0x25DF_0108, 0.065),
            float(0x0359_3710, 30.),
            (0x5F63_17D5, 0x03E8, 0x001C, {
                let mut v = 1u32.to_be_bytes().to_vec();
                v.extend(16u32.to_be_bytes());
                v.extend(parent_value(root.instance));
                v
            }),
        ];
        let root_record = [
            float(0x25DF_0108, 1.),
            float(0x0F61_6B72, 2.),
            float(0x2406_A047, 1.),
            (0x12D2_A4D4, 1, 0, vec![1]),
        ];
        let encode = |r: &[(u32, u16, u16, Vec<u8>)]| {
            tuning_record(
                &r.iter()
                    .map(|(k, t, f, v)| (*k, *t, *f, v.as_slice()))
                    .collect::<Vec<_>>(),
            )
        };
        let mut package = PackageWriter::new();
        package.add(event, &encode(&child), false)?;
        package.add(middle, &encode(&middle_record), false)?;
        package.add(root, &encode(&root_record), false)?;
        let file = scratch.path().join("chain.package");
        std::fs::write(&file, package.finish()?)?;
        let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
        let tuning = inherited(&vfs, event)?.map_err(anyhow::Error::msg)?;
        assert_eq!(tuning.gain, Some(0.065));
        assert_eq!(tuning.max_distance, Some(40.));
        assert_eq!(tuning.min_distance, Some(2.));
        assert_eq!(
            spatial(&tuning, Some(1)),
            Some(Some(oh_audio::Spatial::new(2., 40., 1., true)))
        );
        Ok(())
    }

    #[test]
    fn plays_roll_their_probability_then_their_random_gain() {
        let rolls = |values: &'static [f32]| {
            let mut values = values.iter().copied();
            move || values.next().unwrap()
        };
        assert_eq!(roll(1., None, 0.5, rolls(&[1.])), Some(0.5));
        assert_eq!(roll(0.6, None, 0.5, rolls(&[0.6])), Some(0.5));
        assert_eq!(roll(0.6, None, 0.5, rolls(&[0.61])), None);
        let gain = roll(1., Some([0.5, 1.5]), 2., rolls(&[0., 0.25])).unwrap();
        assert!((gain - 1.5).abs() < 1e-6);
    }

    #[test]
    fn deck_plays_every_sample_once_per_order_without_an_immediate_repeat() {
        let mut deck = Deck::new(3, 0x7275_DE18_2177_B72A);
        let mut previous = None;
        for _ in 0..40 {
            let mut round = Vec::new();
            for _ in 0..3 {
                let index = deck.draw();
                assert_ne!(Some(index), previous);
                previous = Some(index);
                round.push(index);
            }
            // Each order wraps from its starting entry, so it plays all three.
            round.sort_unstable();
            assert_eq!(round, [0, 1, 2]);
        }
        let mut single = Deck::new(1, 5);
        assert!((0..5).all(|_| single.draw() == 0));
    }

    #[test]
    fn a_sample_resolves_in_its_expansion_audio_group() {
        assert_eq!(sample_group(0), 0x0014_07EC);
        assert_eq!(sample_group(0x5800_0000), 0x5814_07EC);
        // Bits outside the expansion field and the audio group are dropped.
        assert_eq!(sample_group(0x0000_0013), 0x0014_07EC);
        assert_eq!(sample_group(0xFFFF_FFFF), 0xF814_07EC);
    }

    #[test]
    fn a_missing_swarm_envelope_property_is_an_instant_ramp() -> Result<()> {
        assert_eq!(envelope_frames(None)?, 0);
        assert_eq!(
            envelope_frames(Some(0.5))?,
            u64::from(oh_audio::SAMPLE_RATE) / 2
        );
        assert!(envelope_frames(Some(-1.)).is_err());
        assert!(envelope_frames(Some(f32::NAN)).is_err());
        Ok(())
    }
}
