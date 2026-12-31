//! Screen media. A player keeps one decoded frame and a bounded request
//! queue. Neither image decompression nor a pipe wait holds the reader lock.
//! A worker opens a video. Until then its sound is a silent voice under the ID
//! the script got, and a video that already plays on the object stays.
use super::{Content, Frame, Reader, Row, Tgi, READERS, VIDEO};
use crate::{object_factory, recording};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        mpsc::{self, sync_channel, SyncSender, TryRecvError},
        Arc, Mutex, OnceLock, PoisonError, Weak,
    },
    thread,
    time::Instant,
};

mod stream;
use stream::FrameStream;

const INSTALLED_VIDEO: u32 = 0xb1cc_1af6;
type VideoSink = extern "system" fn(u64);
static STOPPED: OnceLock<VideoSink> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_scene_video_events_v1(sink: Option<VideoSink>) -> i32 {
    i32::from(sink.is_some_and(|callback| STOPPED.set(callback).is_ok()))
}

pub(in crate::saved_native_reader) fn deliver_finished(owners: Vec<u64>) {
    if let Some(sink) = STOPPED.get() {
        for guid in owners {
            sink(guid);
        }
    }
}

fn key(name: &str, product: u32) -> Tgi {
    let group = if product > 1 && product.is_power_of_two() {
        product.trailing_zeros() << 27
    } else {
        0
    };
    Tgi {
        type_id: INSTALLED_VIDEO,
        group,
        instance: crate::clip_ids::name_hash(name.as_bytes()),
    }
}

pub(crate) fn play_named(guid: u64, name: Option<String>, looping: bool, product: u32) -> u32 {
    let Some(name) = name.filter(|s| !s.is_empty()) else {
        return 0;
    };
    let mut key = key(&name, product);
    if product == 0 && crate::resources::installed_resource_exists(&key) != Some(true) {
        key.group = 1 << 27;
    }
    play(guid, key, looping)
}

fn cancel(reader: &mut Reader, guid: u64) {
    if let Some(player) = reader
        .scene_media
        .owners
        .get_mut(&guid)
        .and_then(|t| t.video.take())
    {
        if player.handle != 0 {
            reader.sounds.stop(guid, player.handle);
        }
        // Dropping the only request sender releases the worker and its pipes.
    }
}

pub(crate) fn stop(guid: u64) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            abandon(reader, guid);
            cancel(reader, guid);
        }
    }
}

/// Natural completion and explicit replacement are different. A TV's
/// natural-end handler may immediately select and start the next clip.
pub(in crate::saved_native_reader) fn collect_finished(reader: &mut Reader) -> Vec<u64> {
    show_opened(reader);
    let opening = &reader.scene_media.opening;
    let completed: Vec<_> = reader
        .scene_media
        .owners
        .iter()
        // The script has already chosen what follows this one.
        .filter(|(guid, _)| !opening.contains_key(guid))
        .filter_map(|(&guid, target)| {
            let player = target.video.as_ref()?;
            player.finished().then_some(guid)
        })
        .collect();
    for &guid in &completed {
        cancel(reader, guid);
    }
    completed
}

type Job = Box<dyn FnOnce() + Send>;

/// How many videos are opened at a time. A lot can start one per screen at
/// once, and each takes two decoder processes.
const OPENERS: usize = 3;

fn on_opener_thread(job: Job) {
    static JOBS: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        let jobs = Arc::new(Mutex::new(jobs));
        for _ in 0..OPENERS {
            let jobs = Arc::clone(&jobs);
            let opener = thread::Builder::new()
                .name("video-open".into())
                .spawn(move || loop {
                    let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(job) = job else { break };
                    // The video of a job that panics counts as unreadable.
                    let _ = catch_unwind(AssertUnwindSafe(job));
                });
            if let Err(error) = opener {
                eprintln!("Could not start a video thread: {error}");
            }
        }
        sender
    });
    // Without a thread the job is dropped, which its video reads as a failure.
    let _ = jobs.send(job);
}

