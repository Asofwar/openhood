//! Reciprocal estimates shared by route geometry and root motion.
//! The processor-dependent low bits can survive both Newton steps.

#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse"
))]
#[allow(unsafe_code)]
mod seed {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::{_mm_cvtss_f32, _mm_rcp_ps, _mm_rsqrt_ps, _mm_set1_ps};
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ps, _mm_rsqrt_ps, _mm_set1_ps};

    pub(super) fn inverse_sqrt(value: f32) -> f32 {
        // SAFETY: This module requires SSE. All intrinsics operate on values
        // and access no raw memory.
        unsafe { _mm_cvtss_f32(_mm_rsqrt_ps(_mm_set1_ps(value))) }
    }

    pub(super) fn reciprocal(value: f32) -> f32 {
        // SAFETY: SSE is enabled for this target and all data is in registers.
        unsafe { _mm_cvtss_f32(_mm_rcp_ps(_mm_set1_ps(value))) }
    }
}

// APPROXIMATE: no SSE estimate is available on this target.
#[cfg(not(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse"
)))]
mod seed {
    pub(super) fn inverse_sqrt(value: f32) -> f32 {
        1.0 / value.sqrt()
    }

    pub(super) fn reciprocal(value: f32) -> f32 {
        1.0 / value
    }
}

pub(crate) fn inverse_sqrt(value: f32, steps: u8) -> f32 {
    let mut estimate = seed::inverse_sqrt(value);
    for _ in 0..steps {
        estimate = (1.0 - estimate * estimate * value) * (estimate * 0.5) + estimate;
    }
    estimate
}

pub(crate) fn reciprocal(value: f32) -> f32 {
    let mut estimate = seed::reciprocal(value);
    for _ in 0..2 {
        estimate *= 2.0 - estimate * value;
    }
    estimate
}

#[test]
fn unit_scale_retains_the_last_bit_of_the_processor_estimate() {
    let result = reciprocal(1.0);
    if seed::reciprocal(1.0).to_bits() == 0x3f7f_f000 {
        assert_eq!(result.to_bits(), 0x3f7f_ffff);
    } else {
        assert!((1.0 - result).abs() <= f32::EPSILON);
    }
}
