//! Streaming writers for the two containers accepted by the recording facade.
//! Only a single compressed picture and the small AVI index survive each call.
mod adpcm;
mod avi;
mod flv;
mod vp6;

use super::{
    profile::{Encoding, Profile},
    Frame, StreamInfo,
};
use anyhow::{ensure, Context, Result};
use image::{imageops, ImageBuffer, Rgba};
use std::io::{Seek, Write};

pub(super) fn stream_info(bytes: &[u8]) -> Option<StreamInfo> {
    let info = if bytes.starts_with(b"RIFF") {
        avi::vp6_info(bytes)?
    } else if bytes.starts_with(b"FLV") {
        flv::vp6_info(bytes)?
    } else {
        return None;
    };
    let (_, width, height, fps, duration) = info;
    ((1..4096).contains(&width)
        && (1..4096).contains(&height)
        && (1.0..=240.).contains(&fps)
        && duration > 0)
        .then_some(info)
}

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
    handler: [u8; 4],
    sample_rate: u32,
    adpcm: bool,
}

impl Format {
    fn milliseconds(&self, frames: u32) -> u64 {
        (1000. * f64::from(frames) / self.fps).round() as u64
    }

    fn samples(&self, frames: u32) -> u64 {
        (f64::from(self.sample_rate) * f64::from(frames) / self.fps).round() as u64
    }

    fn picture(&self, image: &Frame, quality: u8, vp6: Option<&vp6::Encoder>) -> Result<Vec<u8>> {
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
        if self.encoding.vp6() {
            vp6.context("VP6 encoder missing")?.picture(self, rgba)
        } else if self.encoding == Encoding::ScreenVideo {
            flv::picture(self.size, rgba)
        } else {
            avi::picture(self, rgba, quality)
        }
    }
}

pub(super) struct Writer {
    format: Format,
    vp6: Option<vp6::Encoder>,
    sound: adpcm::Encoder,
    index: Option<avi::Index>,
    frames: u32,
    previous: Vec<u8>,
    quality: u8,
    target_bytes: f64,
}

impl Writer {
    pub(super) fn new(out: &mut impl Write, profile: &Profile, source: [u32; 2]) -> Result<Self> {
        let flash = profile.encoding.flv();
        let mut format = Format {
            size: profile.dimensions(source)?,
            fps: profile.fps,
            encoding: profile.encoding,
            adpcm: profile.adpcm,
            handler: if profile.encoding == Encoding::Mjpeg {
                *b"MJPG"
            } else {
                *b"DIB "
            },
            sample_rate: if !profile.audio {
                0
            } else if flash {
                44100
            } else {
                oh_audio::SAMPLE_RATE
            },
        };
        let vp6 = profile
            .encoding
            .vp6()
            .then(|| vp6::Encoder::open(&mut format, profile.bitrate))
            .transpose()?;
        let index = if flash {
            flv::header(out, &format, 0)?;
            None
        } else {
            Some(avi::Index::begin(out, &format)?)
        };
        Ok(Self {
            format,
            vp6,
            sound: adpcm::Encoder::default(),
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
        let picture = self
            .format
            .picture(image, self.quality, self.vp6.as_ref())?;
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
            let timestamp = self.format.milliseconds(self.frames) as u32;
            if let Some(index) = &mut self.index {
                index.append(out, self.format.encoding, sample)?;
            } else {
                flv::append(out, timestamp, sample)?;
            }
            if self.format.adpcm {
                self.sound.push(&pcm);
                self.flush_blocks(out, false)?;
            } else if !pcm.is_empty() {
                self.audio_packet(out, timestamp, &pcm)?;
            }
            self.frames += 1;
        }
        self.previous = picture;
        Ok(())
    }

    fn audio_packet(&mut self, out: &mut impl Write, ms: u32, data: &[u8]) -> Result<()> {
        if let Some(index) = &mut self.index {
            index.sound(out, data)
        } else {
            flv::sound(out, ms, data, self.format.adpcm)
        }
    }

    fn flush_blocks(&mut self, out: &mut impl Write, flush: bool) -> Result<()> {
        while let Some((first, data)) = self.sound.next(self.format.encoding.flv(), flush) {
            let ms = u32::try_from(first * 1000 / u64::from(self.format.sample_rate))?;
            self.audio_packet(out, ms, &data)?;
        }
        Ok(())
    }

    pub(super) fn finish(mut self, out: &mut (impl Write + Seek)) -> Result<()> {
        ensure!(self.frames > 0, "no video frames");
        self.flush_blocks(out, true)?;
        if let Some(encoder) = self.vp6 {
            encoder.finish()?;
        }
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
pub(super) fn sample_clip(frames: u32) -> Result<Vec<u8>> {
    let profile = Profile {
        encoding: Encoding::Rgb24,
        size: [16, 16],
        fps: 25.,
        audio: false,
        adpcm: false,
        bitrate: 0,
    };
    let image = Frame {
        width: 16,
        height: 16,
        rgba: [200, 10, 30, 255].repeat(256),
    };
    let mut out = std::io::Cursor::new(Vec::new());
    let mut clip = Writer::new(&mut out, &profile, [16, 16])?;
    clip.write(&mut out, &image, frames, |_, _| Vec::new())?;
    clip.finish(&mut out)?;
    Ok(out.into_inner())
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
    fn vp6_stream_headers_select_the_continuous_decoder() -> Result<()> {
        let mut format = Format {
            size: [64, 48],
            fps: 25.,
            encoding: Encoding::Vp6Avi,
            handler: *b"VP62",
            sample_rate: 0,
            adpcm: false,
        };
        let mut out = Cursor::new(Vec::new());
        // Minimal synthetic picture headers. These do not require an installed driver.
        let packet = [0, 2, 3, 4, 3, 4];
        let mut index = avi::Index::begin(&mut out, &format)?;
        for _ in 0..2 {
            index.append(&mut out, format.encoding, &packet)?;
        }
        index.finish(&mut out, &format, 2)?;
        assert_eq!(stream_info(out.get_ref()), Some(("avi", 64, 48, 25., 80)));
        assert!(decode_video(out.get_ref(), 0).is_none());

        format.encoding = Encoding::Vp6Flv;
        let mut flash = Vec::new();
        flv::header(&mut flash, &format, 2)?;
        for ms in [0, 40] {
            flv::append(&mut flash, ms, &[&[0x14, 0x12][..], &packet].concat())?;
        }
        assert_eq!(stream_info(&flash), Some(("flv", 63, 46, 25., 80)));
        assert!(decode_video(&flash, 0).is_none());
        Ok(())
    }

    #[test]
    fn container_roundtrip_preserves_duration_order_padding_and_partial_tiles() -> Result<()> {
        for encoding in [
            Encoding::Mjpeg,
            Encoding::Rgb24,
            Encoding::Rgb32,
            Encoding::ScreenVideo,
        ] {
            for (audio, adpcm) in [(true, true), (true, false), (false, false)] {
                let profile = Profile {
                    encoding,
                    size: [73, 69],
                    fps: 25.,
                    audio,
                    adpcm,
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
                let contents = [magic, &bytes].concat();
                let _ = stream_info(&contents);
                let _ = decode_video(&contents, time);
            }
        }
    }
}
