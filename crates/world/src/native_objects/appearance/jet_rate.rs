//! Dynamic particle-jet rates on a model, independent of Swarm emitters.

use super::{ModelDrawState, NativeObjects, JET_RATE};

/// A material transition. The original rates must survive alongside the clock:
/// converting a rate into a timeline stretch is deliberately many-to-one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JetRate {
    source: f32,
    target: f32,
    duration: f32,
    start: f32,
}

fn stretch(rate: f32) -> f32 {
    if rate < 0.001 {
        return 51.;
    }
    let scale = 1. / (rate * 0.98 + 0.02);
    // A NaN target stays unordered until the next replacement.
    if scale < 1. {
        1.
    } else {
        scale
    }
}

impl JetRate {
    fn replace(previous: Option<Self>, target: f32, duration: f32, start: f32) -> Self {
        let source = previous
            .map(|rate| rate.sample(start))
            .filter(|&value| value >= 0.)
            .unwrap_or(1.);
        Self {
            source,
            target,
            duration,
            start,
        }
    }

    /// Read the current logical rate when replacing this property. This samples
    /// the continuous transition, before the shader quantizes each jet's births.
    fn sample(self, now: f32) -> f32 {
        if self.start > now {
            return self.source;
        }
        let [from, _, to, end] = self.control();
        if now >= end {
            return self.target;
        }
        if self.duration > 0.001 && (from - to).abs() > 0.0001 {
            let t = ((now - self.start) / self.duration).clamp(0., 1.);
            let scale = from + (to - from) * t;
            return ((50. / scale - 1.) * (1. / 49.)).clamp(0., 1.);
        }
        self.target
    }

    /// The two (stretch, shader time) pairs bound to DynamicParticleJetRateControl.
    pub fn control(self) -> [f32; 4] {
        [
            stretch(self.source),
            self.start,
            stretch(self.target),
            self.start + self.duration,
        ]
    }
}

impl ModelDrawState {
    /// Current jet property, or the unmodified material when absent.
    pub fn jet_rate(&self) -> Option<JetRate> {
        let &[source, target, duration, start] = self.visual_overrides.get(&JET_RATE)?.as_slice()
        else {
            return None;
        };
        Some(JetRate {
            source,
            target,
            duration,
            start,
        })
    }
}

impl NativeObjects {
    /// Install or replace a rate at the renderer's current shader time.
    pub fn set_jet_rate(&mut self, owner: u64, target: f32, duration: f32, now: f32) -> bool {
        let previous = self
            .model_draw_state(owner)
            .and_then(ModelDrawState::jet_rate);
        let rate = JetRate::replace(previous, target, duration, now);
        self.set_visual_fixup(
            owner,
            JET_RATE,
            vec![rate.source, target, duration, now],
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jet_rate_replaces_an_in_flight_transition_in_stretch_space() {
        let stop = JetRate::replace(None, 0., 4., 10.);
        assert_eq!(stop.control(), [1., 10., 51., 14.]);
        assert_eq!(stop.sample(9.), 1.);
        assert_eq!(stop.sample(14.), 0.);
        let resume = JetRate::replace(Some(stop), 1., 3., 12.);
        let [from, start, to, end] = resume.control();
        assert!((from - 26.).abs() < 1e-5);
        assert_eq!([start, to, end], [12., 1., 15.]);
        assert_eq!(JetRate::replace(Some(stop), 1., 3., 16.).control()[0], 51.);
        assert_eq!(JetRate::replace(Some(stop), 1., 3., 0.).control()[0], 1.);
    }

    #[test]
    fn jet_rate_preserves_raw_targets_and_exact_thresholds() {
        assert_eq!(stretch(0.00099), 51.);
        assert!(stretch(0.001) < 50.);
        assert_eq!(stretch(f32::INFINITY), 1.);
        assert_eq!(stretch(f32::NEG_INFINITY), 51.);
        assert!(stretch(f32::NAN).is_nan());
        for target in [-1., f32::NAN] {
            let a = JetRate::replace(None, target, 1., 0.);
            assert_eq!(JetRate::replace(Some(a), 0., 1., 2.).source, 1.);
        }
        for duration in [-1., 0., 0.001, f32::NAN] {
            let immediate = JetRate::replace(None, 0.25, duration, 0.);
            assert_eq!(immediate.sample(0.), 0.25);
        }
        assert_eq!(JetRate::replace(None, 2., 1., 0.).sample(0.5), 2.);
        assert_eq!(JetRate::replace(None, 0.99999, 1., 0.).sample(0.5), 0.99999);
    }
}
