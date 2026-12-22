//! MP3 playback uses the script sound pool. Keep decoding off the simulation
//! thread. A stopped track cannot start on a recycled handle or in a new world.
use super::{advance_sound_clock, Reader, READERS};
use crate::object_audio::{self, Resident};
use std::{
    ffi::OsString,
    fs::File,
    io::Read,
    os::windows::ffi::OsStringExt,
    path::{Component, PathBuf, Prefix},
    sync::{mpsc, Arc, OnceLock, Weak},
};

pub(super) struct Pending {
    _live: Arc<()>,
    result: mpsc::Receiver<Resident>,
}

struct Job {
    live: Weak<()>,
    path: PathBuf,
    reply: mpsc::Sender<Resident>,
}

fn path(units: &[u16]) -> Option<PathBuf> {
    let file = PathBuf::from(OsString::from_wide(units));
    if file.as_os_str().is_empty() {
        return None;
    }
    match file.components().next()? {
        Component::Prefix(p) if matches!(p.kind(), Prefix::Disk(_)) && file.is_absolute() => {
            Some(file)
        }
        Component::Normal(_) | Component::CurDir
            if file
                .components()
                .all(|part| matches!(part, Component::CurDir | Component::Normal(_))) =>
        {
            let root = PathBuf::from(std::env::var_os("OPENHOOD_USER_DIR")?);
            Some(root.join("Custom Music").join(file))
        }
        _ => None,
    }
}

fn read(job: &Job) -> Option<Resident> {
    if job.live.strong_count() == 0 {
        return None;
    }
    let file = File::open(&job.path).ok()?;
    let meta = file.metadata().ok()?;
    const MAX_FILE: u64 = 128 * 1024 * 1024;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    let data =
        oh_formats::audio_mp3::decode(&bytes, 128 * 1024 * 1024, || job.live.strong_count() == 0)?;
    let clip = oh_audio::ResidentPcm::interleaved(
        data.samples.into(),
        data.channels,
        data.sample_rate,
        None,
    )?;
    object_audio::music(crate::resources::player_vfs().ok()?, clip).ok()
}

fn queue(job: Job) {
    static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("oh-mp3".into())
            .spawn(move || {
                for job in jobs {
                    if let Some(sound) = read(&job) {
                        let _ = job.reply.send(sound);
                    }
                }
            })
            .ok()?;
        Some(sender)
    });
    if let Some(sender) = worker {
        let _ = sender.send(job);
    }
}

pub(crate) fn start(units: Option<Vec<u16>>) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    advance_sound_clock(reader);
    let id = reader.sounds.reserve_global("base_mp3");
    if id == 0 {
        return 0;
    }
    let Some(path) = units.as_deref().and_then(path) else {
        reader.sounds.submit_positioned_unavailable(id);
        return id;
    };
    let live = Arc::new(());
    let (reply, result) = mpsc::channel();
    let job = Job {
        live: Arc::downgrade(&live),
        path,
        reply,
    };
    reader.music.insert(
        id,
        Pending {
            _live: live,
            result,
        },
    );
    drop(readers);
    queue(job);
    id
}

pub(super) fn poll(reader: &mut Reader) {
    let sounds = &mut reader.sounds;
    reader.music.retain(|&id, pending| {
        if !sounds.is_active(id) {
            return false;
        }
        match pending.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {}
            Ok(voice) => {
                voice.declare(sounds, None, id);
                match voice.next_voice() {
                    Ok(Some((clip, gain))) => {
                        if sounds.play_global(id, clip, gain) {
                            return false;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => super::trace_silent_sound(
                        "Music",
                        "sample",
                        "base_mp3",
                        &super::error_detail(&error),
                    ),
                }
            }
        }
        sounds.submit_positioned_unavailable(id);
        false
    });
}
