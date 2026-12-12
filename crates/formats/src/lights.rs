use crate::rcol::{reader::Reader, Error, Rcol};

/// Size of one authored light record in a LITE chunk.
pub const LIGHT_RECORD_BYTES: usize = 128;

/// One authored light record, kept as the engine copies it.
#[derive(Debug, Clone, PartialEq)]
pub struct LightRecord {
    /// Light kind in the first word.
    pub kind: u32,
    /// The remaining 31 words of the record.
    pub words: [u32; 31],
}

impl LightRecord {
    /// Light position in words 1 to 3, which every light constructor reads.
    pub fn position(&self) -> [f32; 3] {
        [0, 1, 2].map(|index| f32::from_bits(self.words[index]))
    }

    /// Light intensity in word 7.
    pub fn intensity(&self) -> f32 {
        f32::from_bits(self.words[6])
    }

    /// Light color in words 4 to 6, which the lighting solver accumulates.
    pub fn color(&self) -> [f32; 3] {
        [3, 4, 5].map(|index| f32::from_bits(self.words[index]))
    }
}

/// Lights and occluder data of a LITE chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectLights {
    /// Chunk version; the engine refuses versions below 2.
    pub version: u32,
    /// Authored light records.
    pub lights: Vec<LightRecord>,
    /// Occluder count from the packed header word.
    pub occluder_count: u8,
    /// Occluder words read from version 3 on.
    pub occluder_words: Vec<u32>,
}

/// Words in one occluder record.
pub const OCCLUDER_RECORD_WORDS: usize = 14;

/// One occluder record as `0x6B1190` turns it into a solver occluder.
#[derive(Debug, Clone, PartialEq)]
pub enum Occluder {
    /// Kind 0, `Lighting/3DDiscOccluder`.
    Disc {
        /// Words 1 to 3, stored at `+0x50`; the rectangle shares this slot.
        center: [f32; 3],
        /// Words 4 to 6, normalised into `+0x60`.
        normal: [f32; 3],
        /// Word 7, the squared radius, stored at `+0x70`.
        radius_squared: f32,
        /// Word 13, the slab thickness, stored at `+0x10`.
        thickness: f32,
    },
    /// Kind 1, `Lighting/3DRectOccluder`.
    Rect {
        /// Words 1 to 3, the corner, stored at `+0x20`.
        corner: [f32; 3],
        /// Words 4 to 6, the normal, normalised into `+0x30`.
        normal: [f32; 3],
        /// Words 7 to 9, the first axis, stored at `+0x40`. Its length is
        /// the reciprocal size.
        u: [f32; 3],
        /// Words 10 to 12, the second axis, stored at `+0x50`.
        v: [f32; 3],
        /// Word 13, the slab thickness, stored at `+0x10`.
        thickness: f32,
    },
    /// Any other kind, which the solver skips.
    Skipped(u32),
}

impl ObjectLights {
    /// Splits the occluder words into the records the solver walks.
    pub fn occluders(&self) -> Vec<Occluder> {
        self.occluder_words
            .chunks_exact(OCCLUDER_RECORD_WORDS)
            .take(self.occluder_count.into())
            .map(occluder)
            .collect()
    }
}

fn occluder(words: &[u32]) -> Occluder {
    let float = |index: usize| f32::from_bits(words[index]);
    let vector = |index: usize| [float(index), float(index + 1), float(index + 2)];
    match words[0] {
        0 => Occluder::Disc {
            center: vector(1),
            normal: vector(4),
            radius_squared: float(7),
            thickness: float(13),
        },
        1 => Occluder::Rect {
            corner: vector(1),
            normal: vector(4),
            u: vector(7),
            v: vector(10),
            thickness: float(13),
        },
        kind => Occluder::Skipped(kind),
    }
}

/// Reads the LITE chunk of a light scenegraph as `0x69D0B0` does.
pub fn parse_lights(graph: &Rcol<'_>) -> Result<ObjectLights, Error> {
    let chunk = graph
        .chunks
        .iter()
        .find(|chunk| chunk.has_tag(b"LITE"))
        .ok_or(Error::Invalid("LITE chunk"))?;
    parse_chunk(chunk.data)
}

