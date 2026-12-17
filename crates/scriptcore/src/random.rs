//! The original scripting host's MT19937 stream and its seed expansion.

const WORDS: usize = 624;

// The deterministic flag belongs to native planning jobs. Changing it must
// not rewrite the simulator command line or restart the managed MT stream.
#[cfg(native_stubs)]
static DETERMINISTIC: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[cfg(native_stubs)]
pub(super) fn set_deterministic(enabled: bool) {
    DETERMINISTIC.store(
        if enabled { 2 } else { 1 },
        std::sync::atomic::Ordering::Release,
    );
}

#[cfg(native_stubs)]
pub(super) fn deterministic() -> bool {
    match DETERMINISTIC.load(std::sync::atomic::Ordering::Acquire) {
        0 => configured_seed().is_some(),
        1 => false,
        _ => true,
    }
}

#[cfg(all(native_stubs, target_arch = "x86_64"))]
#[allow(unsafe_code)]
pub(super) fn clock_seed() -> u32 {
    // The Windows x64 scripting host uses the low 32 bits of the timestamp counter.
    unsafe { std::arch::x86_64::_rdtsc() as u32 }
}

#[cfg(native_stubs)]
pub(super) fn configured_seed() -> Option<u32> {
    std::env::var("OPENHOOD_BOOT_RANDOM_SEED")
        .ok()
        .and_then(|text| text.parse().ok())
        .filter(|&seed| seed != 0 && seed != u32::MAX)
}

#[cfg(native_stubs)]
pub(super) fn next_double() -> f64 {
    use std::sync::{LazyLock, Mutex};
    static STREAM: LazyLock<Mutex<ScriptRandom>> = LazyLock::new(|| {
        let seed = configured_seed().unwrap_or_else(clock_seed);
        Mutex::new(ScriptRandom::seeded(seed))
    });
    STREAM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .next_double()
}

pub(super) struct ScriptRandom {
    words: [u32; WORDS],
    index: usize,
}

impl ScriptRandom {
    pub(super) fn seeded(seed: u32) -> Self {
        let mut x = seed | 1;
        let words = std::array::from_fn(|_| {
            let next = x.wrapping_mul(69_069);
            let word = (x & 0xffff_0000) | (next >> 16);
            x = next.wrapping_mul(69_069).wrapping_add(69_070);
            word
        });
        Self {
            words,
            index: WORDS,
        }
    }

    fn next_double(&mut self) -> f64 {
        f64::from(self.next_u32() as i32) / 4_294_967_296.0 + 0.5
    }

    pub(super) fn next_u32(&mut self) -> u32 {
        if self.index == WORDS {
            for i in 0..WORDS {
                let pair =
                    (self.words[i] & 0x8000_0000) | (self.words[(i + 1) % WORDS] & 0x7fff_ffff);
                let odd = if pair & 1 != 0 { 0x9908_b0df } else { 0 };
                self.words[i] = self.words[(i + 397) % WORDS] ^ (pair >> 1) ^ odd;
            }
            self.index = 0;
        }
        let mut value = self.words[self.index];
        self.index += 1;
        value ^= value >> 11;
        value ^= (value << 7) & 0x9d2c_5680;
        value ^= (value << 15) & 0xefc6_0000;
        value ^= value >> 18;
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reproduces_script_host_vectors_across_twists() {
        for (seed, first, last, next) in [
            (
                1,
                0x3fd4_fdae_7940_0000,
                Some(0x3fb6_79c2_d700_0000),
                0x3fac_2a63_5400_0000,
            ),
            (
                0x1234_5678,
                0x3feb_4f11_54c0_0000,
                None,
                0x3fd1_ead9_bc00_0000,
            ),
        ] {
            let mut random = ScriptRandom::seeded(seed);
            assert_eq!(random.next_double().to_bits(), first);
            for _ in 1..623 {
                random.next_double();
            }
            let end = random.next_double().to_bits();
            if let Some(last) = last {
                assert_eq!(end, last);
            }
            assert_eq!(random.next_double().to_bits(), next);
        }
    }
}
