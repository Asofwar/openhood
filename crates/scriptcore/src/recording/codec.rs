//! Streaming writers for the two containers accepted by the recording facade.
//! Only a single compressed picture and the small AVI index survive each call.
mod avi;
mod flv;

use super::{
    profile::{Encoding, Profile},
    Frame,
};
use anyhow::{ensure, Context, Result};
use image::{imageops, ImageBuffer, Rgba};
use std::io::{Seek, Write};

pub(crate) fn decode_video(bytes: &[u8], time_ms: u64) -> Option<(Frame, u64)> {
    if bytes.starts_with(b"RIFF") {
        avi::decode(bytes, time_ms)
    } else if bytes.starts_with(b"FLV") {
        flv::decode(bytes, time_ms)
    } else {
        None
    }
}

struct Format {
    size: [u32; 2],
    fps: f64,
    encoding: Encoding,
    sample_rate: u32,
}

impl Format {
    fn milliseconds(&self, frames: u32) -> u64 {
        (1000. * f64::from(frames) / self.fps).round() as u64
    }

    fn samples(&self, frames: u32) -> u64 {
        (f64::from(self.sample_rate) * f64::from(frames) / self.fps).round() as u64
    }

    fn picture(&self, image: &Frame, quality: u8) -> Result<Vec<u8>> {
        let [width, height] = self.size;
        let resized;
        let rgba = if [image.width, image.height] == self.size {
            &image.rgba[..]
        } else {
            let source = ImageBuffer::<Rgba<u8>, _>::from_raw(
                image.width,
                image.height,
                image.rgba.as_slice(),
            )
            .context("invalid recording source")?;
            resized = imageops::resize(&source, width, height, imageops::FilterType::Triangle);
            resized.as_raw().as_slice()
        };
        if self.encoding == Encoding::ScreenVideo {
            flv::picture(self.size, rgba)
        } else {
            avi::picture(self, rgba, quality)
        }
    }
}

pub(super) struct Writer {
    format: Format,
    index: Option<avi::Index>,
    frames: u32,
    previous: Vec<u8>,
    quality: u8,
    target_bytes: f64,
}

impl Writer {
    pub(super) fn new(out: &mut impl Write, profile: &Profile, source: [u32; 2]) -> Result<Self> {
        let screen = profile.encoding == Encoding::ScreenVideo;
        let format = Format {
            size: profile.dimensions(source)?,
            fps: profile.fps,
            encoding: profile.encoding,
            sample_rate: if !profile.audio {
                0
            } else if screen {
                44100
            } else {
                oh_audio::SAMPLE_RATE
            },
        };
        let index = if screen {
            flv::header(out, &format, 0)?;
            None
        } else {
            Some(avi::Index::begin(out, &format)?)
        };
        Ok(Self {
            format,
            index,
            frames: 0,
            previous: Vec::new(),
            quality: 85,
            target_bytes: f64::from(profile.bitrate) / (8. * profile.fps),
        })
    }

    pub(super) fn frames(&self) -> u32 {
        self.frames
    }

    pub(super) fn write(
        &mut self,
        out: &mut impl Write,
        image: &Frame,
        count: u32,
        mut audio: impl FnMut(u32, usize) -> Vec<u8>,
    ) -> Result<()> {
        let end = self
            .frames
            .checked_add(count)
            .context("recording length overflow")?;
        ensure!(
            self.format.milliseconds(end) <= u64::from(u32::MAX),
            "recording timestamp overflow"
        );
        let picture = self.format.picture(image, self.quality)?;
        if self.format.encoding == Encoding::Mjpeg && self.target_bytes > 0. {
            let ratio = picture.len() as f64 / self.target_bytes;
            self.quality = if ratio > 1.15 {
                self.quality.saturating_sub(3).max(10)
            } else if ratio < 0.85 {
                self.quality.saturating_add(2).min(97)
            } else {
                self.quality
            };
        }
        while self.frames < end {
            let sample = if self.frames + 1 == end || self.previous.is_empty() {
                &picture
            } else {
                &self.previous
            };
            let samples =
                (self.format.samples(self.frames + 1) - self.format.samples(self.frames)) as usize;
            let pcm = if samples > 0 {
                audio(self.format.sample_rate, samples)
            } else {
                Vec::new()
            };
            ensure!(pcm.len() == samples * 4, "incomplete stereo audio packet");
            if let Some(index) = &mut self.index {
                index.append(out, self.format.encoding, sample, &pcm)?;
            } else {
                flv::append(
                    out,
                    self.format.milliseconds(self.frames) as u32,
                    sample,
                    &pcm,
                )?;
            }
            self.frames += 1;
        }
        self.previous = picture;
        Ok(())
    }

    pub(super) fn finish(self, out: &mut (impl Write + Seek)) -> Result<()> {
        ensure!(self.frames > 0, "no video frames");
        if let Some(index) = self.index {
            index.finish(out, &self.format, self.frames)?;
        } else {
            out.rewind()?;
            flv::header(out, &self.format, self.frames)?;
        }
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::Cursor;

    fn color(rgb: [u8; 3]) -> Frame {
        let [r, g, b] = rgb;
        Frame {
            width: 73,
            height: 69,
            rgba: [r, g, b, 255].repeat(73 * 69),
        }
    }

    #[test]
    fn container_roundtrip_preserves_duration_order_padding_and_partial_tiles() -> Result<()> {
        for encoding in [
            Encoding::Mjpeg,
            Encoding::Rgb24,
            Encoding::Rgb32,
            Encoding::ScreenVideo,
        ] {
            for audio in [true, false] {
                let profile = Profile {
                    encoding,
                    size: [73, 69],
                    fps: 25.,
                    audio,
                    bitrate: 0,
                };
                let mut out = Cursor::new(Vec::new());
                let mut stream = Writer::new(&mut out, &profile, [73, 69])?;
                let red = color([202, 11, 30]);
                let mut blue = color([4, 26, 187]);
                blue.rgba[..4].copy_from_slice(&[0, 128, 0, 255]);
                let mut samples = 0;
                let mut sound = |_: u32, n: usize| {
                    samples += n;
                    vec![5; n * 4]
                };
                stream.write(&mut out, &red, 1, &mut sound)?;
                stream.write(&mut out, &blue, 2, &mut sound)?;
                assert_eq!(samples as u64, stream.format.samples(3));
                assert_eq!(stream.frames(), 3);
                stream.finish(&mut out)?;
                let bytes = out.into_inner();
                let (first, duration) = decode_video(&bytes, 60).context("first frame missing")?;
                assert_eq!(duration, 120);
                assert!(first.rgba[0] > 180);
                let (last, duration) =
                    decode_video(&bytes, u64::MAX).context("last frame missing")?;
                assert_eq!(duration, 120);
                assert!(last.rgba[last.rgba.len() - 2] > 165);
                if encoding != Encoding::Mjpeg {
                    assert_eq!(last, blue);
                }
                for n in [0, 1, 3, 9, 16, 24, 95, 128, 192, 240, bytes.len() - 1] {
                    let _ = decode_video(&bytes[..n], 0);
                }
            }
        }
        Ok(())
    }

    proptest! {
        #[test]
        fn untrusted_packets_never_require_a_complete_header(bytes in prop::collection::vec(any::<u8>(), 0..1024), time in any::<u64>()) {
            for magic in [b"RIFF".as_slice(), b"FLV"] {
                let _ = decode_video(&[magic, &bytes].concat(), time);
            }
        }
    }
}
