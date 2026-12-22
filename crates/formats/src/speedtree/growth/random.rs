//! Random numbers of the plant builder.

/// Minimal standard generator with a shuffled table of 128 numbers.
pub(super) struct Random {
    state: u64,
    shuffled: [f32; 128],
}

impl Random {
    pub(super) fn new(seed: u32) -> Self {
        let mut random = Self {
            state: 1,
            shuffled: [0.; 128],
        };
        random.restart(seed);
        random
    }

    pub(super) fn restart(&mut self, seed: u32) {
        self.state = (seed as i32).max(1) as u64;
        for index in 0..self.shuffled.len() {
            self.shuffled[index] = self.step() as f32;
        }
    }

    fn step(&mut self) -> f64 {
        self.state = self.state * 16_807 % 0x7fff_ffff;
        self.state as f64 / (1u64 << 31) as f64
    }

    fn share(&mut self) -> f64 {
        let index = ((self.step() * 128.) as usize).min(127);
        let next = self.step() as f32;
        std::mem::replace(&mut self.shuffled[index], next).into()
    }

    pub(super) fn between(&mut self, from: f32, to: f32) -> f32 {
        self.between_exact(from, to) as f32
    }

    /// The same number before it is rounded.
    pub(super) fn between_exact(&mut self, from: f32, to: f32) -> f64 {
        let [from, to] = [from, to].map(f64::from);
        from + (to - from) * self.share()
    }

    /// Chooses one of `count` things by the remainder of a whole number below
    /// `numbers`. That number must not be rounded to `f32` first: its last digit
    /// decides.
    pub(super) fn choice(&mut self, numbers: f64, count: usize) -> usize {
        (self.share() * numbers) as usize % count
    }
}

/// `rand` of the C runtime. Only flares use it.
pub(super) struct FlareRandom(u32);

impl FlareRandom {
    pub(super) fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub(super) fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(214_013).wrapping_add(2_531_011);
        ((self.0 >> 16) & 0x7fff) as f32 / 32_767.
    }

    pub(super) fn around(&mut self, [mean, deviation]: [f32; 2]) -> f32 {
        mean - deviation + self.next() * 2. * deviation
    }
}

/// Numbers drawn once for the whole plant and used in turn.
pub(super) struct Table {
    values: [f32; 1000],
    next: usize,
}

impl Table {
    pub(super) fn new(values: [f32; 1000]) -> Self {
        Self { values, next: 0 }
    }

    pub(super) fn next(&mut self) -> f32 {
        let value = self.values[self.next];
        self.next = (self.next + 1) % self.values.len();
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_the_published_sequence_of_the_minimal_standard_generator() {
        // Park and Miller: 10 000 steps from 1 end at 1 043 618 065.
        let mut random = Random {
            state: 1,
            shuffled: [0.; 128],
        };
        for _ in 0..10_000 {
            random.step();
        }
        assert_eq!(random.state, 1_043_618_065);
    }

    #[test]
    fn a_choice_uses_the_number_before_it_is_rounded() {
        // Close to a whole number the nearest `f32` can be on its other side.
        let mut random = Random::new(3);
        let mut rounded = Random::new(3);
        let mut crossed = 0;
        for _ in 0..1000 {
            let exact = random.choice(1e6, 1_000_000);
            crossed += usize::from(exact != rounded.between(0., 1e6) as usize);
        }
        assert!((1..100).contains(&crossed), "{crossed}");
    }

    #[test]
    fn a_restart_repeats_the_numbers_and_a_damaged_seed_counts_as_one() {
        let draw = |random: &mut Random| [0; 3].map(|_| random.between(-2., 5.));
        let mut random = Random::new(77);
        let first = draw(&mut random);
        random.restart(77);
        assert_eq!(draw(&mut random), first);
        assert!(first.iter().all(|number| (-2. ..=5.).contains(number)));
        let one = draw(&mut Random::new(1));
        assert_eq!(draw(&mut Random::new(0)), one);
        assert_eq!(draw(&mut Random::new(u32::MAX)), one);
    }

    #[test]
    fn flares_use_the_sequence_of_the_c_runtime() {
        // rand() after srand(1) returns 41, 18467 and 6334.
        let mut random = FlareRandom::new(1);
        for expected in [41., 18_467., 6_334.] {
            assert_eq!(random.next(), expected / 32_767.);
        }
    }
}
