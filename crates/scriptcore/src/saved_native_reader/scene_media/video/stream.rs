//! One decoder process per active stream. All input is already resolved
//! package data. FFmpeg receives neither paths nor network URLs.
use super::Frame;
use std::{
    io::{Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
    sync::Arc,
    thread::{self, JoinHandle},
};

struct Pipe {
    process: Child,
    output: ChildStdout,
    feed: Option<JoinHandle<()>>,
}

impl Pipe {
    fn open(bytes: Arc<[u8]>, format: &str, args: &[&str]) -> Option<Self> {
        if !matches!(format, "ea" | "avi" | "flv") {
            return None;
        }
        let mut decoder = Command::new("ffmpeg");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            decoder.creation_flags(0x0800_0000);
        }
        let mut process = decoder
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                "pipe",
                "-f",
                format,
                "-i",
                "pipe:0",
            ])
            .args(args)
            .arg("pipe:1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| eprintln!("Could not open the local {format} decoder: {e}"))
            .ok()?;
        let mut input = process.stdin.take()?;
        let output = process.stdout.take()?;
        let mut pipe = Self {
            process,
            output,
            feed: None,
        };
        pipe.feed = Some(
            thread::Builder::new()
                .name("movie-input".into())
                .spawn(move || {
                    // Early close is expected when the object is stopped or replaced.
                    let _ = input.write_all(&bytes);
                })
                .ok()?,
        );
        Some(pipe)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // Only reap the process opened by this stream. Closing the reader
        // releases a feeder blocked in a write to a full pipe.
        let _ = self.process.kill();
        let _ = self.process.wait();
        if let Some(feed) = self.feed.take() {
            let _ = feed.join();
        }
    }
}

pub(super) struct FrameStream {
    pipe: Pipe,
    width: u32,
    height: u32,
    len: usize,
}

impl FrameStream {
    pub(super) fn open(bytes: Arc<[u8]>, format: &str, width: u32, height: u32) -> Option<Self> {
        let pixels = width.checked_mul(height)?;
        if pixels == 0 || pixels > 4096 * 4096 {
            return None;
        }
        let len = usize::try_from(pixels.checked_mul(4)?).ok()?;
        let scale = format!("scale={width}:{height}");
        let pipe = Pipe::open(
            bytes,
            format,
            &[
                "-an", "-map", "0:v:0", "-vsync", "0", "-vf", &scale, "-pix_fmt", "rgba", "-f",
                "rawvideo",
            ],
        )?;
        Some(Self {
            pipe,
            width,
            height,
            len,
        })
    }

    pub(super) fn next(&mut self) -> Option<Frame> {
        let mut rgba = vec![0; self.len];
        self.pipe.output.read_exact(&mut rgba).ok()?;
        Some(Frame {
            width: self.width,
            height: self.height,
            rgba,
        })
    }
}

/// Decode stereo PCM once, letting the existing object mixer control the
/// lifetime, placement, attenuation and loop point of the base_tv handle.
pub(super) fn audio(
    bytes: Arc<[u8]>,
    format: &str,
    duration_ms: u64,
    looping: bool,
) -> Option<oh_audio::ResidentPcm> {
    let rate = oh_audio::SAMPLE_RATE;
    // Allow a final interleaved packet, but reject an unbounded audio track.
    let max_bytes = duration_ms
        .checked_add(1000)?
        .checked_mul(u64::from(rate))?
        .checked_mul(8)?
        .checked_div(1000)?
        .min(256 << 20);
    let mut pipe = Pipe::open(
        bytes,
        format,
        &[
            "-vn",
            "-map",
            "0:a:0",
            "-ac",
            "2",
            "-ar",
            &rate.to_string(),
            "-f",
            "f32le",
        ],
    )?;
    let mut raw = Vec::new();
    (&mut pipe.output)
        .take(max_bytes + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.is_empty() || raw.len() as u64 > max_bytes || raw.len() % 8 != 0 {
        return None;
    }
    let samples: Vec<_> = raw
        .chunks_exact(4)
        .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .collect();
    oh_audio::ResidentPcm::interleaved(samples.into(), 2, rate, looping.then_some(0))
}
