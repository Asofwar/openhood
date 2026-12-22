//! Resident SNR audio: dispatch on the codec in the header's first byte.

use thiserror::Error;

pub use crate::audio_xas::Decoded;
use crate::{audio_ealayer3, audio_xas};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("too short for an SNR header")]
    Truncated,
    #[error("unsupported SNR version or codec byte {0:#04x}")]
    Codec(u8),
    #[error("unsupported SNR storage {0}")]
    Storage(u32),
    #[error("unsupported SNR channel count {0}")]
    Channels(usize),
    #[error("unsupported SNR sample rate {0}")]
    Rate(u32),
    #[error(transparent)]
    Xas(#[from] audio_xas::Error),
    #[error(transparent)]
    Layer3(#[from] audio_ealayer3::Error),
}

/// Decode a resident SNR: EA XAS (codec 4) or EA Layer 3 (codec 5), both
/// AudioCore version 0.
pub fn decode(bytes: &[u8]) -> Result<Decoded, Error> {
    match bytes.first().ok_or(Error::Truncated)? {
        0x04 => Ok(audio_xas::decode(bytes)?),
        0x05 => Ok(audio_ealayer3::decode(bytes)?),
        &other => Err(Error::Codec(other)),
    }
}

/// What an SNR header says of its sound, whatever holds the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub sample_rate: u32,
    /// Channels in the mixer's order (see `docs/formats/audio.md`).
    pub channels: usize,
    pub frames: usize,
    /// A present value repeats from this frame to the end.
    pub loop_start: Option<usize>,
    /// The audio is in the SNS of the same key.
    pub streamed: bool,
}

impl Header {
    pub fn read(snr: &[u8]) -> Result<Self, Error> {
        let word = |at: usize| {
            let bytes = snr.get(at..at + 4).ok_or(Error::Truncated)?;
            Ok::<_, Error>(u32::from_be_bytes(bytes.try_into().unwrap()))
        };
        let (format, info) = (word(0)?, word(4)?);
        let codec = (format >> 24) as u8;
        if !matches!(codec, 0x04 | 0x05) {
            return Err(Error::Codec(codec));
        }
        // Only Layer 3 is known with its audio in an SNS.
        let storage = info >> 30;
        if storage > u32::from(codec == 0x05) {
            return Err(Error::Storage(storage));
        }
        let channels = ((format >> 18) & 0x3f) as usize + 1;
        let sample_rate = format & 0x3_ffff;
        let (most_channels, known_rate) = match codec {
            0x04 => (audio_xas::MAX_CHANNELS, sample_rate != 0),
            _ => (
                audio_ealayer3::MAX_CHANNELS,
                audio_ealayer3::RATES.contains(&sample_rate),
            ),
        };
        if channels > most_channels {
            return Err(Error::Channels(channels));
        }
        if !known_rate {
            return Err(Error::Rate(sample_rate));
        }
        let looping = info & 0x2000_0000 != 0;
        Ok(Self {
            sample_rate,
            channels,
            frames: (info & 0x1fff_ffff) as usize,
            loop_start: looping.then(|| word(8)).transpose()?.map(|n| n as usize),
            streamed: storage == 1,
        })
    }
}

/// An SNR sound with a checked layout, decoded range by range as it plays.
#[derive(Debug)]
pub enum Stream {
    Xas(audio_xas::Stream),
    Layer3(audio_ealayer3::Stream),
}

impl Stream {
    /// Check the layout of a resident SNR, or of an SNR header with its
    /// external stream in `sns`.
    pub fn open(snr: &[u8], sns: Option<&[u8]>) -> Result<Self, Error> {
        match snr.first().ok_or(Error::Truncated)? {
            0x04 if sns.is_none() => Ok(Self::Xas(audio_xas::Stream::open(snr)?)),
            0x04 | 0x05 => Ok(Self::Layer3(audio_ealayer3::Stream::open(snr, sns)?)),
            &other => Err(Error::Codec(other)),
        }
    }

    /// Decode the interleaved frames from `first` on into `out`, the same
    /// samples whatever the range. The range must lie inside the sound.
    pub fn read(&self, first: usize, out: &mut [f32]) -> Result<(), Error> {
        match self {
            Self::Xas(stream) => stream.read(first, out)?,
            Self::Layer3(stream) => stream.read(first, out)?,
        }
        Ok(())
    }
}
