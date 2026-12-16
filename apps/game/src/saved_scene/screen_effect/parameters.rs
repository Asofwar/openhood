//! Read the installed screen techniques' scalar parameters. Program data is
//! never submitted to the GPU. The renderer implements the effect in WGSL.
use anyhow::{ensure, Context, Result};
use std::path::Path;

fn word(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn shader<'a>(data: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    if data.get(..4)? != b"SPKG"
        || word(data, 4)? != 2
        || data.get(8..12)? != b"SHDB"
        || data.get(16..20)? != b"LINK"
    {
        return None;
    }
    let effects = data.get(16 + word(data, 12)? as usize..)?;
    let label = effects.windows(name.len()).rposition(|w| w == name)?;
    let entry = label.checked_sub(12)?;
    if word(effects, entry + 8)? as usize != name.len() {
        return None;
    }
    let key = word(effects, entry)?;
    let mut marker = [0u8; 8];
    marker[..4].copy_from_slice(b"TECH");
    marker[4..].copy_from_slice(&key.to_le_bytes());
    let start = effects[..entry].windows(8).rposition(|w| w == marker)?;
    let technique = &effects[start..];
    if word(technique, 8)? != 1 || technique.get(12..16)? != b"PASS" {
        return None;
    }
    let index = word(technique, 28)?;
    if index == 0 || index > word(data, 20)? {
        return None;
    }
    let mut records = data.get(24..)?;
    for _ in 1..index {
        records = records.get(7 + word(records, 3)? as usize..)?;
    }
    let size = word(records, 11)? as usize;
    if records.get(7..11)? != b"PSHD" || size + 8 != word(records, 3)? as usize {
        return None;
    }
    records.get(15..15 + size)
}

// PS 2.0 declares float registers before the texture inputs.
fn registers(data: &[u8]) -> Option<[Option<[f32; 4]>; 9]> {
    if word(data, 0)? != 0xffff_0200 {
        return None;
    }
    let mut table = [None; 9];
    let mut bytes = &data[4..];
    while word(bytes, 0)? == 0x0500_0051 {
        let dest = word(bytes, 4)?;
        if dest & !0x7ff != 0xa00f_0000 {
            return None;
        }
        let slot = table.get_mut((dest & 0x7ff) as usize)?;
        let mut vector = [0.; 4];
        for (index, value) in vector.iter_mut().enumerate() {
            *value = f32::from_bits(word(bytes, 8 + 4 * index)?);
            if !value.is_finite() {
                return None;
            }
        }
        *slot = Some(vector);
        bytes = bytes.get(24..)?;
    }
    Some(table)
}

pub(super) struct Curve {
    rotation: [f32; 2],
    spike: f32,
    radius: f32,
    breathe: Option<[f32; 3]>,
    pulse: Option<[f32; 5]>,
}

impl Curve {
    fn read(data: &[u8], level: u32) -> Option<Self> {
        let name = format!("CurseLevel{level}");
        let c = registers(shader(data, name.as_bytes())?)?;
        match level {
            1 => Some(Self {
                rotation: [c[1]?[0], c[1]?[1]],
                spike: c[2]?[1],
                radius: c[2]?[2],
                breathe: None,
                pulse: None,
            }),
            2 | 3 => {
                let motion = c[if level == 2 { 1 } else { 2 }]?;
                let edge = c[4]?;
                let gain = c[5]?;
                let pulse = if level == 3 {
                    let gate = c[6]?;
                    Some([gain[1], gain[2], gain[3], gate[0], gate[1]])
                } else {
                    None
                };
                Some(Self {
                    rotation: [edge[0], edge[1]],
                    spike: edge[2],
                    radius: gain[0],
                    breathe: Some([motion[1], motion[2], edge[3]]),
                    pulse,
                })
            }
            _ => None,
        }
    }

    pub(super) fn at(&self, time: f32) -> [u8; 32] {
        let [speed, offset] = self.rotation;
        let angle = std::f32::consts::TAU * ((time * speed + offset).fract() - 0.5);
        let (sine, cosine) = angle.sin_cos();
        let breathe = self.breathe.map_or(0., |[speed, width, base]| {
            width * ((std::f32::consts::TAU * time * speed).sin() + base)
        });
        let face = self
            .pulse
            .map_or(0., |[speed, scale, bias, threshold, gain]| {
                (((time * speed).fract() * scale + bias).abs() + threshold)
                    .mul_add(gain, 0.)
                    .clamp(0., 1.)
            });
        let mut bytes = [0u8; 32];
        for (chunk, value) in bytes.chunks_exact_mut(4).zip([
            cosine,
            sine,
            self.spike,
            self.radius,
            breathe,
            face,
            0.,
            0.,
        ]) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }
}

pub(super) fn load(game: &Path) -> Result<[Curve; 3]> {
    let file = std::fs::File::open(game.join("Game/Bin/Shaders_Win32.precomp"))?;
    ensure!(
        file.metadata()?.len() <= 256 * 1024 * 1024,
        "oversized shader index"
    );
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, 256 * 1024 * 1024),
        &mut bytes,
    )?;
    let get = |level| {
        Curve::read(&bytes, level).with_context(|| format!("read installed screen effect {level}"))
    };
    Ok([get(1)?, get(2)?, get(3)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_declared_constants_only_and_rejects_truncation() {
        let row = [
            0xffff_0200u32,
            0x0500_0051,
            0xa00f_0002,
            1f32.to_bits(),
            0,
            0,
            0,
            0xffff,
        ];
        let words: Vec<u8> = row.into_iter().flat_map(u32::to_le_bytes).collect();
        let table = registers(&words).unwrap();
        assert_eq!(table[2], Some([1., 0., 0., 0.]));
        assert!(table[1].is_none());
        assert!(registers(&words[..22]).is_none());
    }
}
