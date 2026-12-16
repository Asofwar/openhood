//! Resolve the two portrait color operations from the installed shader
//! package. Keep only their small color matrices on the scene worker.
use anyhow::{ensure, Context, Result};
use oh_formats::audio_tuning::name_hash;
use std::{fs, path::Path};

type Matrix = [[f32; 3]; 3];

#[derive(Default)]
pub(in crate::saved_scene) struct Filters(Option<[Matrix; 2]>);

impl Filters {
    pub(in crate::saved_scene) fn apply(
        &mut self,
        game: &Path,
        technique: u8,
        rgba: &mut [u8],
    ) -> Result<()> {
        let i = match technique {
            0 => return Ok(()),
            3 => 0,
            4 => 1,
            _ => anyhow::bail!("unknown Sim portrait technique {technique}"),
        };
        if self.0.is_none() {
            let data = fs::read(game.join("Game").join("Bin").join("Shaders_Win32.precomp"))
                .context("open installed portrait shader table")?;
            self.0 = Some(matrices(&data).context("find installed portrait matrices")?);
        }
        let matrix = self.0.as_ref().context("missing portrait filter")?[i];
        ensure!(rgba.len() % 4 == 0, "partial RGBA pixel in portrait");
        for pixel in rgba.chunks_exact_mut(4) {
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(f32::from);
            for (out, [x, y, z]) in pixel.iter_mut().zip(matrix) {
                *out = (r * x + g * y + b * z).round().clamp(0., 255.) as u8;
            }
        }
        Ok(())
    }
}

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..)?.get(..4)?.try_into().ok()?,
    ))
}

fn matrices(data: &[u8]) -> Option<[Matrix; 2]> {
    if data.get(..4)? != b"SPKG"
        || word(data, 4)? != 2
        || data.get(8..12)? != b"SHDB"
        || data.get(16..20)? != b"LINK"
    {
        return None;
    }
    let end = 16usize.checked_add(word(data, 12)? as usize)?;
    if data.get(end..)?.get(..4)? != b"SMDB" {
        return None;
    }
    let mut links = data.get(24..end)?;
    let count = word(data, 20)? as usize;
    if count > links.len() / 15 {
        return None;
    }
    let mut programs = Vec::with_capacity(count);
    for _ in 0..count {
        let size = word(links, 3)? as usize;
        let row = links.get(7..)?.get(..size)?;
        programs.push(row);
        links = links.get(7 + size..)?;
    }
    let mut wanted = [None, None];
    let hashes = ["CreateThumbnailR2Grey", "CreateThumbnailR2Sepia"].map(name_hash);
    for (i, &b) in data.iter().enumerate().skip(end) {
        if b != b'T' || !data[i..].starts_with(b"TECH") {
            continue;
        }
        let record = &data[i..];
        let hash = word(record, 4)?;
        let Some(index) = hashes.iter().position(|h| *h == hash) else {
            continue;
        };
        if word(record, 8)? != 1 || record.get(12..16)? != b"PASS" {
            continue;
        }
        let slot = (word(record, 28)? as usize).checked_sub(1)?;
        wanted[index] = Some(constants(programs.get(slot)?)?);
        if wanted.iter().all(Option::is_some) {
            break;
        }
    }
    let grey = wanted[0]?[1]?;
    let sepia = wanted[1]?;
    let [g0, r0, b0, g1] = sepia[2]?;
    let [r1, b1, g2, r2] = sepia[3]?;
    let b2 = sepia[4]?[0];
    Some([
        [[grey[0], grey[1], grey[2]]; 3],
        [[r0, g0, b0], [r1, g1, b1], [r2, g2, b2]],
    ])
}

/// Extract only the needed float definitions. Skip unrelated instructions
/// and comments using their declared word counts.
fn constants(program: &[u8]) -> Option<[Option<[f32; 4]>; 5]> {
    if program.get(..4)? != b"PSHD" || word(program, 4)? as usize != program.len().checked_sub(8)? {
        return None;
    }
    let mut fields = [None; 5];
    let mut rest = program.get(12..)?;
    loop {
        let header = word(rest, 0)?;
        let code = header & 65535;
        if code == 65535 {
            return Some(fields);
        }
        let count = if code == 65534 {
            header >> 16
        } else {
            (header >> 24) & 15
        } as usize;
        let length = 4 * (count + 1);
        let instruction = rest.get(..length)?;
        if code == 81 && count == 5 {
            let index = (word(instruction, 4)? & 2047) as usize;
            if let Some(slot) = fields.get_mut(index) {
                let mut values = [0.; 4];
                for (i, v) in values.iter_mut().enumerate() {
                    *v = f32::from_bits(word(instruction, 8 + 4 * i)?);
                    if !v.is_finite() {
                        return None;
                    }
                }
                *slot = Some(values)
            }
        }
        rest = rest.get(length..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_does_not_use_modified_channels_or_touch_alpha() {
        let swap = [[0., 0., 1.], [0., 1., 0.], [1., 0., 0.]];
        let mut filters = Filters(Some([swap; 2]));
        let mut pixel = [21, 23, 42, 87];
        filters.apply(Path::new(""), 3, &mut pixel).unwrap();
        assert_eq!(pixel, [42, 23, 21, 87]);
    }
}
