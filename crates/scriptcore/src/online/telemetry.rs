//! Opt-in local event delivery. Online events and Juice have different wire
//! formats. Neither is forwarded to the online request dispatcher.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

type Consumer = extern "system" fn(*const u8, usize);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CONSUMER: Mutex<Option<Consumer>> = Mutex::new(None);

/// The host copies JSON bytes during the call. The receiver has to remain
/// valid for in-flight callbacks, including after unregistering. No receiver
/// is installed by default, even if the profile permits telemetry.
#[no_mangle]
pub extern "system" fn oh_local_telemetry_consumer_v1(callback: Option<Consumer>) -> i32 {
    let mut c = CONSUMER.lock().unwrap_or_else(PoisonError::into_inner);
    if c.is_some() && callback.is_some() {
        return 0;
    }
    *c = callback;
    ACTIVE.store(callback.is_some(), Ordering::Release);
    1
}
pub(crate) fn enabled() -> bool {
    ACTIVE.load(Ordering::Acquire) && crate::device_config::profile::telemetry::enabled() != 0
}
fn emit(event: serde_json::Value) {
    let sink = *CONSUMER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(sink) = sink {
        if let Ok(bytes) = serde_json::to_vec(&event) {
            sink(bytes.as_ptr(), bytes.len());
        }
    }
}

fn packets(mut bytes: &[u8], continuation: bool, mut consume: impl FnMut(&[u8])) {
    let mut prefix = false;
    loop {
        let mut block = [0; 15];
        let from = usize::from(prefix);
        if prefix {
            block[0] = b'~';
        }
        let more = bytes.len() > 15 - from;
        let size = bytes.len().min(15 - from - usize::from(more));
        block[from..from + size].copy_from_slice(&bytes[..size]);
        if more {
            block[14] = b'~';
        }
        consume(&block[..size + from + usize::from(more)]);
        if !more || !continuation {
            return;
        }
        bytes = &bytes[size..];
        prefix = true;
    }
}
type Text = Option<Vec<u16>>;
fn decode(value: Text) -> Option<String> {
    value.map(|v| String::from_utf16_lossy(&v))
}
pub(crate) fn online_event(module: i32, group: i32, value: Text) {
    let text = decode(value).unwrap_or_default();
    // Keep raw bytes so splitting a multibyte character is lossless.
    packets(text.as_bytes(), module == 1 || group == 21, |part| {
        emit(json!({"kind":"online","module":module,"group":group,"data":part}))
    });
}
pub(crate) fn state(name: Text, value: Text) {
    emit(json!({"kind":"state","name":decode(name),"value":decode(value)}));
}
pub(crate) fn coverage(fields: [Text; 3], count: i32) {
    let [category, name, version] = fields.map(decode);
    emit(
        json!({"kind":"coverage","category":category,"name":name,"version":version,"count":count}),
    );
}
pub(crate) fn event(
    fields: [Text; 6],
    time: f32,
    result: i32,
    amount: f32,
    positions: [[u8; 12]; 2],
) {
    let [category, name, first, second, third, image] = fields.map(decode);
    emit(
        json!({"kind":"event","category":category,"name":name,"game_time":time,
        "result":result,"amount":amount,"strings":[first,second,third],
        "image":image,"positions":positions.map(crate::native::read_vector3)}),
    );
}

#[cfg(test)]
mod tests {
    use super::packets;
    #[test]
    fn continuation_markers_take_space_from_the_payload() {
        let mut v = vec![];
        packets(b"012345678901234567890123456789", true, |x| {
            v.push(x.to_vec())
        });
        assert_eq!(v[0], b"01234567890123~");
        assert_eq!(v[1], b"~4567890123456~");
        assert_eq!(v[2], b"~789");
        v.clear();
        packets(b"123456789012345", false, |x| v.push(x.to_vec()));
        assert_eq!(v, vec![b"123456789012345".to_vec()]);
    }
}
