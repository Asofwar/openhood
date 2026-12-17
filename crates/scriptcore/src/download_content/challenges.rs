//! Dynamic challenges are acquired lazily from the session provider.
//! A failed request leaves the directory unloaded and may be retried.
use crate::online;
use quick_xml::{events::Event, Reader};
use std::{
    ffi::c_void,
    sync::{Arc, Mutex},
};

const FIELDS: [&[u8]; 7] = [
    b"name",
    b"guid",
    b"startDate",
    b"endDate",
    b"thumbnail_url",
    b"greyedoutthumbnail_url",
    b"download_url",
];
const WIDTH: usize = 512;
const RECORD: usize = 8 + WIDTH * 7;

#[derive(Default, Debug)]
struct Challenge {
    id: u64,
    values: [String; 7],
}
impl Challenge {
    fn encode(&self) -> [u8; RECORD] {
        let mut bytes = [0; RECORD];
        bytes[..8].copy_from_slice(&self.id.to_le_bytes());
        for (field, src) in bytes[8..].chunks_exact_mut(WIDTH).zip(&self.values) {
            let size = src.len().min(WIDTH - 1);
            field[..size].copy_from_slice(&src.as_bytes()[..size]);
        }
        bytes
    }
}

fn parse(xml: &[u8]) -> Option<Vec<Challenge>> {
    let mut input = Reader::from_reader(xml.strip_suffix(&[0]).unwrap_or(xml));
    let mut depth = 0usize;
    let mut list = Vec::new();
    let mut current = None;
    let mut text = String::new();
    loop {
        match input.read_event().ok()? {
            Event::Start(e) => {
                if depth == 0 && e.name().as_ref() != b"dynamic_challenges" {
                    return None;
                }
                if depth == 1 && e.name().as_ref() == b"dynamic_challenge" {
                    current = Some(Challenge::default());
                }
                if depth == 2 {
                    text.clear();
                }
                depth += 1;
            }
            Event::Empty(e) if depth == 0 => {
                return (e.name().as_ref() == b"dynamic_challenges").then_some(list)
            }
            Event::Text(e) if depth == 3 => text.push_str(&e.decode().ok()?),
            Event::CData(e) if depth == 3 => text.push_str(&e.decode().ok()?),
            Event::GeneralRef(t) if depth == 3 => {
                if let Some(c) = t.resolve_char_ref().ok()? {
                    text.push(c);
                } else {
                    text.push_str(quick_xml::escape::resolve_xml_entity(&t.decode().ok()?)?);
                }
            }
            Event::End(e) => {
                depth = depth.checked_sub(1)?;
                match depth {
                    2 => {
                        if let Some(item) = current.as_mut() {
                            let field = e.name();
                            if field.as_ref() == b"id" {
                                item.id = text.trim().parse().unwrap_or_default();
                            } else if let Some(n) = FIELDS.iter().position(|v| *v == field.as_ref())
                            {
                                if text.len() >= WIDTH || text.contains('\0') {
                                    return None;
                                }
                                item.values[n] = std::mem::take(&mut text);
                            }
                        }
                    }
                    1 => {
                        if let Some(item) = current.take() {
                            list.push(item);
                        }
                    }
                    0 => break,
                    _ => {}
                }
            }
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
    list.sort_by(|a, b| a.values[1].cmp(&b.values[1]));
    Some(list)
}

#[derive(Default)]
struct Catalog {
    items: Option<Arc<[Challenge]>>,
    fetching: bool,
}
static STATE: Mutex<Catalog> = Mutex::new(Catalog {
    items: None,
    fetching: false,
});

pub(crate) fn reset() {
    *STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Catalog::default();
}

/// # Safety
/// The host provides the complete UTF-8 response for the active session.
/// The bytes remain readable until return. A null, empty span clears it.
#[no_mangle]
pub unsafe extern "system" fn oh_challenge_manifest_v1(data: *const u8, len: usize) -> i32 {
    if data.is_null() && len == 0 {
        reset();
        return 1;
    }
    if data.is_null() || len > isize::MAX as usize {
        return 0;
    }
    // SAFETY: The host keeps the XML buffer live until the parser returns.
    let Some(items) = parse(unsafe { std::slice::from_raw_parts(data, len) }) else {
        return 0;
    };
    let Ok(mut state) = STATE.lock() else {
        return 0;
    };
    state.items = Some(Arc::from(items));
    1
}

fn directory(refresh: bool) -> Option<Arc<[Challenge]>> {
    {
        let mut state = STATE.lock().ok()?;
        if state.fetching || (!refresh && state.items.is_some()) {
            return state.items.clone();
        }
        state.fetching = true;
        state.items = None;
    }
    online::dispatch("challenges.manifest", serde_json::json!([true]));
    let mut state = STATE.lock().ok()?;
    state.fetching = false;
    state.items.clone()
}

pub(crate) fn count() -> u32 {
    directory(false).map_or(0, |items| items.len() as u32)
}
pub(crate) fn refresh() {
    let _ = directory(true);
}
pub(crate) fn contains(guid: Option<Vec<u16>>) -> u8 {
    let Some(guid) = guid.and_then(|v| String::from_utf16(&v).ok()) else {
        return 0;
    };
    u8::from(
        directory(false)
            .is_some_and(|items| items.binary_search_by(|r| r.values[1].cmp(&guid)).is_ok()),
    )
}

/// # Safety
/// The output is the LPStruct of a ChallengeManifestEntry, consisting
/// of one 64-bit ID and seven fixed 512-byte buffers.
pub(crate) unsafe fn get(index: u32, output: *mut c_void) -> u8 {
    if output.is_null() {
        return 0;
    }
    let Some(list) = directory(false) else {
        return 0;
    };
    let Some(item) = list.get(index as usize) else {
        return 0;
    };
    // SAFETY: This writes exactly the managed sequential layout.
    unsafe { output.cast::<[u8; RECORD]>().write_unaligned(item.encode()) };
    1
}

pub(crate) fn download() -> i8 {
    let Some(list) = directory(true) else {
        return i8::from(online::has_transport());
    };
    for item in list
        .iter()
        .filter(|r| r.values[3] != "1753-01-01T00:00:00.000+00:01")
    {
        online::dispatch("challenges.download", serde_json::json!([item.values[6]]));
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_and_managed_byte_offsets_are_independent_of_xml_order() {
        let xml=br#"<dynamic_challenges><dynamic_challenge><guid>z</guid></dynamic_challenge><dynamic_challenge><name>A&amp;B</name><guid>Z</guid><id>4294967297</id><download_url>dl</download_url></dynamic_challenge></dynamic_challenges>"#;
        let items = parse(xml).unwrap();
        let row = items[0].encode();
        assert_eq!(&row[..8], &4294967297u64.to_le_bytes());
        assert_eq!(&row[8..12], b"A&B\0");
        assert_eq!(&row[520..522], b"Z\0");
        assert_eq!(&row[3080..3083], b"dl\0");
        assert_eq!(items[1].values[1], "z");
    }
    #[test]
    fn oversized_field_cannot_overwrite_the_following_buffer() {
        let xml=format!("<dynamic_challenges><dynamic_challenge><guid>{}</guid></dynamic_challenge></dynamic_challenges>","a".repeat(512));
        assert!(parse(xml.as_bytes()).is_none());
    }
}
