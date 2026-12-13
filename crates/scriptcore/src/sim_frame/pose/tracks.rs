//! Per-leaf animation inputs for IK. Nothing in this module crosses the C ABI.

use anyhow::{ensure, Result};
use oh_anim::{ik, Transform};

use super::SimSampleV1;

#[cfg(test)]
mod tests;

/// One CLIP sample in the caller's order, before the crossfade, mask and BOND.
/// Unkeyed channels retain their values from lower priorities.
#[derive(Debug)]
pub struct SampledTrack {
    pub priority: u32,
    pub local: Vec<Transform>,
    pub weight: f32,
    pub mask: Option<Vec<f32>>,
    // Only the first sample in a priority group owns its two joint arrays.
    layer: Option<Coverage>,
}

#[derive(Debug)]
struct Coverage {
    mask: Vec<f32>,
    remaining: Option<Vec<f32>>,
}

impl SampledTrack {
    pub(super) fn new(sample: &SimSampleV1, local: Vec<Transform>, mask: Option<Vec<f32>>) -> Self {
        Self {
            priority: sample.priority,
            local,
            weight: sample.weight,
            mask,
            layer: None,
        }
    }

    pub(super) fn set_coverage(&mut self, mut coverage: Vec<f32>) {
        for value in &mut coverage {
            *value = value.min(1.);
        }
        self.layer = Some(Coverage {
            mask: coverage,
            remaining: None,
        });
    }
}

/// Each lower priority receives the per-joint remainder after higher layers,
/// including layers whose CLIPs have no resolved IK targets.
pub(super) fn distribute(tracks: &mut [SampledTrack]) {
    let mut higher: Option<&Coverage> = None;
    for layer in tracks
        .iter_mut()
        .rev()
        .filter_map(|track| track.layer.as_mut())
    {
        layer.remaining = higher.map(|previous| {
            previous
                .mask
                .iter()
                .enumerate()
                .map(|(joint, &weight)| {
                    let available = previous.remaining.as_ref().map_or(1., |mask| mask[joint]);
                    available - available * weight
                })
                .collect()
        });
        higher = Some(layer);
    }
}

/// Borrow the sampled leaves and their resolved bindings as IK layers. Keep
/// one binding list per sample, including empty lists. Layer order is reversed
/// for the solver while the original order of each crossfade is preserved.
pub fn with_ik_layers<T>(
    tracks: &[SampledTrack],
    bindings: &[Vec<ik::Binding>],
    apply: impl FnOnce(&[ik::Layer<'_>]) -> Result<T>,
) -> Result<T> {
    ensure!(
        tracks.len() == bindings.len(),
        "IK bindings and samples have different lengths"
    );
    let leaves: Vec<_> = tracks
        .iter()
        .zip(bindings)
        .map(|(sample, bindings)| ik::Track {
            local: &sample.local,
            weight: sample.weight,
            mask: sample.mask.as_deref(),
            bindings,
        })
        .collect();
    let mut end = tracks.len();
    let mut layers = Vec::new();
    for (start, track) in tracks.iter().enumerate().rev() {
        if let Some(layer) = &track.layer {
            layers.push(ik::Layer {
                tracks: &leaves[start..end],
                weight: 1.,
                remaining: layer.remaining.as_deref(),
                mask: Some(&layer.mask),
            });
            end = start;
        }
    }
    ensure!(end == 0, "incomplete IK priority group");
    apply(&layers)
}
