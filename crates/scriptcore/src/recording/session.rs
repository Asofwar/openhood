//! Recorder changes are visible to polling immediately. The simulator delivers
//! the corresponding managed event after releasing all renderer and audio locks.
use super::{
    audio,
    movie::{Completed, Movie, Sample},
    recorder, Frame, Recorder,
};
use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};

type StatusSink = extern "system" fn() -> i32;
static SINK: OnceLock<StatusSink> = OnceLock::new();
static CHANGED: AtomicBool = AtomicBool::new(false);

#[repr(u32)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Status {
    #[default]
    Stopped = 0,
    Paused = 1,
    Running = 2,
    Completed = 3,
    Error = 4,
}

#[derive(Default)]
pub(super) struct Session {
    active: bool,
    serial: u64,
    movie: Option<Movie>,
    key: Option<Tgi>,
    status: Status,
    closing: bool,
}

impl Session {
    fn change(&mut self, status: Status) {
        if self.status != status {
            self.status = status;
            CHANGED.store(true, Ordering::Release);
        }
    }

    fn fail(&mut self, error: anyhow::Error) {
        audio::enable(false);
        self.movie = None;
        self.key = None;
        self.closing = false;
        self.change(Status::Error);
        eprintln!("Video recording failed: {error:#}");
    }
}

impl Recorder {
    pub(super) fn attach(&mut self, active: bool) {
        if self.session.movie.is_some() {
            self.close(Status::Stopped);
        }
        self.session.active = active;
        self.session.status = Status::Stopped;
        self.session.key = None;
        self.names = Default::default();
        self.last = Default::default();
        CHANGED.store(false, Ordering::Release);
    }

    fn prepare(&mut self) -> Result<()> {
        let settings = self.settings();
        let id = self.session.serial.wrapping_add(1).max(1);
        let path = if settings.database() {
            None
        } else {
            Some(self.destination(false)?)
        };
        let movie = Movie::prepare(id, settings, path.clone())?;
        self.last[0] = path;
        self.session.key = movie.key();
        self.session.serial = id;
        self.session.movie = Some(movie);
        self.session.closing = false;
        Ok(())
    }

    pub(super) fn reconfigure(&mut self) {
        if self.session.status == Status::Paused {
            if let Err(error) = self.prepare() {
                self.session.fail(error);
            }
        }
    }

    fn begin(&mut self, prime_only: bool) {
        if !self.session.active || self.session.status == Status::Running {
            return;
        }
        if self.session.closing {
            self.close(Status::Stopped);
        }
        if self.session.movie.is_none() {
            if let Err(error) = self.prepare() {
                self.session.fail(error);
                return;
            }
        }
        if prime_only {
            self.session.change(Status::Paused);
        } else if let Some(movie) = self.session.movie.as_mut() {
            movie.start();
            self.session.change(Status::Running);
        }
    }

    fn close(&mut self, status: Status) {
        self.session.closing = false;
        audio::enable(false);
        if let Some(movie) = self.session.movie.take() {
            match movie.finish() {
                Ok(Some(Completed::File(path))) => self.last[0] = Some(path),
                Ok(Some(Completed::Database(key))) => self.session.key = Some(key),
                Ok(None) => self.session.key = None,
                Err(error) => {
                    self.session.fail(error);
                    return;
                }
            }
        }
        self.session.change(status);
    }

    pub(super) fn sample(&self, ui: bool, has_ui: bool) -> Option<Sample> {
        if self.session.status != Status::Running {
            return None;
        }
        self.session.movie.as_ref()?.sample(ui, has_ui)
    }

    fn request_stop(&mut self) {
        let pending = self
            .requests
            .viewport
            .as_ref()
            .and_then(|(_, _, sample)| *sample);
        let in_flight = pending
            .zip(self.session.movie.as_ref())
            .is_some_and(|(sample, movie)| movie.id == sample.session);
        if in_flight {
            // An egui screenshot requested on the previous paint may still arrive.
            self.session.closing = true;
            self.session.change(Status::Stopped);
        } else {
            self.close(Status::Stopped);
        }
    }

    pub(super) fn encode(&mut self, sample: Sample, image: Option<&Frame>) {
        let Some(movie) = self
            .session
            .movie
            .as_mut()
            .filter(|m| m.id == sample.session)
        else {
            return;
        };
        let result = image
            .context("capture was cancelled")
            .and_then(|frame| movie.write(sample, frame));
        match result {
            Err(_) if self.session.closing && image.is_none() => self.close(Status::Stopped),
            Err(error) => self.session.fail(error),
            Ok(_) if self.session.closing => self.close(Status::Stopped),
            Ok(true) => self.close(Status::Completed),
            Ok(false) => {}
        }
    }
}

