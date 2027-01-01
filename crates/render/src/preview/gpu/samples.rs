//! Several samples per pixel for the scene pass. All else keeps one.
use std::ops::Deref;

use wgpu::*;

use super::{COLOR, DEPTH};

/// A device whose color pipelines draw into targets of `samples` per pixel.
pub(super) struct SampledDevice<'a> {
    device: &'a Device,
    samples: u32,
}

impl<'a> SampledDevice<'a> {
    pub fn new(device: &'a Device, samples: u32) -> Self {
        Self { device, samples }
    }

    pub fn single(device: &'a Device) -> Self {
        Self::new(device, 1)
    }

    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// Takes the place of the method of [`Device`]. Depth maps keep one sample.
    pub fn create_render_pipeline(
        &self,
        pipeline: &RenderPipelineDescriptor<'_>,
    ) -> RenderPipeline {
        let colors =
            (pipeline.fragment.as_ref()).is_some_and(|program| !program.targets.is_empty());
        self.device
            .create_render_pipeline(&RenderPipelineDescriptor {
                multisample: MultisampleState {
                    count: if colors { self.samples } else { 1 },
                    ..pipeline.multisample
                },
                ..pipeline.clone()
            })
    }
}

impl Deref for SampledDevice<'_> {
    type Target = Device;

    fn deref(&self) -> &Device {
        self.device
    }
}

/// The color and depth that a scene with several samples is drawn into.
pub(super) struct SampledTarget {
    pub color: TextureView,
    pub depth: TextureView,
    pub size: [u32; 2],
}

impl SampledTarget {
    pub fn new(device: &Device, size: [u32; 2], samples: u32) -> Self {
        let [color, depth] = [COLOR, DEPTH].map(|format| {
            let texture = device.create_texture(&TextureDescriptor {
                label: Some("Smoothed scene"),
                size: Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        });
        Self { color, depth, size }
    }
}

/// The step of edge smoothing in effect: `wanted` samples per pixel, or the next
/// lower step that the adapter supports. The device needs the adapter's
/// `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES` for steps other than four.
pub fn supported_samples(adapter: &Adapter, wanted: u32) -> u32 {
    let other_steps =
        (adapter.features()).contains(Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let [color, depth] =
        [COLOR, DEPTH].map(|format| adapter.get_texture_format_features(format).flags);
    step_in_effect(wanted, |samples| {
        (samples == 4 || other_steps)
            && color.contains(TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
            && color.sample_count_supported(samples)
            && depth.sample_count_supported(samples)
    })
}

fn step_in_effect(wanted: u32, supported: impl Fn(u32) -> bool) -> u32 {
    let steps = [8, 4, 2].into_iter();
    steps
        .filter(|&samples| samples <= wanted)
        .find(|&samples| supported(samples))
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsupported_step_takes_the_next_lower_one() {
        for (supported, steps) in [
            (&[2, 4, 8][..], [1, 2, 4, 8]),
            (&[2, 4], [1, 2, 4, 4]),
            (&[2], [1, 2, 2, 2]),
            (&[4], [1, 1, 4, 4]),
            (&[], [1; 4]),
        ] {
            let taken = [0, 2, 4, 8].map(|n| step_in_effect(n, |n| supported.contains(&n)));
            assert_eq!(taken, steps, "{supported:?}");
        }
    }
}
