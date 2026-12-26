//! The ID stream shared by DownloadContent and the native object service.
//! See docs/scriptcore/DownloadContent.md.

use crate::random::ScriptRandom;
use std::sync::{
    atomic::{AtomicPtr, AtomicU64, Ordering},
    LazyLock,
};

#[cfg(native_stubs)]
mod archive;
#[cfg(native_stubs)]
mod bins;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod challenges;
#[cfg(native_stubs)]
pub(crate) mod collections;
#[cfg(native_stubs)]
mod directory;
#[cfg(native_stubs)]
pub(crate) mod disk;
#[cfg(native_stubs)]
pub(crate) mod export_bin;
#[cfg(native_stubs)]
pub(crate) mod featured;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod household;
#[cfg(native_stubs)]
pub(crate) mod install;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod inventory;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod launcher;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod lot_bin;
#[cfg(native_stubs)]
mod objects;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod original;
mod package_info;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod packages;
#[cfg(native_stubs)]
pub(crate) mod profile_data;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod publish;
#[cfg(native_stubs)]
pub(crate) mod relocate;
#[cfg(native_stubs)]
mod remap;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod sim_storage;
#[cfg(native_stubs)]
pub(crate) mod source;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod streams;
#[cfg(native_stubs)]
pub(crate) mod travel;

#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod host;

// The managed service roots the delegate. Registration replaces the single
// process-wide slot, including when the service supplies a null pointer.
static SIM_SAVED_CALLBACK: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

pub(crate) fn set_sim_saved_callback(callback: *mut std::ffi::c_void) {
    SIM_SAVED_CALLBACK.store(callback, Ordering::Release);
}

/// The original import lends the delegate as a COM interface, which is data
/// and cannot be called. The slot receives the delegate's native entry point,
/// or is cleared when the entry point cannot be resolved.
///
/// # Safety
/// `interface` is null or a live managed delegate interface for this call.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn set_sim_saved_callback_interface(interface: *mut std::ffi::c_void) {
    // SAFETY: guaranteed by the original P/Invoke signature.
    let entry = unsafe { crate::native::delegate::callable(interface) };
    if entry.is_none() {
        eprintln!("DownloadContent_SetSimSavedCallbackImpl could not resolve the delegate");
        crate::saved_native_reader::record_unimplemented("DownloadContent_SetSimSavedCallbackImpl");
    }
    set_sim_saved_callback(entry.unwrap_or(std::ptr::null_mut()));
}

#[cfg(native_stubs)]
pub(crate) fn generate_guid() -> u64 {
    SOURCE.next().unwrap_or_else(|| {
        crate::saved_native_reader::record_unimplemented("DownloadContent_GenerateGUIDImpl");
        0
    })
}

pub(super) fn object_guid(occupied: impl Fn(u64) -> bool) -> Option<u64> {
    SOURCE.object_guid(occupied)
}

/// Goes on after the IDs a save has. With a fixed random seed they come from a
/// counter, so a save of such a session holds IDs that a new session would give
/// out again. The managed host never takes the ID of a saved object twice, even
/// when the object is gone.
#[cfg(native_stubs)]
pub(crate) fn continue_after(saved: impl IntoIterator<Item = u64>) {
    SOURCE.continue_after(saved);
}

enum Source {
    #[cfg(native_stubs)]
    Live,
    Measured(AtomicU64),
}

static SOURCE: LazyLock<Source> = LazyLock::new(|| {
    // Unit tests always inject the synthetic stream, without host queries.
    #[cfg(native_stubs)]
    if !cfg!(test) && crate::random::configured_seed().is_none() {
        return Source::Live;
    }
    Source::measured()
});

impl Source {
    fn measured() -> Self {
        // Preserve the dynamic object sequence used by earlier boot profiles.
        Self::Measured(AtomicU64::new(0xf000_0000_0000_0000))
    }

    fn next(&self) -> Option<u64> {
        match self {
            #[cfg(native_stubs)]
            Self::Live => host::next(),
            Self::Measured(last) => {
                let mut current = last.load(Ordering::Relaxed);
                loop {
                    let next = current.checked_add(16)?;
                    match last.compare_exchange_weak(
                        current,
                        next,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => return Some(next),
                        Err(observed) => current = observed,
                    }
                }
            }
        }
    }

