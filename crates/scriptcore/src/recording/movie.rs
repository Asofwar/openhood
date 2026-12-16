//! A primed recorder owns a private stream. Its public file or TravelDB entry
//! appears only after the index and stream headers have been finalized.
use super::{
    audio, codec, output,
    profile::{Profile, Settings},
    Frame,
};
use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use std::{
    fs::File,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

enum Target {
    File(output::Output),
    Database {
        owner: Arc<Package>,
        key: Tgi,
        stream: File,
    },
}

pub(super) enum Completed {
    File(PathBuf),
    Database(Tgi),
}

impl Target {
    fn stream(&mut self) -> &mut File {
        match self {
            Target::File(output) => output.file.as_file_mut(),
            Target::Database { stream, .. } => stream,
        }
    }

    #[cfg(native_stubs)]
    fn publish(self) -> Result<Completed> {
        use std::io::{Read, Seek};
        match self {
            Target::File(output) => output.publish().map(Completed::File),
            Target::Database {
                owner,
                key,
                mut stream,
            } => {
                stream.rewind()?;
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(usize::try_from(stream.metadata()?.len())?)?;
                stream.read_to_end(&mut bytes)?;
                crate::save_resource_scope::add_photo(&owner, key, bytes).map(Completed::Database)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) session: u64,
    until: u32,
    complete: bool,
}

/// Compute the number of CFR pictures required as of an actual presentation.
fn due(
    fps: f64,
    elapsed: Duration,
    limit: u32,
    virtual_time: bool,
    written: u32,
) -> Option<(u32, bool)> {
    let end = if limit == 0 {
        u32::MAX
    } else {
        (f64::from(limit) * fps).ceil() as u32
    };
    let wanted = if virtual_time {
        written.saturating_add(1)
    } else {
        ((elapsed.as_secs_f64() * fps).floor() as u32).saturating_add(1)
    };
    let wanted = wanted.min(end);
    (wanted > written).then_some((wanted, wanted == end))
}

pub(super) struct Movie {
    pub(super) id: u64,
    target: Target,
    profile: Profile,
    settings: Settings,
    start: Option<Instant>,
    writer: Option<codec::Writer>,
}

impl Movie {
    #[cfg(native_stubs)]
    pub(super) fn prepare(id: u64, settings: Settings, path: Option<PathBuf>) -> Result<Self> {
        Self::prepare_with_profile(id, settings, path, super::profile::installed()?)
    }

    #[cfg(native_stubs)]
    pub(super) fn prepare_with_profile(
        id: u64,
        settings: Settings,
        path: Option<PathBuf>,
        ini: &str,
    ) -> Result<Self> {
        let profile = Profile::parse(ini, settings)?;
        let target = if settings.database() {
            let owner = crate::save_resource_scope::active_package()?
                .context("recording outside a saved world")?;
            let mut key = Tgi {
                type_id: super::VIDEO_TYPE,
                group: super::VIDEO_GROUP,
                instance: crate::photo_resource::counter()?,
            };
            while crate::resources::resource_exists_by_key(&key) {
                key.instance = key.instance.wrapping_add(1);
            }
            Target::Database {
                owner,
                key,
                stream: tempfile::tempfile()?,
            }
        } else {
            Target::File(output::Output::new(path.context("missing video path")?)?)
        };
        Ok(Self {
            id,
            target,
            profile,
            settings,
            start: None,
            writer: None,
        })
    }

    pub(super) fn key(&self) -> Option<Tgi> {
        match &self.target {
            Target::Database { key, .. } => Some(*key),
            Target::File(_) => None,
        }
    }

    pub(super) fn start(&mut self) {
        if self.start.is_none() {
            self.start = Some(Instant::now());
            audio::enable(self.profile.audio);
        }
    }

    pub(super) fn sample(&self, ui: bool, separate_ui: bool) -> Option<Sample> {
        if ui != (self.settings.with_ui() && separate_ui) {
            return None;
        }
        let written = self.writer.as_ref().map_or(0, codec::Writer::frames);
        let (until, complete) = due(
            self.profile.fps,
            self.start?.elapsed(),
            self.settings.time_limit(),
            self.settings.virtual_timing(),
            written,
        )?;
        Some(Sample {
            session: self.id,
            until,
            complete,
        })
    }

    pub(super) fn write(&mut self, sample: Sample, frame: &Frame) -> Result<bool> {
        let stream = self.target.stream();
        if self.writer.is_none() {
            self.writer = Some(codec::Writer::new(
                stream,
                &self.profile,
                [frame.width, frame.height],
            )?);
        }
        let writer = self.writer.as_mut().context("missing video writer")?;
        let count = sample.until.saturating_sub(writer.frames());
        if count != 0 {
            writer.write(stream, frame, count, audio::packet)?;
        }
        Ok(sample.complete)
    }

    #[cfg(native_stubs)]
    pub(super) fn finish(mut self) -> Result<Option<Completed>> {
        let Some(writer) = self.writer else {
            return Ok(None);
        };
        writer.finish(self.target.stream())?;
        self.target.publish().map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_skips_early_presentations_and_caps_missed_frames() {
        let due_at =
            |ms, virtual_time, count| due(25., Duration::from_millis(ms), 1, virtual_time, count);
        assert_eq!(due_at(0, false, 0), Some((1, false)));
        assert_eq!(due_at(25, false, 1), None);
        assert_eq!(due_at(200, false, 1), Some((6, false)));
        assert_eq!(due_at(200, true, 1), Some((2, false)));
        assert_eq!(due_at(1800, false, 6), Some((25, true)));
        assert_eq!(due_at(1800, false, 25), None);
    }
}