fn parse_chunk(data: &[u8]) -> Result<ObjectLights, Error> {
    let mut reader = Reader::tagged(data, b"LITE", "LITE chunk")?;
    let version = reader.word()?;
    if version < 2 {
        return Err(Error::Invalid("LITE version"));
    }
    reader.skip(4)?;
    let packed = reader.word()?;
    let light_count = (packed & 0xff) as usize;
    let occluder_count = (packed >> 8) as u8;
    let word_count = (packed >> 16) as usize;
    let mut lights = Vec::with_capacity(light_count);
    for _ in 0..light_count {
        let kind = reader.word()?;
        let mut words = [0; 31];
        for word in &mut words {
            *word = reader.word()?;
        }
        lights.push(LightRecord { kind, words });
    }
    let occluder_words = if version > 2 {
        (0..word_count)
            .map(|_| reader.word())
            .collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    Ok(ObjectLights {
        version,
        lights,
        occluder_count,
        occluder_words,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(version: u32, packed: u32, lights: &[(u32, [f32; 3])], occluders: &[u32]) -> Vec<u8> {
        let mut bytes = b"LITE".to_vec();
        for word in [version, 0x104, packed] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        for (kind, color) in lights {
            let mut record = [0u32; 32];
            record[0] = *kind;
            record[1..4].copy_from_slice(&[0.5f32, 1.5, -2.0].map(f32::to_bits));
            record[4..7].copy_from_slice(&color.map(f32::to_bits));
            record[7] = 11f32.to_bits();
            for word in record {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        for word in occluders {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn lights_and_occluder_words_follow_the_packed_header() {
        let data = chunk(
            4,
            0x0002_0102,
            &[(3, [1.0, 0.5, 0.25]), (7, [0.0; 3])],
            &[1, 9],
        );
        let lights = parse_chunk(&data).unwrap();
        assert_eq!(lights.version, 4);
        assert_eq!(lights.lights.len(), 2);
        assert_eq!(lights.lights[0].kind, 3);
        assert_eq!(lights.lights[0].color(), [1.0, 0.5, 0.25]);
        assert_eq!(lights.lights[0].position(), [0.5, 1.5, -2.0]);
        assert_eq!(lights.lights[0].intensity(), 11.0);
        assert_eq!(lights.lights[1].kind, 7);
        assert_eq!(lights.occluder_count, 1);
        assert_eq!(lights.occluder_words, [1, 9]);
    }

    #[test]
    fn occluder_records_are_fourteen_words_by_kind() {
        let mut words = vec![0u32; 3 * OCCLUDER_RECORD_WORDS];
        words[1] = 1f32.to_bits();
        words[7] = 0.25f32.to_bits();
        words[13] = 2f32.to_bits();
        words[14] = 1;
        words[14 + 10] = 3f32.to_bits();
        words[28] = 5;
        let lights = ObjectLights {
            version: 4,
            lights: Vec::new(),
            occluder_count: 3,
            occluder_words: words,
        };
        let occluders = lights.occluders();
        assert_eq!(
            occluders[0],
            Occluder::Disc {
                center: [1.0, 0.0, 0.0],
                normal: [0.0; 3],
                radius_squared: 0.25,
                thickness: 2.0,
            }
        );
        assert!(matches!(
            occluders[1],
            Occluder::Rect {
                v: [3.0, 0.0, 0.0],
                ..
            }
        ));
        assert_eq!(occluders[2], Occluder::Skipped(5));
    }

    #[test]
    fn version_two_has_no_occluder_words_and_version_one_is_refused() {
        let data = chunk(2, 0x0005_0100, &[], &[]);
        assert!(parse_chunk(&data).unwrap().occluder_words.is_empty());
        assert!(parse_chunk(&chunk(1, 0, &[], &[])).is_err());
        assert!(parse_chunk(&chunk(4, 0x0000_0001, &[], &[])).is_err());
    }
}
