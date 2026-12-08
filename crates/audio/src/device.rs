use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    time::Duration,
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, SampleFormat, SizedSample, StreamConfig,
};
use thiserror::Error;

use crate::{Command, Listener, Mixer, SAMPLE_RATE};

const CAPACITY: usize = 256;

/// Unavailable device, configuration or stream. The caller can continue with a silent output.
#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("no default audio output")]
    Missing,
    #[error("unsupported output configuration")]
    Format,
    #[error("audio output configuration: {0}")]
    Config(#[from] cpal::DefaultStreamConfigError),
    #[error("audio output stream: {0}")]
    Build(#[from] cpal::BuildStreamError),
    #[error("could not start audio output: {0}")]
    Play(#[from] cpal::PlayStreamError),
}

enum Update {
    Command(u64, Command),
    Listener(Listener),
    Volume(f32),
}

#[derive(Default)]
struct Status {
    cursor: AtomicU64,
    failed: AtomicBool,
}

/// Native audio output. The device callback owns the mixer and never waits for the caller.
pub struct Output {
    sender: SyncSender<Update>,
    status: Arc<Status>,
    _stream: cpal::Stream,
}

impl Output {
    /// Opens the default endpoint and starts rendering immediately.
    pub fn open(mixer: Mixer) -> Result<Self, DeviceError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(DeviceError::Missing)?;
        let supported = device.default_output_config()?;
        let config = supported.config();
        if config.channels == 0 || config.sample_rate == 0 {
            return Err(DeviceError::Format);
        }
        let (sender, commands) = mpsc::sync_channel(CAPACITY);
        let status = Arc::new(Status::default());
        let playback = Playback::new(mixer, commands, Arc::clone(&status), &config);
        let stream = match supported.sample_format() {
            SampleFormat::F32 => playback.stream::<f32>(&device, &config),
            SampleFormat::F64 => playback.stream::<f64>(&device, &config),
            SampleFormat::I16 => playback.stream::<i16>(&device, &config),
            SampleFormat::I24 => playback.stream::<cpal::I24>(&device, &config),
            SampleFormat::I32 => playback.stream::<i32>(&device, &config),
            SampleFormat::U16 => playback.stream::<u16>(&device, &config),
            SampleFormat::U32 => playback.stream::<u32>(&device, &config),
            _ => return Err(DeviceError::Format),
        }?;
        stream.play()?;
        Ok(Self {
            sender,
            status,
            _stream: stream,
        })
    }

    /// Returns the current internal sample cursor published by the device callback.
    pub fn frame(&self) -> u64 {
        self.status.cursor.load(Ordering::Relaxed)
    }

    /// Reports whether the device has reported a stream failure.
    pub fn healthy(&self) -> bool {
        !self.status.failed.load(Ordering::Relaxed)
    }

    /// Queues a time-stamped command without blocking simulation.
    pub fn schedule(&self, frame: u64, command: Command) -> bool {
        self.sender
            .try_send(Update::Command(frame, command))
            .is_ok()
    }

    /// Sends a new listener transform.
    pub fn set_listener(&self, listener: Listener) -> bool {
        self.sender.try_send(Update::Listener(listener)).is_ok()
    }

    /// Sends a new master volume.
    pub fn set_volume(&self, volume: f32) -> bool {
        self.sender.try_send(Update::Volume(volume)).is_ok()
    }
}

struct Playback {
    mixer: Mixer,
    commands: Receiver<Update>,
    status: Arc<Status>,
    channels: usize,
    rate: u64,
    phase: u64,
    from: [f32; 2],
    to: [f32; 2],
    started: bool,
}

impl Playback {
    fn new(
        mixer: Mixer,
        commands: Receiver<Update>,
        status: Arc<Status>,
        config: &StreamConfig,
    ) -> Self {
        Self {
            mixer,
            commands,
            status,
            channels: usize::from(config.channels),
            rate: u64::from(config.sample_rate),
            phase: 0,
            from: [0.; 2],
            to: [0.; 2],
            started: false,
        }
    }

    fn stream<T: SizedSample + FromSample<f32>>(
        mut self,
        device: &cpal::Device,
        config: &StreamConfig,
    ) -> Result<cpal::Stream, cpal::BuildStreamError> {
        let status = Arc::clone(&self.status);
        device.build_output_stream(
            config,
            move |buffer: &mut [T], _| self.render(buffer),
            move |_| {
                status.failed.store(true, Ordering::Relaxed);
            },
            Some(Duration::from_millis(250)),
        )
    }

    fn render<T: SizedSample + FromSample<f32>>(&mut self, buffer: &mut [T]) {
        for update in self.commands.try_iter().take(CAPACITY) {
            match update {
                Update::Command(frame, command) => {
                    self.mixer.schedule(frame, command);
                }
                Update::Listener(listener) => self.mixer.set_listener(listener),
                Update::Volume(volume) => self.mixer.set_volume(volume),
            }
        }
        if !self.started && self.rate != u64::from(SAMPLE_RATE) {
            self.from = self.mixer.next_frame();
            self.to = self.mixer.next_frame();
            self.started = true;
        }
        for outputs in buffer.chunks_mut(self.channels) {
            let [left, right] = self.sample();
            match outputs {
                [mono] => *mono = T::from_sample((left + right) * 0.5),
                [first, second, remaining @ ..] => {
                    *first = T::from_sample(left);
                    *second = T::from_sample(right);
                    remaining.fill(T::from_sample(0.));
                }
                [] => {}
            }
        }
        self.status
            .cursor
            .store(self.mixer.frame(), Ordering::Relaxed);
    }

    fn sample(&mut self) -> [f32; 2] {
        if self.rate == u64::from(SAMPLE_RATE) {
            return self.mixer.next_frame();
        }
        let fraction = self.phase as f32 / self.rate as f32;
        let mixed = std::array::from_fn(|channel| {
            self.from[channel] + (self.to[channel] - self.from[channel]) * fraction
        });
        self.phase += u64::from(SAMPLE_RATE);
        while self.phase >= self.rate {
            self.phase -= self.rate;
            self.from = self.to;
            self.to = self.mixer.next_frame();
        }
        mixed
    }
}
