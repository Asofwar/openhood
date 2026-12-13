//! In-memory CAS builder output with XML presets and atlas recipe keys.

use super::{Error, Tgi, EVERYDAY_OUTFIT};

/// One selected CASP with its UTF-16 preset and primary/specular keys per atlas.
pub struct BuilderPart {
    pub key: Tgi,
    pub category: u32,
    pub preset: Vec<u16>,
    pub materials: [[Tgi; 2]; 5],
}

/// Selected builder slots, already filtered by the uniform mask.
pub struct BuilderOutfit<'a> {
    pub uniform_components: u64,
    pub age_gender_species: u32,
    pub skin_tone: Tgi,
    pub skin_tone_index: f32,
    pub morph_weights: [f32; 4],
    pub secondary_normal_map_weights: [f32; 2],
    pub hair_colors: [u32; 3],
    pub num_curls: f32,
    pub curl_pixel_radius: f32,
    pub fur_map: Tgi,
    pub parts: &'a [BuilderPart],
    pub face_blends: &'a [(Tgi, f32)],
}

impl BuilderOutfit<'_> {
    /// Encode a standalone version-21 SIMO, including its local IGT directory.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let parts =
            u8::try_from(self.parts.len()).map_err(|_| Error::Invalid("SIMO part count"))?;
        let mut data = 21u32.to_le_bytes().to_vec();
        data.extend(0u32.to_le_bytes());
        data.extend(u32::from(parts).to_le_bytes());
        for part in self.parts {
            let preset = &part.preset;
            let count =
                u32::try_from(preset.len()).map_err(|_| Error::Invalid("SIMO XML length"))?;
            data.push(0);
            data.extend(count.to_le_bytes());
            data.extend(preset.iter().flat_map(|unit| unit.to_le_bytes()));
        }
        data.extend(self.uniform_components.to_le_bytes());
        for weight in self.morph_weights {
            float(&mut data, weight)?;
        }
        for mask in [0x7f, 0x3000, 0xcf00] {
            data.extend((self.age_gender_species & mask).to_le_bytes());
        }
        data.extend(EVERYDAY_OUTFIT.to_le_bytes());
        let mut keys = Vec::new();
        index(&mut data, &mut keys, self.skin_tone);
        float(&mut data, self.skin_tone_index)?;
        for weight in self.secondary_normal_map_weights {
            float(&mut data, weight)?;
        }
        data.extend(
            self.hair_colors
                .iter()
                .flat_map(|color| color.to_le_bytes()),
        );
        float(&mut data, self.num_curls)?;
        float(&mut data, self.curl_pixel_radius)?;
        data.extend(self.fur_map.type_id.to_le_bytes());
        data.extend(self.fur_map.group.to_le_bytes());
        data.extend(self.fur_map.instance.to_le_bytes());
        data.push(parts);
        for part in self.parts {
            index(&mut data, &mut keys, part.key);
            data.extend(part.category.to_le_bytes());
            data.push(part.materials.len() as u8);
            // A null key also has a directory slot.
            for &key in part.materials.iter().flatten() {
                index(&mut data, &mut keys, key);
            }
        }
        data.push(0);
        let count_at = data.len();
        data.push(0);
        for &(key, weight) in self.face_blends {
            if weight == 0.0 {
                continue;
            }
            data[count_at] = data[count_at]
                .checked_add(1)
                .ok_or(Error::Invalid("SIMO blend count"))?;
            index(&mut data, &mut keys, key);
            float(&mut data, weight)?;
        }
        let offset = u32::try_from(data.len() - 8).map_err(|_| Error::Invalid("SIMO body size"))?;
        data[4..8].copy_from_slice(&offset.to_le_bytes());
        data.extend((keys.len() as u16).to_le_bytes());
        for key in keys {
            data.extend(key.instance.to_le_bytes());
            data.extend(key.group.to_le_bytes());
            data.extend(key.type_id.to_le_bytes());
        }
        Ok(data)
    }
}

fn float(data: &mut Vec<u8>, value: f32) -> Result<(), Error> {
    if !value.is_finite() {
        return Err(Error::Invalid("SIMO nonfinite parameter"));
    }
    data.extend(value.to_le_bytes());
    Ok(())
}

// At most 255 * (one part + ten materials), 255 blends and one skin tone.
fn index(data: &mut Vec<u8>, keys: &mut Vec<Tgi>, key: Tgi) {
    let slot = keys
        .iter()
        .position(|&item| item == key)
        .unwrap_or_else(|| {
            keys.push(key);
            keys.len() - 1
        });
    data.extend((slot as u16).to_le_bytes());
}
