//! Screen media. A player keeps one decoded frame and a bounded request
//! queue. Neither image decompression nor a pipe wait holds the reader lock.
use super::{revision, Content, Frame, Reader, Row, Tgi, READERS, VIDEO};
use crate::{object_factory, recording};
use std::{
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc, Mutex, OnceLock,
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
            reader.scene_media.starting.remove(&guid);
            cancel(reader, guid);
        }
    }
}

/// Natural completion and explicit replacement are different. A TV's
/// natural-end handler may immediately select and start the next clip.
pub(in crate::saved_native_reader) fn collect_finished(reader: &mut Reader) -> Vec<u64> {
    let completed: Vec<_> = reader
        .scene_media
        .owners
        .iter()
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

pub(crate) fn play(guid: u64, key: Tgi, looping: bool) -> u32 {
    if key.instance == 0 {
        return 0;
    }
    let ticket = revision();
    let (world, audio) = {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 0;
        };
        if reader.world.handle_for_guid(guid).is_none() {
            return 0;
        }
        reader.scene_media.starting.insert(guid, ticket);
        (reader.handle, super::super::has_audio(reader, guid))
    };
    let open = || {
        let bytes = object_factory::saved_or_catalog(key).ok()??;
        let bytes = Arc::<[u8]>::from(bytes);
        let (movie, first) = Movie::open(Arc::clone(&bytes))?;
        let sound = if audio {
            movie
                .format()
                .and_then(|format| stream::audio(bytes, format, movie.duration(), looping))
        } else {
            None
        };
        Some((movie, first, sound))
    };
    let prepared = if crate::tasks::oh_task_current() == 0 {
        open()
    } else {
        crate::tasks::external(open).flatten()
    };
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.handle == world) else {
        return 0;
    };
    if reader.scene_media.starting.get(&guid) != Some(&ticket) {
        return 0;
    }
    reader.scene_media.starting.remove(&guid);
    let Some((movie, first, sound)) = prepared else {
        return 0;
    };
    if reader.world.handle_for_guid(guid).is_none() {
        return 0;
    }
    let Some(mut player) = Player::start(guid, key, looping, movie, first) else {
        return 0;
    };
    cancel(reader, guid);
    if audio && super::super::has_audio(reader, guid) {
        player.handle = start_sound(reader, guid, sound);
    }
    let handle = player.handle;
    reader.scene_media.owners.entry(guid).or_default().video = Some(player);
    handle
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
}
