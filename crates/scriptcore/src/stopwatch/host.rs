//! Native time sources used by the stopwatch. Counter and timestamp units
//! differ even when the platform derives one clock from the other.

use std::sync::LazyLock;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub(super) fn counter() -> u64 {
    let mut value = 0;
    // SAFETY: The output is a writable LARGE_INTEGER.
    unsafe { QueryPerformanceCounter(&mut value) };
    value as u64
}

pub(super) fn cycles() -> u64 {
    // SAFETY: The native host runs on x86-64 and reads its timestamp counter.
    unsafe { core::arch::x86_64::_rdtsc() }
}

pub(super) static CLOCK: LazyLock<Option<super::Clock>> = LazyLock::new(|| {
    let mut frequency = 0;
    // SAFETY: The output is a writable LARGE_INTEGER.
    if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 || frequency <= 0 {
        return None;
    }
    let overhead = (0..8)
        .map(|_| {
            let before = counter();
            counter().wrapping_sub(before)
        })
        .min()?;
    Some(super::Clock {
        frequency: frequency as u64,
        overhead,
    })
});

/// Calibrate only when a script first requests a cycle counter. Keep
/// using the same conversion for all timers in this process.
pub(super) fn counter_per_cycle() -> Option<f32> {
    static RATIO: LazyLock<Option<f32>> = LazyLock::new(|| {
        let frequency = CLOCK.as_ref()?.frequency;
        let begin = counter();
        let first = cycles();
        let (ticks, last) = loop {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let ticks = counter().checked_sub(begin)?;
            let last = cycles();
            if ticks >= frequency.div_ceil(4) {
                break (ticks, last);
            }
        };
        let elapsed = last.checked_sub(first)?;
        if elapsed == 0 || ticks == 0 {
            return None;
        }
        let hz = (elapsed as f64 * frequency as f64 / ticks as f64).trunc() as u64;
        (hz > 0).then(|| (frequency as f64 / hz as f64) as f32)
    });
    *RATIO
}
