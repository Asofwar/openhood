//! Resolve the two portrait color operations from the installed shader
//! package. Keep only their small color matrices on the scene worker.
use anyhow::{ensure, Context, Result};
use oh_formats::shader_constants::Library;
use std::{fs::File, io::BufReader, path::Path};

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
            let data = File::open(game.join("Game").join("Bin").join("Shaders_Win32.precomp"))
                .context("open installed portrait shader table")?;
            self.0 = Some(matrices(data).context("find installed portrait matrices")?);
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

fn matrices(file: File) -> Option<[Matrix; 2]> {
    let mut library = Library::open(BufReader::with_capacity(64 * 1024, file))?;
    let mut fields = |name: &str| {
        let pass = library.find("CreateThumbnail", None, Some(name))?;
        let mut params = [None; 5];
        for (register, value) in library.pixel(pass)? {
            if let Some(slot) = params.get_mut(register as usize) {
                *slot = Some(value);
            }
        }
        Some(params)
    };
    let grey = fields("CreateThumbnailR2Grey")?[1]?;
    let sepia = fields("CreateThumbnailR2Sepia")?;
    let [g0, r0, b0, g1] = sepia[2]?;
    let [r1, b1, g2, r2] = sepia[3]?;
    let b2 = sepia[4]?[0];
    Some([
        [[grey[0], grey[1], grey[2]]; 3],
        [[r0, g0, b0], [r1, g1, b1], [r2, g2, b2]],
    ])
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
