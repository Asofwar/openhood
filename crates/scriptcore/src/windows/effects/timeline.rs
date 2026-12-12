//! The UI clock is monotonic wall time, independent of the game's calendar.

use super::EffectFields;

#[derive(Debug)]
pub(super) struct Timeline {
    /// Progress extends below zero and above one during the two holds.
    low: f32,
    high: f32,
    total: f32,
    progress: f32,
    goal: f32,
    start: f32,
    repeating: bool,
    pub(super) value: f32,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            low: 0.0,
            high: 1.0,
            total: 0.0,
            progress: 0.0,
            goal: 0.0,
            start: 0.0,
            repeating: false,
            value: 0.0,
        }
    }
}

impl Timeline {
    fn configure(&mut self, fields: &EffectFields) {
        let transition_end = fields.duration + fields.delay;
        let mut total = transition_end + fields.end_delay;
        if fields.duration > total {
            total += transition_end;
        }
        if fields.duration == 0.0 {
            self.total = 0.0;
            return;
        }
        let rate = fields.duration.recip();
        let low = -fields.delay * rate;
        let high = 1.0 + (total - transition_end) * rate;
        if self.low != low || self.high != high {
            let fraction = if self.high == self.low {
                0.0
            } else {
                (self.progress - self.low) / (self.high - self.low)
            };
            self.progress = low + (high - low) * fraction;
            self.low = low;
            self.high = high;
        }
        self.total = total;
    }

    pub(super) fn attach(&mut self, fields: &EffectFields, end: bool) -> bool {
        self.configure(fields);
        self.goal = if end { self.high } else { self.low };
        self.progress = self.goal;
        // During either hold the procedure receives no initial sample.
        if !(0.0..=1.0).contains(&self.progress) {
            return false;
        }
        self.value = self.progress;
        true
    }

    pub(super) fn reset(&mut self, end: bool) {
        self.goal = if end { self.high } else { self.low };
        self.progress = self.goal;
        self.value = f32::from(u8::from(end));
    }

    pub(super) fn trigger(&mut self, fields: &EffectFields, end: bool) -> bool {
        self.configure(fields);
        self.start = self.progress.clamp(0.0, 1.0);
        self.repeating = fields.repeat && end;
        if !fields.repeat || end {
            self.goal = if end { self.high } else { self.low };
        }
        self.goal != self.progress || self.repeating
    }

    /// Returns a changed sample (if any) and whether to retire the timer.
    pub(super) fn advance(
        &mut self,
        fields: &mut EffectFields,
        seconds: f32,
    ) -> (Option<f32>, bool) {
        let old = self.progress;
        self.progress = if seconds > self.total || fields.duration == 0.0 {
            self.goal
        } else if self.goal > old {
            self.goal.min(old + seconds / fields.duration)
        } else {
            self.goal.max(old - seconds / fields.duration)
        };
        let reached = (self.progress - self.goal).abs() < 0.001;
        if reached {
            self.progress = self.goal;
        }
        let sample = if (0.0..=1.0).contains(&self.progress) {
            Some(self.interpolate(fields))
        } else if old < 1.0 && self.progress >= 1.0 {
            Some(1.0)
        } else if old > 0.0 && self.progress <= 0.0 {
            Some(0.0)
        } else {
            None
        };
        if let Some(value) = sample {
            self.value = value;
        }
        if reached && fields.repeat && (self.repeating || self.goal == self.high) {
            match fields.repeat_mode {
                0 => {
                    self.goal = if self.goal == self.high {
                        self.low
                    } else {
                        self.high
                    }
                }
                1 => self.progress = self.low,
                _ => {}
            }
            return (sample, false);
        }
        (sample, reached)
    }

    fn interpolate(&self, fields: &mut EffectFields) -> f32 {
        let t = self.progress;
        if t <= 0.0 || t >= 1.0 {
            return t;
        }
        match fields.interpolation {
            0 => t,
            1 => ease(t, fields.ease_in, fields.ease_out),
            2 => {
                if fields.ease_out == 0.0 {
                    fields.ease_out = 0.08;
                }
                fields.damping = fields.damping.min(10.0);
                let span = if self.goal >= 1.0 { 1.0 } else { 0.0 } - self.start;
                let wave = oscillation((t - self.start) / span, fields.damping, fields.ease_out);
                if span > 0.0 {
                    span - wave * span
                } else {
                    -wave * span
                }
            }
            _ => 0.0,
        }
    }
}

fn ease(t: f32, acceleration: f32, braking: f32) -> f32 {
    if acceleration + braking == 0.0 {
        return t;
    }
    let scale = (2.0 - acceleration - braking).recip();
    if t < acceleration {
        scale * t * t / acceleration
    } else if t < 1.0 - braking {
        scale * (2.0 * t - acceleration)
    } else {
        1.0 - scale * (1.0 - t) * (1.0 - t) / braking
    }
}

/// Initial quarter wave, then alternating half waves. Both the remaining
/// duration and the amplitude shrink by the same ratio per half wave.
fn oscillation(t: f32, damping: f32, cutoff: f32) -> f32 {
    let decay = damping * 0.1;
    let retention = (10.0 - damping) * 0.1;
    let mut end = (1.0 + 2.0 * (retention / decay)).recip();
    if t <= end {
        return (std::f32::consts::TAU * (t / (4.0 * end))).cos();
    }
    let mut amplitude = 1.0;
    loop {
        let begin = end;
        end += (1.0 - end) * decay;
        amplitude *= -retention;
        // No progress for degenerate damping or exhausted float precision.
        if end <= begin {
            return 0.0;
        }
        let phase = (t - begin) / (end - begin);
        if amplitude.abs() < cutoff && phase > 0.5 {
            return if phase > 1.0 {
                0.0
            } else {
                amplitude * 0.5 * (1.0 + (std::f32::consts::TAU * (phase - 0.5)).cos())
            };
        }
        if t <= end {
            return amplitude * (std::f32::consts::PI * phase).sin();
        }
    }
}
