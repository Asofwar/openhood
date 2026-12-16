//! Timed room modifiers. Fog affects the light solve and models, while
//! flashes and black lights are applied to the final floor and wall colors.
use super::{LotLightingJob, Phase};
use crate::{lot_lighting_ambient::FOG_BRIGHTNESS, lot_weather::Room};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub(super) struct Effect {
    last: f64,
    fog: f32,
    pulse: Option<Pulse>,
    black_light: bool,
    pub(super) gain: f32,
    marker: Option<Room>,
}

/// A room flashes on the frame clock. Delay changes affect the next
/// period estimate without resetting a pulse that is already visible.
#[derive(Clone, Debug, Default)]
struct Pulse {
    times: [f64; 10],
    frames: usize,
    since: u32,
    period: u32,
    width: u32,
    strength: f32,
}

impl Pulse {
    fn sample(&mut self, now: f64, delay: f32) -> f32 {
        let count = self.times.len();
        if self.frames != 0 && self.times[(self.frames - 1) % count] == now {
            return self.strength;
        }
        let index = self.frames % count;
        let span = now - self.times[index];
        self.times[index] = now;
        self.frames += 1;
        self.strength = 0.;
        if self.frames <= count || span <= 0. {
            return self.strength;
        }
        let rate = (count as f64 / span) as f32;
        let requested = (delay * rate).round() as u32;
        self.period = ((u64::from(self.period) + u64::from(requested)) >> 1) as u32;
        self.since = self.since.saturating_add(1);
        if self.since > self.period {
            self.since = 0;
            // The flash lasts one twentieth of a second rounded up to a
            // whole frame. At very low frame rates it would span no peak.
            self.width = if rate < 10. {
                0
            } else {
                (rate / 20.).ceil() as u32
            };
        } else if self.since <= self.width {
            let t = self.since as f32 / self.width as f32;
            self.strength = 1. - (2. * t - 1.).abs();
        }
        self.strength
    }
}

impl Effect {
    fn new(now: f64) -> Self {
        Self {
            last: now,
            fog: 0.,
            pulse: None,
            black_light: false,
            gain: 1.,
            marker: None,
        }
    }

    fn advance(&mut self, now: f64, fade_ms: i32) -> bool {
        let current = self.marker.take().unwrap_or_default();
        let elapsed = (now - self.last).max(0.) as f32;
        self.last = now;
        let step = if fade_ms <= 0 {
            1.
        } else {
            elapsed * 1000. / fade_ms as f32
        };
        self.fog = if current.fog != 0 {
            (self.fog + step).min(1.)
        } else {
            (self.fog - step).max(0.)
        };
        let delay = if current.strobe != 0 {
            current.delay.max(0.)
        } else {
            0.
        };
        self.black_light = current.black_light != 0;
        if delay > 0. {
            self.pulse
                .get_or_insert_with(Pulse::default)
                .sample(now, delay);
        } else {
            self.pulse = None;
        }
        self.gain = (1. - self.fog) + self.fog * FOG_BRIGHTNESS;
        current.fog != 0 || self.fog > 0. || delay > 0. || self.black_light
    }
}

impl LotLightingJob {
    /// Current black-light selector and flash strength, independent of
    /// the light-map generation. A flash never restarts the solver.
    pub fn room_shading(&self, room: u32) -> (bool, f32) {
        self.effects.get(&room).map_or((false, 0.), |effect| {
            (
                effect.black_light,
                effect.pulse.as_ref().map_or(0., |p| p.strength),
            )
        })
    }

    /// Reconcile the complete set of live room markers with
    /// the last frame. A removed fog marker still has a fade-out to run.
    pub fn set_room_effects(&mut self, rooms: &[Room], now: f64, fade_ms: i32) {
        if rooms.is_empty() && self.effects.is_empty() {
            return;
        }
        for &marker in rooms {
            self.effects
                .entry(u32::from(marker.id))
                .or_insert_with(|| Effect::new(now))
                .marker = Some(marker);
        }
        let mut changed = BTreeSet::new();
        self.effects.retain(|&id, effect| {
            let gain = effect.gain;
            let keep = effect.advance(now, fade_ms);
            if effect.gain != gain {
                changed.insert(id);
            }
            keep
        });
        if changed.is_empty() {
            return;
        }
        for room in self.levels.iter_mut().flat_map(|level| &mut level.rooms) {
            if !room.sunny && room.phase == Phase::Done && changed.contains(&room.id) {
                room.phase = Phase::Relighting;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_marker_finishes_the_fade() {
        let mut effect = Effect::new(0.);
        let marker = Room {
            id: 7,
            fog: 1,
            ..Default::default()
        };
        effect.marker = Some(marker);
        assert!(effect.advance(0.25, 500));
        assert_eq!(effect.gain, 0.5 + 0.5 * FOG_BRIGHTNESS);
        effect.marker = Some(marker);
        assert!(effect.advance(0.5, 500));
        assert_eq!(effect.gain, FOG_BRIGHTNESS);
        assert!(effect.advance(0.75, 500));
        assert_eq!(effect.gain, 0.5 + 0.5 * FOG_BRIGHTNESS);
        assert!(!effect.advance(1., 500));
        assert_eq!(effect.gain, 1.);
    }

    #[test]
    fn a_black_light_or_strobe_never_dims_the_ordinary_light_map() {
        let mut effect = Effect::new(0.);
        effect.marker = Some(Room {
            id: 7,
            strobe: 1,
            delay: 0.25,
            black_light: 1,
            ..Default::default()
        });
        assert!(effect.advance(0.25, 0));
        assert_eq!(effect.gain, 1.);
        assert!(effect.black_light);
        assert!(effect.pulse.is_some());
        assert!(!effect.advance(0.5, 0));
        assert!(!effect.black_light);
        assert!(effect.pulse.is_none());
    }

    #[test]
    fn strobe_uses_the_frame_rate_and_keeps_the_current_pulse_when_delay_changes() {
        let mut pulse = Pulse::default();
        let mut frame = 0u32;
        while frame < 64 && pulse.width == 0 {
            pulse.sample(f64::from(frame) / 40., 0.25);
            frame += 1;
        }
        assert_eq!(pulse.width, 2);
        let peak = f64::from(frame) / 40.;
        assert_eq!(pulse.sample(peak, 0.5), 1.);
        assert_eq!(pulse.sample(peak, 0.5), 1.);
        assert_eq!(pulse.sample(peak + 1. / 40., 0.5), 0.);
    }
}
