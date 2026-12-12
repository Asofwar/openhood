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