pub(crate) fn start() {
    recorder().begin(false);
}
pub(crate) fn pause() {
    recorder().begin(true);
}

/// The console command starts a named file recording in one transition.
pub(crate) fn quick_clip(
    quality: u32,
    size: u32,
    flv: bool,
    with_ui: bool,
    seconds: u32,
    audio: bool,
    virtual_time: bool,
) {
    let mut state = recorder();
    if !state.session.active {
        return;
    }
    state.close(Status::Stopped);
    if state.session.status == Status::Error {
        return;
    }
    state.names[0] = Some("QuickClip".into());
    state.settings = Some(super::profile::Settings::from_words([
        quality,
        size,
        u32::from(flv),
        u32::from(with_ui),
        seconds,
        u32::from(audio),
        u32::from(virtual_time),
        0,
    ]));
    state.begin(false);
}

pub(crate) fn stop() {
    recorder().request_stop();
}

pub(crate) fn status() -> Option<u32> {
    let state = recorder();
    state.session.active.then_some(state.session.status as u32)
}

pub(crate) fn key() -> [u8; 16] {
    crate::resources::managed_key_bytes(recorder().session.key)
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_set_recording_status_sink_v1(sink: Option<StatusSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

pub(crate) fn dispatch_status() {
    if CHANGED.swap(false, Ordering::AcqRel) {
        if let Some(notify) = SINK.get() {
            if !crate::callback::ran(notify()) {
                eprintln!("Could not deliver the recording state change");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::{decode_video, profile::Settings};
    use std::path::Path;

    fn primed(path: &Path, hud: bool) -> Result<Recorder> {
        let ini = "[VideoRecording]\nLowQuality=video:rgb24, audio:none, fps:2\nSmall=2,2";
        let settings = Settings::from_words([0, 0, 0, u32::from(hud), 1, 0, 1, 0]);
        let mut state = Recorder::default();
        state.session.active = true;
        state.session.movie = Some(Movie::prepare_with_profile(
            1,
            settings,
            Some(path.into()),
            ini,
        )?);
        state.begin(true);
        assert_eq!(state.session.status, Status::Paused);
        assert!(state.sample(hud, true).is_none());
        assert!(!path.exists());
        Ok(state)
    }

    fn frame() -> Frame {
        Frame {
            width: 2,
            height: 2,
            rgba: [7, 30, 90, 255].repeat(4),
        }
    }

    #[test]
    fn a_second_pause_is_ignored_and_completion_publishes_the_closed_movie() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("timed.avi");
        let mut state = primed(&path, false)?;
        state.begin(false);
        state.begin(true);
        assert_eq!(state.session.status, Status::Running);
        assert!(state.sample(true, true).is_none());
        let first = state.sample(false, true).unwrap();
        state.encode(first, Some(&frame()));
        assert!(!path.exists());
        let second = state.sample(false, true).unwrap();
        state.encode(second, Some(&frame()));
        assert_eq!(state.session.status, Status::Completed);
        assert_eq!(
            decode_video(&std::fs::read(path)?, 1).unwrap(),
            (frame(), 1000)
        );
        state.request_stop();
        assert_eq!(state.session.status, Status::Stopped);
        Ok(())
    }

    #[test]
    fn stop_awaits_the_pending_hud_capture_and_failed_capture_publishes_nothing() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("window.avi");
        let mut state = primed(&path, true)?;
        state.begin(false);
        assert!(state.sample(false, true).is_none());
        let sample = state.sample(true, true);
        let ticket = state.requests.request_viewport(sample);
        state.request_stop();
        assert_eq!(state.session.status, Status::Stopped);
        assert!(state.session.closing);
        assert!(!path.exists());
        let (_, sample) = state.requests.complete(ticket).unwrap();
        state.encode(sample.unwrap(), Some(&frame()));
        assert!(!state.session.closing);
        assert_eq!(
            decode_video(&std::fs::read(path)?, 0).unwrap(),
            (frame(), 500)
        );

        let invalid = folder.path().join("cancelled.avi");
        let mut state = primed(&invalid, true)?;
        state.begin(false);
        let sample = state.sample(true, true).unwrap();
        state.encode(sample, None);
        assert_eq!(state.session.status, Status::Error);
        assert!(!invalid.exists());
        Ok(())
    }
}
