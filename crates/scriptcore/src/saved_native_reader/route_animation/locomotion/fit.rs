//! Fit a whole number of cycles between two movement transitions.

use super::Unsupported;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
    pub(super) cycles: u32,
    pub(super) scale: f32,
}

pub(super) fn fit(
    remaining: f32,
    transitions: f32,
    cycle: f32,
    [min, max]: [f32; 2],
    ending: bool,
) -> Result<Fit, Unsupported> {
    if ![remaining, transitions, cycle, min, max]
        .iter()
        .all(|x| x.is_finite())
        || remaining < 0.
        || cycle < 0.
        || min <= 0.
        || min > 1.
        || max < 1.
    {
        return Err(Unsupported);
    }
    // Truncation of an out-of-range quotient produces the signed sentinel.
    let limit = remaining / (cycle * min);
    let last = if ending {
        0
    } else if limit >= i32::MAX as f32 || !limit.is_finite() {
        1
    } else {
        (limit as u32).max(1)
    };
    let ratio = |n: u32| remaining / (transitions + n as f32 * cycle).max(0.01);
    let cost = |n| {
        let s = ratio(n);
        let excess = (s - s.clamp(min, max)).abs();
        excess * 100. + (s - 1.).abs()
    };
    // Scale is nonincreasing and the permitted range contains one. Only
    // the neighbours of the first crossing can improve the score. Preserve
    // the earliest candidate even on long single-precision plateaus.
    let lower_bound = |mut hi: u32, predicate: &dyn Fn(u32) -> bool| {
        let mut lo = 0;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if predicate(mid) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    };
    let right = lower_bound(last, &|n| ratio(n) <= 1.);
    let left = right.saturating_sub(1);
    let best = if cost(left) <= cost(right) {
        left
    } else {
        right
    };
    let score = cost(best);
    if !score.is_finite() {
        return Err(Unsupported);
    }
    let cycles = lower_bound(best, &|n| cost(n) <= score);
    Ok(Fit {
        cycles,
        scale: ratio(cycles).clamp(min, max),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optimized_search_preserves_the_first_minimum_of_the_full_scan() {
        for [min, max] in [[0.5f32, 1.], [0.001, 2.]] {
            for (fixed, cycle) in [(0., 0.75), (1.25, 1.5), (0.333, 0.156)] {
                for remaining in [0., 0.0001, 0.11, 0.5, 2., 5.2, 12.0123] {
                    let actual = fit(remaining, fixed, cycle, [min, max], false).unwrap();
                    let mut best = f32::MAX;
                    let mut expected = None;
                    for cycles in 0..=((remaining / (cycle * min)) as u32).max(1) {
                        let raw = remaining / (fixed + cycles as f32 * cycle).max(0.01);
                        let scale = raw.clamp(min, max);
                        let score = (raw - scale).abs() * 100. + (raw - 1.).abs();
                        if score < best {
                            expected = Some(Fit { cycles, scale });
                            best = score;
                        }
                    }
                    assert_eq!(Some(actual), expected);
                }
            }
        }
    }
}
