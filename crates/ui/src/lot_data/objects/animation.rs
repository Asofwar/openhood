use std::time::Duration;

use anyhow::{ensure, Context, Result};
use oh_formats::animated_texture;
use oh_render::preview::PreparedTexture;

use crate::viewer_data::{decode_image, TextureOptions};

pub(in crate::lot_data) struct TextureSequence {
    rate_hz: f64,
    frames: Vec<PreparedTexture>,
}

impl TextureSequence {
    /// Decodes each frame with its own DDS dimensions and storage format.
    pub(super) fn decode(bytes: &[u8], options: TextureOptions, budget: usize) -> Result<Self> {
        let animation = animated_texture::parse(bytes)?;
        let mut frames = Vec::new();
        let mut remaining = budget;
        for (index, frame) in animation.frames().iter().enumerate() {
            let image = decode_image(frame, options)
                .with_context(|| format!("decode ANIM frame {index}"))?;
            ensure!(
                image.data.len() <= remaining,
                "resident ANIM budget exceeded"
            );
            remaining -= image.data.len();
            frames.push(image);
        }
        Ok(Self {
            rate_hz: animation.frame_rate_hz(),
            frames,
        })
    }

    /// Selects the looping frame for elapsed time since the material was bound.
    pub(super) fn frame_index(&self, elapsed: Duration) -> usize {
        let frame = (elapsed.as_secs_f64() * self.rate_hz).floor();
        frame.rem_euclid(self.frames.len() as f64) as usize
    }

    pub(super) fn time_until_next_frame(&self, elapsed: Duration) -> Option<Duration> {
        (self.frames.len() > 1).then(|| {
            let elapsed_frames = elapsed.as_secs_f64() * self.rate_hz;
            Duration::from_secs_f64((1. - elapsed_frames.fract()) / self.rate_hz)
                .max(Duration::from_millis(1))
        })
    }

    pub(super) fn frames(&self) -> &[PreparedTexture] {
        &self.frames
    }

    pub(super) fn resident_bytes(&self) -> usize {
        self.frames.iter().map(|frame| frame.data.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use oh_render::preview::PixelLayout;

    use super::*;

    fn dds(width: u32, height: u32, pixel_format: [u32; 7], payload: Vec<u8>) -> Vec<u8> {
        let mut bytes = vec![0; 128];
        bytes[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [(4, 124), (12, height), (16, width), (76, 32)]
            .into_iter()
            .chain((80..108).step_by(4).zip(pixel_format))
        {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes.extend(payload);
        bytes
    }

    fn sequence() -> TextureSequence {
        let rgba = dds(
            1,
            1,
            [0x41, 0, 32, 0xff, 0xff00, 0xff0000, 0xff000000],
            vec![10, 20, 30, 255],
        );
        let bc3 = dds(
            4,
            4,
            [4, u32::from_le_bytes(*b"DXT5"), 0, 0, 0, 0, 0],
            vec![0; 16],
        );
        let mut data = Vec::new();
        let length = (24 + rgba.len() + bc3.len()) as u32;
        for word in [3u32, 1, 0, 0, 1, 42, 0, 0x63a3_3ea7, 0, 44, length] {
            data.extend(word.to_le_bytes());
        }
        data.extend(b"ANIM");
        for word in [1, 2f32.to_bits(), 2, 4, rgba.len() as u32] {
            data.extend(word.to_le_bytes());
        }
        data.extend(rgba);
        data.extend(bc3);
        TextureSequence::decode(
            &data,
            TextureOptions {
                bc: true,
                max_dimension: 16,
            },
            20,
        )
        .unwrap()
    }

    #[test]
    fn decodes_frames_independently_and_accounts_for_the_whole_sequence() {
        let sequence = sequence();
        let [first, second] = sequence.frames() else {
            panic!("expected both ANIM frames");
        };
        assert_eq!(first.size, [1, 1]);
        assert_eq!(first.data, [10, 20, 30, 255]);
        assert_eq!(first.layout, PixelLayout::Rgba8);
        assert_eq!(second.size, [4, 4]);
        assert_eq!(second.layout, PixelLayout::Bc3);
        assert_eq!(sequence.resident_bytes(), 20);
    }

    #[test]
    fn starts_at_the_first_frame_and_wraps_on_the_source_timing() {
        let sequence = sequence();
        for (ms, index) in [(0, 0), (499, 0), (500, 1), (999, 1), (1000, 0), (12500, 1)] {
            assert_eq!(sequence.frame_index(Duration::from_millis(ms)), index);
        }
        assert!(sequence.frame_index(Duration::MAX) < sequence.frames().len());
        assert_eq!(
            sequence.time_until_next_frame(Duration::from_millis(499)),
            Some(Duration::from_millis(1))
        );
    }

    #[test]
    fn lot_batches_keep_the_selected_source_frame() -> Result<()> {
        use std::time::Instant;

        use oh_assets::{AssetServer, LoadedAsset};
        use oh_dbpf::Tgi;
        use oh_formats::types;
        use oh_render::preview::CameraView;
        use oh_vfs::Vfs;

        use super::super::{LotObjects, ObjectImage, ObjectModel};
        use crate::lot_data::demo;

        let mut lot = demo::courtyard();
        lot.objects.truncate(1);
        let mut server = AssetServer::with_resident_limit(Vfs::new(Vec::new())?, 1, 1024)?;
        let texture = Tgi {
            type_id: types::ANIM,
            group: 0,
            instance: 1,
        };
        server.register(move |_, model| {
            let mut lods = demo::model(model)?.context("missing test model")?;
            for lod in &mut lods {
                for colors in &mut lod.colors {
                    *colors = vec![texture];
                }
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 2.,
                    fade: None,
                },
                1,
            ))
        })?;
        server.register(|_, _| {
            let sequence = sequence();
            let bytes = sequence.resident_bytes();
            Ok(LoadedAsset::new(ObjectImage::Animated(sequence), bytes))
        })?;
        let mut scene = LotObjects::new(&lot, 32.)?;
        let [x, y, z] = lot.objects[0].position;
        let view = CameraView::look_at([x, y + 2., z + 6.], [x, y, z], 1., [0.1, 50.])?;
        let now = Instant::now();
        let first = loop {
            let frame = scene.update_at(&server, &view, None, now);
            if !frame.groups.is_empty() {
                break frame;
            }
            ensure!(
                now.elapsed() < Duration::from_secs(5),
                "test object never loaded"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        let first_key = first.groups[0].colors[0].unwrap();
        let next = scene.update_at(&server, &view, None, now + Duration::from_millis(500));
        let next_key = next.groups[0].colors[0].unwrap();
        let wrapped = scene.update_at(&server, &view, None, now + Duration::from_secs(1));
        assert_eq!(
            [
                first_key.index,
                next_key.index,
                wrapped.groups[0].colors[0].unwrap().index
            ],
            [0, 1, 0]
        );
        assert_eq!(first.planned_image(first_key).1.unwrap().0.size, [1, 1]);
        assert_eq!(next.planned_image(next_key).1.unwrap().0.size, [4, 4]);
        Ok(())
    }
}