    #[cfg_attr(not(any(native_stubs, test)), allow(dead_code))]
    fn continue_after(&self, saved: impl IntoIterator<Item = u64>) {
        // Descriptions and tasks take IDs of the same counter but are not among
        // the saved objects. The gap is far above their number.
        const GAP: u64 = 0xf_ffff;
        #[cfg_attr(not(native_stubs), allow(irrefutable_let_patterns))]
        let Self::Measured(last) = self
        else {
            return;
        };
        let last_saved = saved.into_iter().filter(|id| id >> 56 == 0xf0).max();
        if let Some(id) = last_saved {
            last.fetch_max((id | GAP) & !0xf, Ordering::Relaxed);
        }
    }

    fn object_guid(&self, occupied: impl Fn(u64) -> bool) -> Option<u64> {
        loop {
            let id = self.next()?;
            if !occupied(id) {
                return Some(id);
            }
            #[cfg(native_stubs)]
            if matches!(self, Self::Live) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

const TICK_MASK: u64 = (1 << 36) - 1;
const EPOCH_FILETIME: u64 = 127_805_472_000_000_000; // 2006-01-01 00:00 UTC

struct Clock {
    epoch: u64,
    start: u64,
    overhead: u64,
    ms_per_count: f32,
}

impl Clock {
    fn new(file_time: u64, start: u64, overhead: u64, frequency: u64) -> Self {
        Self {
            epoch: file_time.wrapping_sub(EPOCH_FILETIME) / 100_000,
            start,
            overhead,
            ms_per_count: (1000. / frequency as f64) as f32,
        }
    }

    fn tick(&self, counter: u64) -> u64 {
        let count = counter
            .wrapping_sub(self.start)
            .saturating_sub(self.overhead)
            .max(1);
        // Round the stopwatch to milliseconds before dropping its last digit.
        let elapsed = (count as f64 * f64::from(self.ms_per_count) + f64::from(0.49999_f32)) as u64;
        self.epoch.wrapping_add(elapsed / 10) & TICK_MASK
    }
}

struct Sequence {
    tick: u64,
    ordinal: u16,
    previous: u64,
}

impl Sequence {
    fn new(tick: u64) -> Self {
        Self {
            tick,
            ordinal: 0,
            previous: 0,
        }
    }

    /// A repeated result requires another clock sample. The caller owns the
    /// separate uniqueness check against existing Sim descriptions.
    fn advance(&mut self, observed: u64, tag: u16) -> Option<u64> {
        let tick = observed.min(self.tick + 1);
        if tick == self.tick {
            // The counter saturates at 256, but only the low byte is stored.
            self.ordinal = (self.ordinal + 1).min(256);
        } else {
            self.tick = tick;
            self.ordinal = 0;
        }
        let id = (u64::from(tag) << 48) | (u64::from(self.ordinal as u8) << 40) | (tick << 4);
        if id == self.previous {
            return None;
        }
        self.previous = id;
        Some(id)
    }
}

#[derive(Clone, Copy)]
enum LocalQuery {
    Numbers,
    Status(u8),
}

/// Read only the first successful local adapter status. No addresses escape
/// this function. A missing or empty address uses a separate MT19937 stream.
fn machine_tag(
    mut query: impl FnMut(LocalQuery, &mut [u8]) -> bool,
    seed: impl FnOnce() -> u32,
) -> u16 {
    let mut numbers = [0; 256];
    if query(LocalQuery::Numbers, &mut numbers) {
        for &number in &numbers[1..][..usize::from(numbers[0])] {
            let mut status = [0; 600];
            if !query(LocalQuery::Status(number), &mut status) {
                continue;
            }
            if status[..6] == [0; 6] {
                break;
            }
            let mut crc = u16::MAX;
            for &byte in &status[..6] {
                crc ^= u16::from(byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ if crc & 1 != 0 { 0xa001 } else { 0 };
                }
            }
            return !crc;
        }
    }
    let sample = ScriptRandom::seeded(seed()).next_u32();
    ((u64::from(sample) * u64::from(u16::MAX)) >> 32) as u16
}

#[cfg(test)]
mod tests;