/// A video whose first picture and sound a worker is still reading.
pub(super) struct Opening {
    handle: u32,
    key: Tgi,
    looping: bool,
    /// Tells the worker that somebody waits.
    _live: Arc<()>,
    result: mpsc::Receiver<Opened>,
}

struct Opened {
    movie: Movie,
    first: Frame,
    sound: Option<oh_audio::ResidentPcm>,
}

fn open(key: Tgi, audio: bool, looping: bool, live: &Weak<()>) -> Option<Opened> {
    let wanted = || live.strong_count() > 0;
    if !wanted() {
        return None;
    }
    let bytes = object_factory::saved_or_catalog(key)
        .map_err(|error| eprintln!("Could not read the video {key}: {error:#}"))
        .ok()??;
    let bytes = Arc::<[u8]>::from(bytes);
    let Some((movie, first)) = Movie::open(Arc::clone(&bytes)) else {
        eprintln!("Could not open the video {key}");
        return None;
    };
    let sound = movie
        .format()
        .filter(|_| audio && wanted())
        .and_then(|format| stream::audio(bytes, format, movie.duration(), looping));
    Some(Opened {
        movie,
        first,
        sound,
    })
}

/// Answers the ID of the video's sound at once; a worker opens the video.
pub(crate) fn play(guid: u64, key: Tgi, looping: bool) -> u32 {
    if key.instance == 0 || !matches!(object_factory::saved_or_catalog_exists(key), Ok(true)) {
        return 0;
    }
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.world.handle_for_guid(guid).is_none() {
        return 0;
    }
    let audio = super::super::has_audio(reader, guid);
    begin(reader, guid, key, looping, move |live| {
        open(key, audio, looping, live)
    })
}

fn begin(
    reader: &mut Reader,
    guid: u64,
    key: Tgi,
    looping: bool,
    open: impl FnOnce(&Weak<()>) -> Option<Opened> + Send + 'static,
) -> u32 {
    abandon(reader, guid);
    let handle = if super::super::has_audio(reader, guid) {
        // A voice that sounds already takes every stop, pause and level that
        // the script sets meanwhile.
        let silence = oh_audio::ResidentPcm::new(vec![0.; 64].into(), 48_000, Some(0));
        start_sound(reader, guid, silence)
    } else {
        0
    };
    let live = Arc::new(());
    let waiting = Arc::downgrade(&live);
    let (reply, result) = mpsc::channel();
    let opening = Opening {
        handle,
        key,
        looping,
        _live: live,
        result,
    };
    reader.scene_media.opening.insert(guid, opening);
    on_opener_thread(Box::new(move || {
        if let Some(opened) = open(&waiting) {
            // Nobody listens any more after a stop; the decoder ends here.
            let _ = reply.send(opened);
        }
    }));
    handle
}

/// Gives up a video that is still being opened.
fn abandon(reader: &mut Reader, guid: u64) {
    if let Some(opening) = reader.scene_media.opening.remove(&guid) {
        if opening.handle != 0 {
            reader.sounds.stop(guid, opening.handle);
        }
    }
}

/// Starts the videos that are open now. Their time begins here, so that a
/// slow start cuts nothing off. An unreadable one leaves its object as it is.
fn show_opened(reader: &mut Reader) {
    let ready: Vec<_> = reader
        .scene_media
        .opening
        .iter()
        .filter_map(|(&guid, opening)| match opening.result.try_recv() {
            Ok(opened) => Some((guid, Some(opened))),
            Err(TryRecvError::Disconnected) => Some((guid, None)),
            Err(TryRecvError::Empty) => None,
        })
        .collect();
    for (guid, opened) in ready {
        let Some(&Opening {
            handle,
            key,
            looping,
            ..
        }) = reader.scene_media.opening.get(&guid)
        else {
            continue;
        };
        let started = opened.and_then(
            |Opened {
                 movie,
                 first,
                 sound,
             }| { Some((Player::start(guid, key, looping, movie, first)?, sound)) },
        );
        let Some((mut player, sound)) = started else {
            abandon(reader, guid);
            continue;
        };
        reader.scene_media.opening.remove(&guid);
        cancel(reader, guid);
        player.handle = handle;
        if let Some(sound) = sound.filter(|_| handle != 0) {
            reader.sounds.replace_clip(guid, handle, sound);
        }
        reader.scene_media.owners.entry(guid).or_default().video = Some(player);
    }
}

