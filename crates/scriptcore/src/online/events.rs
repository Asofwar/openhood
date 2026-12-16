//! Host events cross into Mono only on a simulator pass. Registration
//! copies the delegate reference before its temporary handle is freed.
use serde_json::json;
use std::{
    collections::VecDeque,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock, PoisonError},
};

type Invoke = extern "system" fn(i32, *mut c_void, u32, u32, i64, *const u16, i32) -> i32;
static INVOKE: OnceLock<Invoke> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_service_set_invoke_v1(callback: Option<Invoke>) -> i32 {
    match callback {
        Some(f) if INVOKE.set(f).is_ok() => 1,
        _ => -1,
    }
}

pub(crate) fn register(kind: i32, token: *mut c_void, entry: &'static str) {
    if !INVOKE
        .get()
        .is_some_and(|f| f(-kind, token, 0, 0, 0, null(), 0) == 1)
    {
        crate::saved_native_reader::record_unimplemented(entry);
    }
}

struct Notice {
    kind: i32,
    first: u32,
    second: u32,
    third: i64,
    text: Vec<u16>,
}

#[derive(Default)]
struct Queue {
    notices: VecDeque<Notice>,
    prompts: [Option<i64>; 2],
}

impl Queue {
    fn take_prompt(&mut self, share: bool) -> Option<i64> {
        self.prompts[usize::from(share)].take()
    }
}

fn queue() -> std::sync::MutexGuard<'static, Queue> {
    static QUEUE: std::sync::LazyLock<Mutex<Queue>> =
        std::sync::LazyLock::new(|| Mutex::new(Queue::default()));
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn reset() {
    *queue() = Queue::default();
}

/// Kinds 1 and 2 are sign-in and sharing prompts. Only their Boolean
/// disposition is returned. Kind 3 reports upload progress. Kind 4 carries
/// the two unsigned words and signed identity of a social notification.
/// Kinds 5-8 are UI locale, new content, store message and hot-install
/// notifications. A store message uses `first` for the message identifier.
///
/// # Safety
/// A nonempty caption must be readable for exactly len UTF-16 code units.
#[no_mangle]
pub unsafe extern "system" fn oh_service_notice_v1(
    kind: i32,
    first: u32,
    second: u32,
    third: i64,
    text: *const u16,
    len: i32,
) -> i32 {
    if !(1..=8).contains(&kind)
        || len < 0
        || (len > 0 && (text.is_null() || (3..=5).contains(&kind)))
        || (kind == 3 && u32::try_from(third).is_err())
    {
        return 0;
    }
    let text = if len == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller supplies an immutable buffer for this call.
        unsafe { std::slice::from_raw_parts(text, len as usize) }.to_vec()
    };
    if super::TRANSPORT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_none()
    {
        return 0;
    }
    queue().notices.push_back(Notice {
        kind,
        first,
        second,
        third,
        text,
    });
    1
}

pub(crate) fn answer(share: bool, accepted: bool) {
    let request = queue().take_prompt(share);
    if let Some(id) = request {
        super::dispatch("prompt_result", json!([id, share, accepted]));
    }
}

pub(super) fn upload_error(id: u32, error: u32) {
    queue().notices.push_back(Notice {
        kind: 3,
        first: id,
        second: 0,
        third: i64::from(error),
        text: Vec::new(),
    });
}

pub(crate) fn social(first: u32, second: u32, third: i64) {
    queue().notices.push_back(Notice {
        kind: 4,
        first,
        second,
        third,
        text: Vec::new(),
    });
}

pub(crate) fn advance() {
    let Some(invoke) = INVOKE.get() else { return };
    let pending = std::mem::take(&mut queue().notices);
    for n in pending {
        if n.kind >= 5 {
            crate::windows::services::notice(n.kind, n.first, &n.text);
            continue;
        }
        let share = n.kind == 2;
        if n.kind <= 2 {
            let mut state = queue();
            if state.prompts[usize::from(share)].is_some() {
                state.notices.push_back(n);
                continue;
            }
            state.prompts[usize::from(share)] = Some(n.third);
        }
        let status = invoke(
            n.kind,
            null_mut(),
            n.first,
            n.second,
            n.third,
            n.text.as_ptr(),
            n.text.len() as i32,
        );
        if n.kind <= 2 && status != 1 {
            answer(share, false);
        }
        if n.kind == 4 {
            super::dispatch(
                "social_handled",
                json!([n.first, n.second, n.third, status == 1]),
            );
        }
        if status < 0 {
            crate::saved_native_reader::record_unimplemented("ServiceCallback");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_response_completes_only_its_own_pending_prompt() {
        let mut q = Queue {
            prompts: [Some(9), Some(12)],
            ..Default::default()
        };
        assert_eq!(q.take_prompt(true), Some(12));
        assert_eq!(q.take_prompt(true), None);
        assert_eq!(q.prompts[0], Some(9));
    }
}
