//! Script callbacks for finished sounds.
//!
//! `Audio_SoundFinishedCallbackImpl` takes a managed delegate, which the
//! native side cannot call. OpenHood's compat layer redirects that import
//! to a managed table of ID to delegate and roots one managed sink here.
//! Each completed sound is reported to the sink once, outside every native
//! lock: from the host thread between task passes, or for the sounds of a
//! destroyed object from the call that destroyed it. The sink calls and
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

/// Delegate tokens have call lifetime. Resolve them into managed roots
/// synchronously so native queues never hold a collectible reference.
type Registration = extern "system" fn(u32, u32, usize, usize, usize, usize);
static REGISTER: OnceLock<Registration> = OnceLock::new();

#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_audio_enable_registration_v1(sink: Option<Registration>) -> i32 {
    i32::from(sink.is_some_and(|f| REGISTER.set(f).is_ok()))
}

pub(crate) fn finished(id: u32, token: usize) {
    if id != 0 && token != 0 {
        if let Some(sink) = REGISTER.get() {
            sink(0, id, token, 0, 0, 0);
        }
    }
}
pub(crate) fn modifiers(tokens: [usize; 4]) {
    if let Some(sink) = REGISTER.get() {
        let [sim, skill, quality, material] = tokens;
        sink(1, 0, sim, skill, quality, material);
    }
}

/// The two original imports lend COM delegate interfaces. Each managed
/// registration copies the delegate synchronously, before the leases drop.
///
/// # Safety
/// Every non-null pointer belongs to a live managed delegate for this call.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn register_original(sound: Option<u32>, interfaces: [*mut std::ffi::c_void; 4]) {
    use crate::native::delegate::Token;
    let entry = if let Some(id) = sound {
        if id == 0 || interfaces[0].is_null() {
            return;
        }
        "Audio_SoundFinishedCallbackImpl"
    } else {
        if interfaces.iter().all(|p| p.is_null()) {
            return;
        }
        "Audio_SetEventModifiersImpl"
    };
    if REGISTER.get().is_none() {
        eprintln!("{entry}: managed audio registration is unavailable");
        return;
    }
    // SAFETY: The original import and caller retain the four borrowed interfaces.
    let [Some(a), Some(b), Some(c), Some(d)] = interfaces.map(|p| unsafe { Token::borrow(p) })
    else {
        eprintln!("{entry}: cannot borrow the managed delegate");
        return;
    };
    if let Some(id) = sound {
        finished(id, a.get());
    } else {
        modifiers([a.get(), b.get(), c.get(), d.get()]);
    }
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