/// Takes an ID for the video's sound, which its track plays under.
pub(in crate::saved_native_reader) fn start_sound(
    reader: &mut Reader,
    guid: u64,
    track: Option<oh_audio::ResidentPcm>,
) -> u32 {
    super::super::advance_sound_clock(reader);
    let handle = reader.sounds.reserve_event(guid, "base_tv", true);
    if handle != 0 {
        reader.sounds.keep_outside_scene(guid, handle);
        if let Some(pcm) = track {
            reader.sounds.play_resident(guid, handle, pcm, 1.);
        }
    }
    handle
}

fn row(guid: u64, key: Tgi, frame: Frame) -> Row {
    let mut row = Row::new(guid, VIDEO, key, 0);
    row.content = Content::Frame(Arc::new(frame));
    row
}

pub(super) struct Player {
    handle: u32,
    first: Instant,
    looping: bool,
    duration: u64,
    current: Arc<Mutex<Option<Row>>>,
    requests: SyncSender<u64>,
}

impl Player {
    fn start(guid: u64, key: Tgi, looping: bool, mut movie: Movie, first: Frame) -> Option<Self> {
        let current = Arc::new(Mutex::new(Some(row(guid, key, first))));
        let publish = Arc::clone(&current);
        let duration = movie.duration();
        let (requests, receiver) = sync_channel(1);
        thread::Builder::new()
            .name("scene-video".into())
            .spawn(move || {
                while let Ok(elapsed) = receiver.recv() {
                    let Some(next) = movie.advance(elapsed) else {
                        if let Ok(mut latest) = publish.lock() {
                            *latest = None;
                        }
                        break;
                    };
                    if let Some(frame) = next {
                        let Ok(mut latest) = publish.lock() else {
                            break;
                        };
                        let changed = latest.as_ref().map_or(true, |row| match &row.content {
                            Content::Frame(current) => {
                                current.width != frame.width
                                    || current.height != frame.height
                                    || current.rgba != frame.rgba
                            }
                            _ => true,
                        });
                        if changed {
                            *latest = Some(row(guid, key, frame));
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            handle: 0,
            first: Instant::now(),
            looping,
            duration,
            current,
            requests,
        })
    }

    fn elapsed(&self) -> u64 {
        self.first
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    fn finished(&self) -> bool {
        (!self.looping && self.elapsed() >= self.duration)
            || self.current.lock().map_or(true, |state| state.is_none())
    }

    pub(super) fn frame(&self) -> Option<Row> {
        let elapsed = self.elapsed();
        if !self.looping && elapsed >= self.duration {
            return None;
        }
        let _ = self.requests.try_send(elapsed);
        self.current.lock().ok()?.clone()
    }
}

#[derive(Clone, Copy)]
struct StreamInfo {
    format: &'static str,
    width: u32,
    height: u32,
    fps: f64,
    duration: u64,
}

impl StreamInfo {
    fn read(input: &[u8]) -> Option<Self> {
        let (format, width, height, fps, duration) =
            if let Some(info) = recording::stream_info(input) {
                info
            } else {
                // EA Multimedia is a sequence of tagged, length-prefixed blocks.
                // Audio headers can be absent or differ in size across products.
                let mut cursor = input;
                let header = loop {
                    let size = u32::from_le_bytes(cursor.get(4..8)?.try_into().ok()?) as usize;
                    if size < 8 {
                        return None;
                    }
                    let block = cursor.get(..size)?;
                    if block.starts_with(b"MVhd") {
                        break block;
                    }
                    if !block.starts_with(b"SCHl") && !block.starts_with(b"SHEN") {
                        return None;
                    }
                    cursor = cursor.get(size..)?;
                };
                if header.get(8..12)? != b"06PV" {
                    return None;
                }
                let value = |offset: usize| {
                    Some(u32::from_le_bytes(
                        header.get(offset..offset + 4)?.try_into().ok()?,
                    ))
                };
                let dimensions = value(12)?;
                let rate = f64::from(value(24)?) / f64::from(value(28)?);
                let duration = (1000. * f64::from(value(16)?) / rate).ceil() as u64;
                ("ea", dimensions & 0xffff, dimensions >> 16, rate, duration)
            };
        (duration > 0 && fps.is_finite() && fps > 0. && width > 0 && height > 0).then_some(Self {
            format,
            width,
            height,
            fps,
            duration,
        })
    }

    fn open(self, bytes: &Arc<[u8]>) -> Option<FrameStream> {
        FrameStream::open(Arc::clone(bytes), self.format, self.width, self.height)
    }
}

enum Movie {
    Stream {
        bytes: Arc<[u8]>,
        info: StreamInfo,
        stream: FrameStream,
        index: u64,
        cycle: u64,
    },
    Indexed {
        bytes: Arc<[u8]>,
        duration: u64,
        previous: u64,
    },
}

impl Movie {
    fn open(bytes: Arc<[u8]>) -> Option<(Self, Frame)> {
        if let Some(info) = StreamInfo::read(&bytes) {
            let mut stream = info.open(&bytes)?;
            let first = stream.next()?;
            Some((
                Self::Stream {
                    bytes,
                    info,
                    stream,
                    index: 0,
                    cycle: 0,
                },
                first,
            ))
        } else {
            let (frame, duration) = recording::decode_video(&bytes, 0)?;
            (duration != 0).then_some((
                Self::Indexed {
                    bytes,
                    duration,
                    previous: 0,
                },
                frame,
            ))
        }
    }

    fn duration(&self) -> u64 {
        match self {
            Self::Stream { info, .. } => info.duration,
            Self::Indexed { duration, .. } => *duration,
        }
    }

    fn format(&self) -> Option<&'static str> {
        match self {
            Self::Stream { info, .. } => Some(info.format),
            Self::Indexed { bytes, .. } if bytes.starts_with(b"FLV") => Some("flv"),
            Self::Indexed { bytes, .. } if bytes.starts_with(b"RIFF") => Some("avi"),
            _ => None,
        }
    }

    fn advance(&mut self, elapsed: u64) -> Option<Option<Frame>> {
        let duration = self.duration();
        let time = elapsed % duration;
        match self {
            Self::Indexed {
                bytes, previous, ..
            } => {
                if *previous == time {
                    return Some(None);
                }
                *previous = time;
                Some(Some(recording::decode_video(bytes, time)?.0))
            }
            Self::Stream {
                bytes,
                info,
                stream,
                index,
                cycle,
            } => {
                let mut frame = None;
                if *cycle != elapsed / duration {
                    *cycle = elapsed / duration;
                    *stream = info.open(bytes)?;
                    *index = 0;
                    frame = Some(stream.next()?);
                }
                let target = (time as f64 * info.fps / 1000.) as u64;
                while *index < target {
                    frame = Some(stream.next()?);
                    *index += 1;
                }
                Some(frame)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_bits_select_the_video_group_and_names_fold_case() {
        assert_eq!(key("Movie", 1), key("movie", 0));
        assert_eq!(key("name", 2).group, 0x0800_0000);
        assert_eq!(key("name", 1 << 17).group, 0x8800_0000);
    }

    #[test]
    fn reads_the_rational_video_clock_after_a_variable_audio_header() {
        let mut data = b"SCHl".to_vec();
        data.extend(12u32.to_le_bytes());
        data.extend([0; 4]);
        data.extend(b"MVhd");
        data.extend(32u32.to_le_bytes());
        data.extend(b"06PV");
        for value in [(180u32 << 16) | 320, 50, 0, 25, 1] {
            data.extend(value.to_le_bytes());
        }
        let info = StreamInfo::read(&data).unwrap();
        assert_eq!((info.width, info.height, info.duration), (320, 180, 2000));
        assert!(StreamInfo::read(&data[..data.len() - 1]).is_none());
    }

    use super::super::super::{
        object_sound_tests::{finished, mount, update, OWNER},
        SavedNativeReader, TEST_WORLD,
    };
    use std::{sync::MutexGuard, time::Duration};

    const WAIT: Duration = Duration::from_secs(30);

    struct Stage {
        _mounted: SavedNativeReader,
        _world: MutexGuard<'static, ()>,
    }

    fn stage() -> Stage {
        let world = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
        Stage {
            _mounted: mount().unwrap(),
            _world: world,
        }
    }

    /// Starts a video that opens when the sender sends its frame count. It
    /// has a second of sound. No frames stand for an unreadable file.
    fn start(looping: bool) -> (u32, mpsc::Sender<u32>, mpsc::Receiver<bool>) {
        let (gate, frames) = mpsc::channel();
        let (done, opened) = mpsc::channel();
        let mut id = 0;
        update(|reader| {
            id = begin(reader, OWNER, key("clip", 0), looping, move |live| {
                let count = frames.recv_timeout(WAIT).unwrap();
                let _ = done.send(live.strong_count() > 0);
                let bytes = (count > 0).then(|| recording::sample_clip(count).unwrap())?;
                let (movie, first) = Movie::open(bytes.into())?;
                let sound = oh_audio::ResidentPcm::new(vec![0.5; 48_000].into(), 48_000, None);
                Some(Opened {
                    movie,
                    first,
                    sound,
                })
            });
        });
        assert_ne!(id, 0);
        (id, gate, opened)
    }

    /// One frame of the game: the owners of videos that ended by themselves.
    fn frame() -> Vec<u64> {
        let mut ended = Vec::new();
        update(|reader| ended = collect_finished(reader));
        ended
    }

    fn until(mut done: impl FnMut() -> bool) {
        let since = Instant::now();
        while !done() {
            assert!(since.elapsed() < WAIT, "the video never came");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn opening() -> bool {
        let mut opening = false;
        update(|reader| opening = reader.scene_media.opening.contains_key(&OWNER));
        opening
    }

    /// The ID of the sound of the video on the screen, if there is one.
    fn shown() -> Option<u32> {
        let mut shown = None;
        update(|reader| {
            let player = reader.scene_media.owners.get(&OWNER);
            let player = player.and_then(|target| target.video.as_ref());
            shown = player.filter(|p| p.frame().is_some()).map(|p| p.handle);
        });
        shown
    }

    /// Whether the sound is active, and what one frame of the mixer gives.
    fn heard(id: u32) -> (bool, bool) {
        let mut heard = (false, false);
        update(|reader| {
            let mut out = [[0f32; 2]; 64];
            reader.sounds.render(&mut out);
            heard = (
                reader.sounds.is_active(id),
                out.iter().any(|frame| frame[0] != 0.),
            );
        });
        heard
    }

    #[test]
    fn a_video_answers_at_once_and_begins_whole_when_it_is_open() {
        let _stage = stage();
        let (id, gate, _opened) = start(false);
        // Longer than the clip itself, whose time has not begun.
        thread::sleep(Duration::from_millis(200));
        assert!(frame().is_empty() && opening());
        assert_eq!((shown(), heard(id)), (None, (true, false)));
        gate.send(5).unwrap();
        until(|| {
            assert!(frame().is_empty());
            !opening()
        });
        assert_eq!((shown(), heard(id)), (Some(id), (true, true)));
        // The end is told once, and it ends the sound.
        until(|| frame() == [OWNER]);
        assert_eq!(finished(), [(id, Some(OWNER))]);
        assert!(frame().is_empty() && shown().is_none());
    }

    #[test]
    fn a_video_stopped_before_it_is_open_never_appears() {
        let _stage = stage();
        let (id, gate, opened) = start(true);
        stop(OWNER);
        assert_eq!(finished(), [(id, Some(OWNER))]);
        gate.send(5).unwrap();
        assert_eq!(opened.recv_timeout(WAIT), Ok(false));
        assert!(frame().is_empty() && !opening());
        assert_eq!((shown(), heard(id)), (None, (false, false)));
    }

    #[test]
    fn a_second_start_replaces_a_video_that_is_not_open_yet() {
        let _stage = stage();
        let (first, late, opened) = start(true);
        let (second, gate, _opened) = start(true);
        assert_eq!(finished(), [(first, Some(OWNER))]);
        gate.send(5).unwrap();
        until(|| {
            assert!(frame().is_empty());
            !opening()
        });
        late.send(5).unwrap();
        assert_eq!(opened.recv_timeout(WAIT), Ok(false));
        assert!(frame().is_empty() && finished().is_empty());
        assert_eq!((shown(), heard(second)), (Some(second), (true, true)));
    }

    #[test]
    fn an_unreadable_video_leaves_the_current_one() {
        let _stage = stage();
        let (current, gate, _opened) = start(true);
        gate.send(5).unwrap();
        until(|| {
            frame();
            !opening()
        });
        let (id, gate, _opened) = start(true);
        assert_eq!(shown(), Some(current));
        gate.send(0).unwrap();
        until(|| {
            assert!(frame().is_empty());
            !opening()
        });
        assert_eq!(shown(), Some(current));
        assert_eq!(finished(), [(id, Some(OWNER))]);
    }

    #[test]
    fn the_end_of_a_replaced_video_is_not_told() {
        let _stage = stage();
        let (first, gate, _opened) = start(false);
        gate.send(2).unwrap();
        until(|| {
            assert!(frame().is_empty());
            !opening()
        });
        let (second, gate, _opened) = start(true);
        thread::sleep(Duration::from_millis(120));
        assert!(frame().is_empty());
        gate.send(5).unwrap();
        until(|| {
            assert!(frame().is_empty());
            !opening()
        });
        assert_eq!(finished(), [(first, Some(OWNER))]);
        assert_eq!(shown(), Some(second));
    }

    #[test]
    fn a_muted_object_stays_silent_when_its_video_comes() {
        let _stage = stage();
        let (id, gate, _opened) = start(true);
        update(|reader| {
            reader.sounds.mute_owner(OWNER, true);
            reader.sounds.advance_frames(oh_audio::MIX_FADE);
        });
        gate.send(5).unwrap();
        until(|| {
            frame();
            !opening()
        });
        assert_eq!(heard(id), (true, false));
    }

    /// What a start of an installed video costs its script, and what opening
    /// it, which the script waited for before, takes.
    #[test]
    #[ignore = "uses the installed videos and ffmpeg"]
    fn installed_videos_open_outside_the_call() {
        let _stage = stage();
        let vfs = crate::resources::player_vfs().unwrap();
        let mut keys: Vec<_> = vfs
            .iter_type(INSTALLED_VIDEO)
            .map(|resource| resource.tgi())
            .collect();
        let count = keys.len();
        keys = keys.into_iter().step_by((count / 12).max(1)).collect();
        let (mut calls, mut opens) = (Vec::new(), Vec::new());
        for &key in &keys {
            let since = Instant::now();
            let id = play(OWNER, key, true);
            calls.push(since.elapsed().as_secs_f64() * 1e3);
            assert_ne!(id, 0);
            until(|| {
                frame();
                !opening()
            });
            opens.push(since.elapsed().as_secs_f64() * 1e3);
            assert_eq!(shown(), Some(id), "{key}");
            finished();
        }
        calls.sort_by(f64::total_cmp);
        opens.sort_by(f64::total_cmp);
        let last = keys.len() - 1;
        eprintln!(
            "{count} videos, {} opened; call: median {:.2} ms, longest {:.2}; open: median {:.0}, longest {:.0}",
            keys.len(), calls[last / 2], calls[last], opens[last / 2], opens[last]
        );
    }

    #[test]
    fn a_world_closes_while_a_video_is_being_opened() {
        let stage = stage();
        let (_, gate, opened) = start(true);
        drop(stage);
        gate.send(5).unwrap();
        assert_eq!(opened.recv_timeout(WAIT), Ok(false));
    }
}
