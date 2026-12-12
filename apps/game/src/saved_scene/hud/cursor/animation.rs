//! Only installed resource data is read. The executable is never loaded as code.

use super::{egui, TextureHandle};
use anyhow::{ensure, Context, Result};
use oh_formats::animated_cursor;
use std::{path::PathBuf, time::Duration};

pub(super) struct Animation {
    delay: u32,
    frames: Vec<(TextureHandle, [i32; 2])>,
}

fn index(elapsed: Duration, delay: u32, frames: usize) -> usize {
    let steps = elapsed.as_nanos() * 60 / (u128::from(delay) * 1_000_000_000);
    (steps % frames as u128) as usize
}

impl Animation {
    pub(super) fn installed(ctx: &egui::Context, id: u16) -> Result<Self> {
        let path = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing game installation")?,
        )
        .join("Game/Bin/TS3W.exe");
        ensure!(
            std::fs::metadata(&path)?.len() <= 128 * 1024 * 1024,
            "unexpected cursor container size"
        );
        let file = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let data =
            animated_cursor::resource(&file, id).context("missing animated cursor resource")?;
        let animation = animated_cursor::parse(data).context("unsupported cursor animation")?;
        let frames = animation
            .frames
            .into_iter()
            .enumerate()
            .map(|(step, frame)| {
                let image = egui::ColorImage::from_rgba_unmultiplied(frame.size, &frame.rgba);
                let texture = ctx.load_texture(
                    format!("cursor-{id}-{step}"),
                    image,
                    egui::TextureOptions::NEAREST,
                );
                (texture, frame.hotspot)
            })
            .collect();
        Ok(Self {
            delay: animation.delay,
            frames,
        })
    }

    pub(super) fn frame(&self, elapsed: Duration) -> (&TextureHandle, [i32; 2]) {
        let (frame, hotspot) = &self.frames[index(elapsed, self.delay, self.frames.len())];
        (frame, *hotspot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jiffy_timing_rounds_down_and_wraps_on_the_first_frame() {
        assert_eq!(index(Duration::from_millis(49), 3, 7), 0);
        assert_eq!(index(Duration::from_millis(50), 3, 7), 1);
        assert_eq!(index(Duration::from_millis(349), 3, 7), 6);
        assert_eq!(index(Duration::from_millis(350), 3, 7), 0);
        assert_eq!(index(Duration::from_millis(84), 5, 8), 1);
    }
}
