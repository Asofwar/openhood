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
