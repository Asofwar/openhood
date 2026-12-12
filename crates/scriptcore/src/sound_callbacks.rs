//! Script callbacks for finished sounds.
//!
//! `Audio_SoundFinishedCallbackImpl` takes a managed delegate, which the
//! native side cannot call. OpenHood's compat layer redirects that import
//! to a managed table of ID to delegate and roots one managed sink here.
//! Each completed sound is reported to the sink once, from the host thread
//! between task passes and outside every native lock; the sink calls and
//! forgets the delegate registered for that ID, if any.
//!
//! See `docs/scriptcore/Audio.md`, «Уведомление о завершении».

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::sync::OnceLock;

/// `Sound.SoundFinished`: the sound ID, the owning object (0 for sounds
/// without one) and the stop reason.
type FinishedSink = extern "system" fn(u32, u64, u32);

static FINISHED: OnceLock<FinishedSink> = OnceLock::new();

/// Stop reason the finished callbacks receive. The original reports
/// `Completed` (0) for refused events; the reason of a natural end or a
/// script stop is not traced yet, so every completion reports 0.
const COMPLETED: u32 = 0;

/// Roots the managed sink of the finished callbacks.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_audio_enable_finished(sink: Option<FinishedSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| FINISHED.set(sink).is_ok()))
}

/// Reports completed sounds, with their owners, to the managed sink.
pub(crate) fn deliver(finished: &[(u32, Option<u64>)]) {
    if let Some(sink) = FINISHED.get() {
        report(*sink, finished);
    }
}

fn report(sink: FinishedSink, finished: &[(u32, Option<u64>)]) {
    for &(handle, owner) in finished {
        sink(handle, owner.unwrap_or(0), COMPLETED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<(u32, u64, u32)>> = Mutex::new(Vec::new());

    extern "system" fn record(handle: u32, owner: u64, reason: u32) {
        SEEN.lock().unwrap().push((handle, owner, reason));
    }

    #[test]
    fn completions_reach_the_sink_in_order_with_their_owner() {
        report(record, &[(3, None), (9, Some(0x42))]);
        assert_eq!(*SEEN.lock().unwrap(), vec![(3, 0, 0), (9, 0x42, 0)]);
    }
}
