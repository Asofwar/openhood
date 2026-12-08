use std::f32::consts::TAU;

use crate::{Bank, Clip, PcmError, Sound, SAMPLE_RATE};

/// Creates original heel, wood and water cues from deterministic synthesis recipes.
pub fn demo_bank() -> Result<Bank, PcmError> {
    let mut bank = Bank::default();
    for (sound, frames) in [
        (Sound::Step, 7_200),
        (Sound::Bench, 14_400),
        (Sound::Water, 24_000),
    ] {
        let mut noise = Noise {
            state: 0x57a3_c7d1 ^ frames as u32,
            low: 0.,
        };
        let pcm = (0..frames)
            .map(|frame| {
                let t = frame as f32 / SAMPLE_RATE as f32;
                let (low, high) = noise.next();
                let tone = |hz: f32, time: f32| (TAU * hz * time).sin();
                let pulse = |delay: f32, decay: f32| {
                    let elapsed = t - delay;
                    if elapsed >= 0. {
                        (elapsed * 650.).min(1.) * (-elapsed * decay).exp()
                    } else {
                        0.
                    }
                };
                let value = match sound {
                    Sound::Step => {
                        pulse(0., 48.) * (0.56 * tone(86., t) + 0.23 * low + 0.10 * high)
                            + pulse(0.047, 85.) * (0.22 * high + 0.18 * tone(137., t))
                    }
                    Sound::Bench => {
                        pulse(0., 22.) * (0.29 * tone(116., t) + 0.26 * tone(273., t) + 0.22 * low)
                            + pulse(0.06, 20.) * (0.13 * tone(345. + 92. * t, t) + 0.20 * high)
                    }
                    Sound::Water => {
                        let flow = pulse(0., 7.) * (0.23 * high + 0.38 * low);
                        [0.018, 0.067, 0.123, 0.192, 0.263, 0.323]
                            .into_iter()
                            .enumerate()
                            .fold(flow, |mix, (i, onset)| {
                                let elapsed = t - onset;
                                mix + 0.25
                                    * pulse(onset, 95.)
                                    * tone(760. + i as f32 * 71. + elapsed * 800., elapsed)
                            })
                    }
                };
                let tail = ((frames - frame - 1) as f32 / 384.).min(1.);
                (value.clamp(-1., 1.) * tail * f32::from(i16::MAX)) as i16
            })
            .collect();
        bank.insert(sound, Clip::from_pcm(pcm)?);
    }
    Ok(bank)
}

struct Noise {
    state: u32,
    low: f32,
}

impl Noise {
    fn next(&mut self) -> (f32, f32) {
        self.state = self
            .state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        let white = (self.state >> 16) as f32 / 32768. - 1.;
        self.low += 0.09 * (white - self.low);
        (self.low, white - self.low)
    }
}
