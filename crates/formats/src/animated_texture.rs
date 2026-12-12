//! RCOL animated textures containing complete DDS images.

use crate::rcol::{self, reader::Reader, Error};

const MIN_PLAYBACK_RATE: f64 = 1e-5;

/// A sequence of separately encoded DDS images.
#[derive(Debug)]
pub struct AnimatedTexture<'a> {
    /// The source frame rate in frames per second, before applying the native fallback.
    pub timing: f32,
    frames: Vec<&'a [u8]>,
}

impl<'a> AnimatedTexture<'a> {
    /// Returns the effective base frame rate, before any per-material playback override.
    pub fn frame_rate_hz(&self) -> f64 {
        let rate = f64::from(self.timing);
        if rate > MIN_PLAYBACK_RATE {
            rate
        } else {
            1.
        }
    }

    /// Returns the initial DDS image for a static preview.
    pub fn first_frame(&self) -> &'a [u8] {
        self.frames[0]
    }

    /// Returns images in sequence order, each with its original DDS header.
    pub fn frames(&self) -> &[&'a [u8]] {
        &self.frames
    }
}

/// Reads one version-one ANIM chunk and borrows its frame data.
pub fn parse(data: &[u8]) -> Result<AnimatedTexture<'_>, Error> {
    let graph = rcol::parse(data)?;
    let mut chunks = graph.chunks.iter().filter(|chunk| chunk.has_tag(b"ANIM"));
    let chunk = chunks.next().ok_or(Error::Reference("ANIM chunk"))?;
    if chunks.next().is_some() {
        return Err(Error::Invalid("multiple ANIM chunks"));
    }
    parse_chunk(chunk.data)
}

fn parse_chunk(data: &[u8]) -> Result<AnimatedTexture<'_>, Error> {
    let mut reader = Reader::tagged(data, b"ANIM", "ANIM chunk")?;
    if reader.word()? != 1 {
        return Err(Error::Invalid("ANIM version"));
    }
    let timing = f32::from_bits(reader.word()?);
    if !timing.is_finite() {
        return Err(Error::Invalid("ANIM timing"));
    }
    let count = reader.count()?;
    let table_start = data.len() - reader.remaining().len();
    let table_size = count
        .checked_mul(4)
        .ok_or(Error::Invalid("ANIM frame count"))?;
    let mut table = Reader::new(reader.take(table_size)?, "ANIM frame offsets");
    let frame_data_start = data.len() - reader.remaining().len();
    if count == 0 {
        return Err(Error::Invalid("ANIM frame count"));
    }
    let mut frames = Vec::new();
    frames.try_reserve_exact(count)?;
    let mut start = frame_data_start;
    for index in 0..count {
        let after_offset = table_start + (index + 1) * 4;
        let position = after_offset
            .checked_add(table.count()?)
            .ok_or(Error::Invalid("ANIM frame offset"))?;
        if index == 0 {
            if position != frame_data_start {
                return Err(Error::Invalid("ANIM frame offset"));
            }
        } else {
            frames.push(dds_span(data, start, position)?);
        }
        start = position;
    }
    frames.push(dds_span(data, start, data.len())?);
    Ok(AnimatedTexture { timing, frames })
}

fn dds_span(data: &[u8], start: usize, end: usize) -> Result<&[u8], Error> {
    data.get(start..end)
        .filter(|frame| frame.len() >= 128 && frame.starts_with(b"DDS "))
        .ok_or(Error::Invalid("ANIM DDS frame"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture() -> Vec<u8> {
        let mut data = Vec::new();
        for word in [3u32, 1, 0, 0, 1, 42, 0, 0x63a3_3ea7, 0, 44, 282] {
            data.extend(word.to_le_bytes());
        }
        data.extend(b"ANIM");
        for word in [1, 2.5f32.to_bits(), 2, 4, 129] {
            data.extend(word.to_le_bytes());
        }
        for fill in [1, 2] {
            data.extend(b"DDS ");
            data.extend([fill; 125]);
        }
        data
    }

    #[test]
    fn reads_embedded_images_using_individual_relative_offsets() {
        let data = fixture();
        let animation = parse(&data).unwrap();
        assert_eq!(animation.timing, 2.5);
        assert_eq!(animation.frame_rate_hz(), 2.5);
        assert_eq!(animation.frames(), [&data[68..197], &data[197..326]]);
        assert_eq!(animation.first_frame(), &data[68..197]);
    }

    #[test]
    fn uses_the_native_fallback_for_low_rates() {
        let mut data = fixture();
        for rate in [-2.0f32, 0., 1e-5] {
            data[52..56].copy_from_slice(&rate.to_bits().to_le_bytes());
            assert_eq!(parse(&data).unwrap().frame_rate_hz(), 1.);
        }
        data[52..56].copy_from_slice(&0.125f32.to_bits().to_le_bytes());
        assert_eq!(parse(&data).unwrap().frame_rate_hz(), 0.125);
        data[52..56].copy_from_slice(&f32::NAN.to_bits().to_le_bytes());
        assert!(parse(&data).is_err());
    }

    #[test]
    fn rejects_invalid_frame_offsets_and_truncation() {
        let mut data = fixture();
        for size in 0..data.len() {
            assert!(
                parse(&data[..size]).is_err(),
                "unexpected success for {size} bytes"
            );
        }
        data[64..68].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&data).is_err());
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a base-game installation"]
    fn reads_smoke_alarm_frames_from_installed_package() {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").expect("missing OPENHOOD_GAME_DIR");
        let package = oh_dbpf::Package::open(
            std::path::Path::new(&root).join("GameData/Shared/Packages/FullBuild2.package"),
        )
        .unwrap();
        let key = "63A33EA7:00000000:C657736814D7AACB".parse().unwrap();
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .expect("missing smoke alarm ANIM key");
        let data = package.read(entry).unwrap();
        let animation = parse(&data).unwrap();
        assert_eq!(animation.timing, 1.);
        assert_eq!(animation.frames().len(), 2);
        let first = crate::texture::parse(animation.first_frame()).unwrap();
        let second = crate::texture::parse(animation.frames()[1]).unwrap();
        assert_eq!(first.mips()[0].dimensions(), (8, 8));
        assert_eq!(first.format(), crate::texture::Format::Bgra8);
        assert_eq!(second.mips()[0].dimensions(), (32, 32));
        assert_eq!(second.format(), crate::texture::Format::Bc3);

        let package = oh_dbpf::Package::open(
            std::path::Path::new(&root).join("GameData/Shared/Packages/DeltaBuild0.package"),
        )
        .unwrap();
        let model = "01D10F34:00000000:0000000000EDA81A".parse().unwrap();
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == model)
            .expect("missing smoke alarm MLOD");
        let data = package.read(entry).unwrap();
        let mesh = rcol::parse(&data).unwrap().decode_mesh().unwrap();
        assert!(mesh
            .parts
            .iter()
            .flat_map(|part| &part.textures)
            .any(|binding| binding.parameter == rcol::DIFFUSE_MAP && binding.texture == key));
    }

    proptest! {
        #[test]
        fn accepts_untrusted_inputs_without_panicking(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse(&bytes);
            let mut chunk = b"ANIM\x01\0\0\0\0\0\x80\x3f".to_vec();
            chunk.extend(&bytes);
            let _ = parse_chunk(&chunk);
        }
    }
}
