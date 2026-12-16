//! Share requests refer to the application's resource view by key. No image
//! data or recipients are written to a log or to the working directory.
use super::*;
type Text = Option<Vec<u16>>;
fn text(value: Text) -> Option<String> {
    value.map(|units| String::from_utf16_lossy(&units))
}

pub(crate) fn pending(id: u64) -> bool {
    lock()
        .report
        .as_ref()
        .is_some_and(|r| r.downloading.contains(&id))
}
fn resource(bytes: [u8; 16]) -> Option<serde_json::Value> {
    let key = crate::resources::managed_key(bytes);
    crate::resources::resource_exists_by_key(&key).then(|| {
        json!({
            "type_id":key.type_id,"group":key.group,"instance":key.instance
        })
    })
}

pub(crate) fn memory(
    service: u32,
    id: u32,
    bytes: [u8; 16],
    fields: [Text; 3],
    custom: i8,
    identifier: u32,
) {
    let Some(key) = resource(bytes) else {
        return;
    };
    let [name, description, actor] = fields.map(text);
    let result = dispatch(
        "share_memory",
        json!([
            service,
            id,
            key,
            name,
            description,
            actor,
            custom != 0,
            identifier
        ]),
    );
    if let Some(error) = result.filter(|&status| status != 0) {
        events::upload_error(identifier, error);
    }
}
pub(crate) fn card(
    service: u32,
    id: u32,
    bytes: [u8; 16],
    fields: [Text; 2],
    friends: Option<Option<Vec<u64>>>,
) {
    let (Some(key), Some(recipients)) = (resource(bytes), friends) else {
        return;
    };
    let [title, description] = fields.map(text);
    dispatch(
        "share_card",
        json!([service, id, key, title, description, recipients]),
    );
}

/// # Safety
/// The array is borrowed, unlocked and valid for the duration of this call.
/// A null array is a valid omitted list. A malformed descriptor must never
/// turn an explicit list into an omitted one.
pub(crate) unsafe fn original_card(
    service: u32,
    id: u32,
    bytes: [u8; 16],
    fields: [Text; 2],
    friends: *mut c_void,
) {
    // SAFETY: the import declares a one-dimensional SAFEARRAY of UInt64.
    if let Some(recipients) = unsafe { original_recipients(friends) } {
        card(service, id, bytes, fields, Some(recipients));
    }
}

unsafe fn original_recipients(friends: *mut c_void) -> Option<Option<Vec<u64>>> {
    // SAFETY: original_card borrows the descriptor through the copy.
    let recipients = unsafe { crate::native::safearray::read::<u64>(friends) };
    if recipients.is_none() {
        eprintln!("Invalid greeting card recipient array");
    }
    recipients
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::safearray;

    #[test]
    fn borrowed_card_list_distinguishes_absent_empty_and_invalid_without_dispatch() {
        let ids = [u64::MAX, 0x8000_0000_0000_0001];
        let empty = safearray::allocate_allow_empty::<u64>(&[]).unwrap();
        let good = safearray::allocate(&ids).unwrap();
        let signed = safearray::allocate(&[-1_i64]).unwrap();
        unsafe {
            assert_eq!(original_recipients(null_mut()), Some(None));
            assert_eq!(original_recipients(empty), Some(Some(Vec::new())));
            assert_eq!(original_recipients(good), Some(Some(ids.to_vec())));
            assert_eq!(original_recipients(signed), None);
            assert_eq!(safearray::read::<u64>(good), Some(Some(ids.to_vec())));
            for array in [empty, good, signed] {
                safearray::destroy(array);
            }
        }
    }
}
