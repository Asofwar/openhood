use std::sync::Arc;

use thiserror::Error;

use crate::SAMPLE_RATE;

const MAX_FRAMES: usize = SAMPLE_RATE as usize * 30;

/// Malformed or unsupported authored sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PcmError {
    #[error("invalid or truncated RIFF/WAVE")]
    Wave,
    #[error("expected mono little-endian PCM16 at 48 kHz")]
    Format,
    #[error("sound length is outside 1 frame to 30 seconds")]
    Length,
}

/// Immutable authored mono PCM16 at 48 kHz.
#[derive(Clone)]
pub struct Clip(Arc<[i16]>);

impl Clip {
    /// Validates the duration and shares ownership of the samples.
    pub fn from_pcm(samples: Vec<i16>) -> Result<Self, PcmError> {
        if samples.is_empty() || samples.len() > MAX_FRAMES {
            return Err(PcmError::Length);
        }
        Ok(Self(samples.into()))
    }

    /// Loads a mono PCM16 WAVE with bounded chunks and standard RIFF padding.
    pub fn from_wav(bytes: &[u8]) -> Result<Self, PcmError> {
        if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
            return Err(PcmError::Wave);
        }
        let size = u32::from_le_bytes(bytes[4..8].try_into().map_err(|_| PcmError::Wave)?) as usize;
        let end = 8usize.checked_add(size).ok_or(PcmError::Wave)?;
        let mut chunks = bytes.get(12..end).ok_or(PcmError::Wave)?;
        let mut format = None;
        let mut pcm = None;
        while !chunks.is_empty() {
            let header = chunks.get(..8).ok_or(PcmError::Wave)?;
            let length =
                u32::from_le_bytes(header[4..8].try_into().map_err(|_| PcmError::Wave)?) as usize;
            let end = 8usize.checked_add(length).ok_or(PcmError::Wave)?;
            let chunk = chunks.get(8..end).ok_or(PcmError::Wave)?;
            match &header[..4] {
                b"fmt " if format.replace(chunk).is_some() => return Err(PcmError::Wave),
                b"data" if pcm.replace(chunk).is_some() => return Err(PcmError::Wave),
                _ => {}
            }
            chunks = chunks
                .get(end.checked_add(length & 1).ok_or(PcmError::Wave)?..)
                .ok_or(PcmError::Wave)?;
        }
        let fmt = format.and_then(|fmt| fmt.get(..16)).ok_or(PcmError::Wave)?;
        if fmt != format_bytes() {
            return Err(PcmError::Format);
        }
        let pcm = pcm.ok_or(PcmError::Wave)?;
        if pcm.len() % 2 != 0 {
            return Err(PcmError::Wave);
        }
        if pcm.is_empty() || pcm.len() / 2 > MAX_FRAMES {
            return Err(PcmError::Length);
        }
        Self::from_pcm(
            pcm.chunks_exact(2)
                .map(|word| i16::from_le_bytes([word[0], word[1]]))
                .collect(),
        )
    }

    /// Returns the mono frame count.
    pub fn frames(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn sample(&self, frame: usize) -> Option<f32> {
        self.0.get(frame).map(|&sample| f32::from(sample) / 32768.)
    }

    /// Encodes the authored samples as PCM16 WAVE.
    pub fn to_wav(&self) -> Vec<u8> {
        let data_len = self.0.len() as u32 * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&format_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend(self.0.iter().flat_map(|sample| sample.to_le_bytes()));
        bytes
    }
}

fn format_bytes() -> [u8; 16] {
    // PCM, mono, 48000 Hz, 96000 bytes/s, 2 bytes/frame, 16 bits/sample.
    [1, 0, 1, 0, 128, 187, 0, 0, 0, 119, 1, 0, 2, 0, 16, 0]
}
