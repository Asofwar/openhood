//! Local Windows inputs. Only the two synchronous read operations are used.
use std::sync::{LazyLock, Mutex, PoisonError};

use windows_sys::Win32::{
    Foundation::FILETIME,
    NetworkManagement::NetBios::{Netbios, NCB, NCBASTAT, NCBENUM, NRC_GOODRET},
    System::{
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        SystemInformation::GetSystemTimeAsFileTime,
    },
};

use super::{machine_tag, Clock, LocalQuery, Sequence};

fn local_query(query: LocalQuery, buffer: &mut [u8]) -> bool {
    let Ok(length) = u16::try_from(buffer.len()) else {
        return false;
    };
    let mut request = NCB {
        ncb_buffer: buffer.as_mut_ptr(),
        ncb_length: length,
        ..NCB::default()
    };
    match query {
        LocalQuery::Numbers => request.ncb_command = NCBENUM as u8,
        LocalQuery::Status(number) => {
            request.ncb_command = NCBASTAT as u8;
            request.ncb_lana_num = number;
            request.ncb_callname[0] = b'*'; // Local adapter only.
        }
    }
    // SAFETY: Both commands are synchronous and have a live, writable buffer
    // of the declared size. No callbacks, resets, sessions or remote names.
    u32::from(unsafe { Netbios(&mut request) }) == NRC_GOODRET
}

fn counter() -> Option<u64> {
    let mut value = 0;
    // SAFETY: The output points at a live LARGE_INTEGER.
    (unsafe { QueryPerformanceCounter(&mut value) } != 0).then_some(value as u64)
}

fn start() -> Option<(Clock, Sequence)> {
    let mut frequency = 0;
    // SAFETY: The output points at a live LARGE_INTEGER.
    if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 || frequency <= 0 {
        return None;
    }
    let mut overhead = u64::MAX;
    for _ in 0..8 {
        let begin = counter()?;
        overhead = overhead.min(counter()?.wrapping_sub(begin));
    }
    let mut stamp = FILETIME::default();
    // SAFETY: The output points at a live FILETIME.
    unsafe { GetSystemTimeAsFileTime(&mut stamp) };
    let epoch = (u64::from(stamp.dwHighDateTime) << 32) | u64::from(stamp.dwLowDateTime);
    let clock = Clock::new(epoch, counter()?, overhead, frequency as u64);
    let sequence = Sequence::new(clock.tick(counter()?));
    Some((clock, sequence))
}

pub(super) fn next() -> Option<u64> {
    static STREAM: LazyLock<Option<Mutex<(Clock, Sequence)>>> =
        LazyLock::new(|| start().map(Mutex::new));
    static TAG: LazyLock<u16> =
        LazyLock::new(|| machine_tag(local_query, crate::random::clock_seed));
    let mut stream = STREAM
        .as_ref()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (clock, sequence) = &mut *stream;
    loop {
        if let Some(id) = sequence.advance(clock.tick(counter()?), *TAG) {
            return Some(id);
        }
        std::thread::yield_now();
    }
}
